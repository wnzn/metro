//! Local half of the negotiated, full-snapshot task channel (§3.8).
use super::*;
use protocol::{Disposition, OpenReply, OpenRequest, Page, Position, Reply, Request};
use wire::REPORT_EVERY;
use wire::paging as protocol;

const PAGE_PACE: Duration = Duration::from_millis(100);

#[derive(Debug, Default)]
pub(super) enum Mode {
    #[default]
    Legacy,
    Opening(Opening),
    Active(Box<Active>),
}

#[derive(Debug)]
pub(super) struct Opening {
    base: u64,
    bytes: Arc<[u8]>,
    at: Instant,
    retry: Backoff,
}

#[derive(Debug)]
pub(super) struct Active {
    epoch: u64,
    next: Position,
    scan: Option<Scan>,
    pending: Option<Pending>,
    page_at: Instant,
    control_at: Instant,
    sweeping: bool,
    page_retry: Backoff,
    control_retry: Backoff,
}

#[derive(Debug)]
struct Scan {
    cutoff: u64,
    after: u64,
}

#[derive(Debug)]
struct Pending {
    bytes: Arc<[u8]>,
    position: Position,
    successor: Position,
    walked: u64,
    final_page: bool,
    ends: Vec<SentTail>,
}

enum Kind {
    Open,
    Page,
    Control(Vec<String>),
}

struct Outbound {
    bytes: Arc<[u8]>,
    kind: Kind,
}

pub(super) type Post<'a> = dyn Fn(bool, &[u8]) -> (Exchange, bool) + 'a;

fn backoff() -> Backoff {
    Backoff::new(Duration::from_secs(1), Duration::from_secs(30))
}

impl Mode {
    pub(super) fn is_legacy(&self) -> bool {
        matches!(self, Self::Legacy)
    }

    pub(super) fn ready(&self, now: Instant) -> bool {
        match self {
            Self::Legacy => false,
            Self::Opening(o) => now >= o.at,
            Self::Active(a) => now >= a.control_at || (!a.sweeping && now >= a.page_at),
        }
    }
}

impl TaskTable {
    pub(crate) fn paging_advertisement(&self, presence: &mut serde_json::Value) -> bool {
        if lock(&self.off).is_some() {
            return false;
        }
        presence
            .get_mut("runner")
            .and_then(serde_json::Value::as_object_mut)
            .is_some_and(|runner| protocol::advertise(runner, &self.instance).is_ok())
    }

    pub(crate) fn accept_paging_offer(&self, base: u64) {
        let mut g = lock(&self.inner);
        if !g.paging.is_legacy() {
            return;
        }
        let Ok(bytes) = (OpenRequest {
            instance: self.instance.clone(),
            previous_epoch: base,
        })
        .encode() else {
            return;
        };
        // This lock is also taken when applying any legacy response:
        // immediately fence that callback, even if HTTP is still in flight.
        g.paging = Mode::Opening(Opening {
            base,
            bytes: bytes.into(),
            at: Instant::now(),
            retry: backoff(),
        });
        g.refused = false;
        self.changed.notify_all();
    }

    pub(super) fn paged_once(
        self: &Arc<Self>,
        post: &Post<'_>,
        limit: usize,
    ) -> Option<Result<(), String>> {
        // Serialize open, pages, controls and the shutdown flush. In a
        // standalone process the configured client/credential never changes.
        let _sending = lock(&self.sending);
        let now = Instant::now();
        let req = {
            let mut g = lock(&self.inner);
            if g.refused || !g.paging.ready(now) {
                return None;
            }
            g.reads.retain(|_, r| r.expires > now);
            match outbound(&mut g, &self.instance, now, limit) {
                Ok(req) => req,
                Err(e) => {
                    if let Mode::Active(a) = &mut g.paging {
                        a.page_at = now + REPORT_EVERY;
                        a.control_at = now + REPORT_EVERY;
                    }
                    return Some(Err(e));
                }
            }
        };
        let (exchange, fenced) = post(matches!(req.kind, Kind::Open), &req.bytes);
        let status = exchange.status;
        match status.map_or(wire::ReportOutcome::Retry, |s| {
            protocol::outcome(s, fenced.then_some(protocol::SUPERSEDED_MARKER))
        }) {
            wire::ReportOutcome::StopAll => {
                let why = if fenced {
                    "this paged task session was superseded".into()
                } else {
                    stop_all_reason(status)
                };
                self.refuse(&why, false);
                Some(Err(why))
            }
            wire::ReportOutcome::Retry => {
                self.delay_paged(&req.kind);
                Some(Err(exchange.error.unwrap_or_else(|| {
                    format!("task paging HTTP {}", status.unwrap_or_default())
                })))
            }
            wire::ReportOutcome::Orders => {
                let result = if matches!(req.kind, Kind::Open) {
                    self.finish_open(&exchange.body)
                } else {
                    self.finish_exchange(req.kind, &exchange.body)
                };
                Some(result)
            }
        }
    }

    fn finish_open(&self, body: &[u8]) -> Result<(), String> {
        let mut g = lock(&self.inner);
        let Mode::Opening(o) = &mut g.paging else {
            return Ok(());
        };
        let reply = OpenReply::parse(body).and_then(|r| {
            if r.epoch < o.base {
                Err("paging open returned an older epoch".into())
            } else {
                Ok(r)
            }
        });
        let reply = match reply {
            Ok(reply) => reply,
            Err(e) => {
                o.at = Instant::now() + o.retry.next_delay();
                return Err(e);
            }
        };
        let now = Instant::now();
        g.paging = Mode::Active(Box::new(Active {
            epoch: reply.epoch,
            // Open is not an ack, even if its advertised cursor is ahead.
            next: Position::FIRST,
            scan: None,
            pending: None,
            page_at: now,
            control_at: if reply.sweep_pending {
                now
            } else {
                now + REPORT_EVERY
            },
            sweeping: reply.sweep_pending,
            page_retry: backoff(),
            control_retry: backoff(),
        }));
        Ok(())
    }

    fn delay_paged(&self, kind: &Kind) {
        let now = Instant::now();
        match (&mut lock(&self.inner).paging, kind) {
            (Mode::Opening(o), Kind::Open) => o.at = now + o.retry.next_delay(),
            (Mode::Active(a), Kind::Page) => a.page_at = now + a.page_retry.next_delay(),
            (Mode::Active(a), Kind::Control(_)) => {
                a.control_at = now + a.control_retry.next_delay()
            }
            _ => {}
        }
    }

    fn finish_exchange(self: &Arc<Self>, kind: Kind, body: &[u8]) -> Result<(), String> {
        let (progress, orders) = match Reply::parse(body) {
            Ok(reply) => reply,
            Err(e) => {
                self.delay_paged(&kind);
                return Err(e);
            }
        };
        let now = Instant::now();
        let mut ends = Vec::new();
        let mut issue = None;
        {
            let mut g = lock(&self.inner);
            let Mode::Active(a) = &mut g.paging else {
                return Ok(());
            };
            if let Some(progress) = progress {
                a.sweeping = progress.sweep_pending;
            }
            match kind {
                Kind::Page => {
                    let p = a.pending.as_ref().expect("one outstanding page");
                    if progress.is_some_and(|r| {
                        r.next == p.successor
                            && r.disposition
                                == (Disposition::Ack {
                                    accepted: p.position,
                                })
                    }) {
                        let p = a.pending.take().unwrap();
                        a.next = p.successor;
                        a.page_retry.reset();
                        ends = p.ends;
                        if p.final_page {
                            a.scan = None;
                            a.page_at = now + REPORT_EVERY;
                        } else {
                            a.scan.as_mut().unwrap().after = p.walked;
                            a.page_at = now + PAGE_PACE;
                        }
                    } else {
                        a.page_at = now + REPORT_EVERY.max(a.page_retry.next_delay());
                        a.control_at = a.control_at.min(now);
                        if !a.sweeping {
                            issue = Some(
                                "paged task report was not acknowledged; keeping its exact bytes"
                                    .into(),
                            );
                        }
                    }
                }
                Kind::Control(ids) => {
                    a.control_at = now + REPORT_EVERY;
                    if progress.is_some_and(|r| r.disposition == Disposition::Control) {
                        a.control_retry.reset();
                        for id in ids {
                            if let Some(read) = g.reads.get_mut(&id) {
                                read.answer = None;
                            }
                        }
                    } else {
                        // Unambiguous orders are still useful; without a
                        // usable control reply don't discard read answers.
                        a.control_at = now + REPORT_EVERY.max(a.control_retry.next_delay());
                        if !ids.is_empty() {
                            issue = Some(
                                "paged task control reply was not usable; retaining read answers"
                                    .into(),
                            );
                        }
                    }
                }
                Kind::Open => unreachable!(),
            }
            // Expired terminal entries are retired only after their
            // terminal representation was enumerated and acknowledged.
            for sent in &ends {
                if g.tasks
                    .get(&sent.id)
                    .filter(|entry| entry.generation == sent.generation)
                    .and_then(|e| e.end.as_ref())
                    .is_some_and(|end| end.at.elapsed() >= wire::RETAIN_ENDED)
                {
                    g.remove(&sent.id);
                }
            }
        }
        // Orders are independent of progress. This transport cannot be
        // replaced; the sending lock holds until all effects are applied.
        self.apply_guarded(orders, ends, |g| !g.paging.is_legacy() && !g.refused);
        issue.map_or(Ok(()), Err)
    }

    pub(super) fn flush_paged(self: &Arc<Self>, post: &Post<'_>) {
        // Best effort, like v1 shutdown, but finish the outstanding scan
        // and make a fresh terminal scan when the server is accepting pages.
        let deadline = Instant::now() + SHUTDOWN_EXTRA;
        let mut target = None;
        while Instant::now() < deadline {
            {
                let mut g = lock(&self.inner);
                if g.refused {
                    return;
                }
                if let Mode::Active(a) = &mut g.paging {
                    let target = *target.get_or_insert(
                        a.next
                            .snapshot
                            .saturating_add(if a.scan.is_some() { 2 } else { 1 }),
                    );
                    if a.next.snapshot >= target {
                        return;
                    }
                    if a.scan.is_none() {
                        a.page_at = a.page_at.min(Instant::now());
                    }
                }
            }
            if let Some(Err(e)) = self.paged_once(post, wire::MAX_REPORT_BYTES) {
                eprintln!("metro-runner: the last paged task report failed: {e}");
                return;
            }
            std::thread::sleep(PAGE_PACE);
        }
        eprintln!("metro-runner: timed out flushing the paged task snapshot");
    }
}

fn outbound(g: &mut Inner, instance: &str, now: Instant, limit: usize) -> Result<Outbound, String> {
    let Inner {
        paging,
        registrations,
        tasks,
        generation,
        reads,
        ..
    } = g;
    let a = match paging {
        Mode::Opening(o) => {
            return Ok(Outbound {
                bytes: o.bytes.clone(),
                kind: Kind::Open,
            });
        }
        Mode::Active(a) => a,
        Mode::Legacy => unreachable!(),
    };
    let mut request = Request {
        instance: instance.to_owned(),
        epoch: a.epoch,
        page: None,
        reads: vec![],
    };
    if now >= a.control_at {
        for answer in reads
            .values()
            .filter_map(|r| r.answer.as_ref())
            .take(protocol::MAX_READ_ANSWERS)
        {
            request.reads.push(answer.clone());
            if bounded(&request, limit).is_err() {
                request.reads.pop();
                break;
            }
        }
        let ids = request.reads.iter().map(|r| r.id.clone()).collect();
        return Ok(Outbound {
            bytes: bounded(&request, limit)?.into(),
            kind: Kind::Control(ids),
        });
    }
    if a.pending.is_none() {
        let scan = a.scan.get_or_insert(Scan {
            cutoff: *generation,
            after: 0,
        });
        let mut page = Page {
            position: a.next,
            generation: scan.cutoff,
            final_page: true,
            tasks: vec![],
        };
        request.page = Some(page.clone());
        // Exact encoded entry sizes and separators. Reserve the extra byte
        // for JSON false before knowing whether a following entry exists.
        let mut size = bounded(&request, limit)?.len() + 1;
        let mut walked = scan.after;
        let mut ends = Vec::new();
        let mut it = registrations.range((
            std::ops::Bound::Excluded(scan.after),
            std::ops::Bound::Included(scan.cutoff),
        ));
        for (&registration, id) in &mut it {
            let e = &tasks[id];
            if e.forgotten {
                walked = registration;
                continue;
            }
            if page.tasks.len() == protocol::MAX_PAGE_TASKS {
                page.final_page = false;
                break;
            }
            let ring = lock(&e.ring);
            let entry = match &e.end {
                None => ReportedTask::running(
                    id,
                    &e.space_id,
                    e.started_at,
                    ring.total(),
                    Some(ring.tail()),
                ),
                Some(end) => {
                    let mut t = ReportedTask::ended(
                        id,
                        &e.space_id,
                        e.started_at,
                        ring.total(),
                        if e.end_acked {
                            String::new()
                        } else {
                            ring.tail()
                        },
                        end.ended,
                        end.ended_at,
                    );
                    if e.end_acked {
                        t.tail = None;
                    }
                    t
                }
            };
            let bytes = serde_json::to_vec(&entry).map_err(|e| e.to_string())?.len();
            let extra = bytes + usize::from(!page.tasks.is_empty());
            if size + extra > limit {
                if page.tasks.is_empty() {
                    return Err("one task entry does not fit a paged report".into());
                }
                page.final_page = false;
                break;
            }
            if e.end.is_some() {
                ends.push(SentTail {
                    id: id.clone(),
                    generation: e.generation,
                    seq: ring.seq(),
                    ended: true,
                });
            }
            size += extra;
            walked = registration;
            page.tasks.push(entry);
        }
        let successor = a
            .next
            .after(page.final_page)
            .ok_or("task paging cursor exhausted")?;
        let final_page = page.final_page;
        request.page = Some(page);
        a.pending = Some(Pending {
            bytes: bounded(&request, limit)?.into(),
            position: a.next,
            successor,
            walked,
            final_page,
            ends,
        });
    }
    Ok(Outbound {
        bytes: a.pending.as_ref().unwrap().bytes.clone(),
        kind: Kind::Page,
    })
}

fn bounded(request: &Request, limit: usize) -> Result<Vec<u8>, String> {
    let bytes = request.encode()?;
    if bytes.len() > limit {
        Err("task paging request exceeds the page byte budget".into())
    } else {
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::Progress;

    const RI: &str = "ri-000000000000002a";

    fn table() -> Arc<TaskTable> {
        TaskTable::new(RI.into(), Ok(None))
    }

    fn register(t: &TaskTable, n: u64, output: &[u8], ended: bool) -> String {
        let mut g = lock(&t.inner);
        g.generation += 1;
        let generation = g.generation;
        let id = wire::task_id(n);
        let mut ring = Ring::new(wire::RING_BYTES);
        ring.push(output);
        g.insert(
            id.clone(),
            Entry {
                generation,
                space_id: "s-1".into(),
                started_at: 1,
                ring: Arc::new(Mutex::new(ring)),
                proc: Proc {
                    pid: 0,
                    start_time: 1,
                    container: None,
                    exited: ended,
                    kill_at: None,
                    docker_stop_in_flight: false,
                    docker_id: None,
                },
                stop: None,
                forgotten: false,
                acked_seq: None,
                end_acked: false,
                end: ended.then(|| End {
                    ended: Ended::exited_code(0),
                    ended_at: 2,
                    at: Instant::now(),
                }),
            },
        );
        id
    }

    fn active(g: &mut Inner) -> &mut Active {
        let Mode::Active(a) = &mut g.paging else {
            panic!("paging is not open")
        };
        a
    }

    fn open(t: &Arc<TaskTable>, sweeping: bool) {
        t.accept_paging_offer(0);
        t.paged_once(
            &|is_open, _| {
                assert!(is_open);
                let body = OpenReply {
                    epoch: 2,
                    next: Position::FIRST,
                    sweep_pending: sweeping,
                }
                .encode()
                .unwrap();
                (Exchange::answered(200, body), false)
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
    }

    fn due_page(t: &TaskTable) {
        let mut g = lock(&t.inner);
        let a = active(&mut g);
        a.page_at = Instant::now();
        a.control_at = a.page_at + REPORT_EVERY;
    }

    fn due_control(t: &TaskTable) {
        active(&mut lock(&t.inner)).control_at = Instant::now();
    }

    fn response(
        disposition: Disposition,
        next: Position,
        sweeping: bool,
        orders: TaskOrders,
    ) -> (Exchange, bool) {
        let body = Reply {
            progress: Progress {
                next,
                disposition,
                sweep_pending: sweeping,
            },
            orders,
        }
        .encode()
        .unwrap();
        (Exchange::answered(200, body), false)
    }

    fn acknowledge(req: &protocol::ParsedRequest) -> (Exchange, bool) {
        let p = req.request.page.as_ref().unwrap();
        response(
            Disposition::Ack {
                accepted: p.position,
            },
            p.position.after(p.final_page).unwrap(),
            false,
            TaskOrders::default(),
        )
    }

    #[test]
    fn complete_snapshots_are_lossless_over_the_legacy_limit_and_small_page_budgets() {
        for (count, budget) in [(270, wire::MAX_REPORT_BYTES), (14, 1700)] {
            let t = table();
            // Escape expansion matters: decoded UTF-8 lengths alone are
            // substantially smaller than the bytes actually sent.
            let bytes = vec![b'"'; if count > 100 { wire::TAIL_BYTES } else { 600 }];
            for n in 1..=count {
                register(&t, n, &bytes, n == 1);
            }
            open(&t, false);
            let mut sum = 0;
            let mut seen = BTreeSet::new();
            let mut next = Position::FIRST;
            loop {
                due_page(&t);
                let req = std::cell::OnceCell::new();
                t.paged_once(
                    &|open, body| {
                        assert!(!open && body.len() <= budget);
                        let p = protocol::Request::parse(body).unwrap();
                        let result = acknowledge(&p);
                        req.set((body.len(), p)).unwrap();
                        result
                    },
                    budget,
                )
                .unwrap()
                .unwrap();
                let (encoded, req) = req.into_inner().unwrap();
                sum += encoded;
                let p = req.request.page.unwrap();
                assert_eq!(p.position, next);
                assert_eq!(p.generation, count);
                assert!(p.tasks.len() <= protocol::MAX_PAGE_TASKS);
                for entry in p.tasks {
                    assert!(seen.insert(entry.id));
                    assert_eq!(entry.tail.unwrap().len(), bytes.len());
                }
                if next == Position::FIRST {
                    register(&t, count + 1, b"late", false);
                }
                if p.final_page {
                    break;
                }
                next = next.after(false).unwrap();
            }
            assert_eq!(seen.len() as u64, count);
            assert!(!seen.contains(&wire::task_id(count + 1)));
            assert!(next.page > 0);
            if count > 100 {
                assert!(sum > wire::MAX_REPORT_BYTES);
            }
            // Without any additional output the next scan refreshes all
            // live tails, but not an already acknowledged final tail.
            due_page(&t);
            t.paged_once(
                &|_, body| {
                    let req = protocol::Request::parse(body).unwrap();
                    let p = req.request.page.as_ref().unwrap();
                    assert_eq!(p.position.snapshot, 2);
                    assert_eq!(p.generation, count + 1);
                    assert!(p.tasks[0].tail.is_none());
                    assert!(p.tasks.iter().skip(1).all(|e| e.tail.is_some()));
                    acknowledge(&req)
                },
                budget,
            )
            .unwrap()
            .unwrap();
        }
    }

    #[test]
    fn open_cas_and_page_bytes_survive_lost_replies_until_the_exact_ack() {
        let t = table();
        let id = register(&t, 1, b"original", false);
        t.accept_paging_offer(7);
        let opened = std::cell::OnceCell::new();
        assert!(
            t.paged_once(
                &|open, body| {
                    assert!(open);
                    opened.set(body.to_vec()).unwrap();
                    (Exchange::failed("lost open reply"), false)
                },
                wire::MAX_REPORT_BYTES
            )
            .unwrap()
            .is_err()
        );
        t.accept_paging_offer(42);
        if let Mode::Opening(o) = &mut lock(&t.inner).paging {
            o.at = Instant::now();
        }
        t.paged_once(
            &|open, body| {
                assert!(open);
                assert_eq!(body, opened.get().unwrap());
                assert_eq!(OpenRequest::parse(body).unwrap().previous_epoch, 7);
                let reply = OpenReply {
                    epoch: 8,
                    next: Position {
                        snapshot: 9,
                        page: 0,
                    },
                    sweep_pending: false,
                };
                (Exchange::answered(200, reply.encode().unwrap()), false)
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
        let page = std::cell::OnceCell::new();
        assert!(
            t.paged_once(
                &|open, body| {
                    assert!(!open);
                    assert_eq!(
                        protocol::Request::parse(body)
                            .unwrap()
                            .request
                            .page
                            .unwrap()
                            .position,
                        Position::FIRST
                    );
                    page.set(body.to_vec()).unwrap();
                    (Exchange::failed("lost page ack"), false)
                },
                wire::MAX_REPORT_BYTES
            )
            .unwrap()
            .is_err()
        );
        lock(&lock(&t.inner).tasks[&id].ring).push(b" changed");
        for reply in [None, Some(false), Some(true)] {
            due_page(&t);
            let result = t
                .paged_once(
                    &|_, body| {
                        assert_eq!(body, page.get().unwrap());
                        let Some(correct) = reply else {
                            return (Exchange::answered(410, vec![]), false);
                        };
                        response(
                            Disposition::Ack {
                                accepted: Position::FIRST,
                            },
                            Position::FIRST.after(correct).unwrap(),
                            false,
                            TaskOrders::default(),
                        )
                    },
                    wire::MAX_REPORT_BYTES,
                )
                .unwrap();
            assert_eq!(result.is_ok(), reply == Some(true));
        }
        assert_eq!(active(&mut lock(&t.inner)).next.snapshot, 2);
        due_control(&t);
        assert!(
            t.paged_once(
                &|_, _| (Exchange::answered(410, vec![]), true),
                wire::MAX_REPORT_BYTES
            )
            .unwrap()
            .is_err()
        );
        assert!(lock(&t.inner).refused);
        assert!(
            t.report_once(&|_| panic!("paging cannot fall back"))
                .is_none()
        );
    }

    #[test]
    fn control_delivers_orders_and_reads_while_sweeping_even_without_a_page() {
        let t = table();
        open(&t, true);
        let id = register(&t, 1, b"read me", false);
        let read = wire::ReadOrder {
            id: wire::read_id(1),
            task_id: id.clone(),
            offset: None,
            max: 1024,
        };
        t.paged_once(
            &|_, body| {
                assert!(
                    protocol::Request::parse(body)
                        .unwrap()
                        .request
                        .page
                        .is_none()
                );
                let orders = TaskOrders {
                    stop: vec![id.clone()],
                    reads: vec![read.clone()],
                    ..TaskOrders::default()
                };
                // An invalid/ambiguous progress field must not discard orders.
                let body = format!(
                    r#"{{"progress":null,"progress":{{}},"orders":{}}}"#,
                    orders.to_json()
                );
                (Exchange::answered(200, body.into_bytes()), false)
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
        assert_eq!(lock(&t.inner).tasks[&id].stop, Some(EndedReason::Requested));
        assert!(
            t.paged_once(
                &|_, _| panic!("must wait for the cadence"),
                wire::MAX_REPORT_BYTES
            )
            .is_none()
        );
        due_control(&t);
        t.paged_once(
            &|_, body| {
                let req = protocol::Request::parse(body).unwrap().request;
                assert!(req.page.is_none());
                assert_eq!(req.reads[0].text.as_deref(), Some("read me"));
                response(
                    Disposition::Control,
                    Position::FIRST,
                    true,
                    TaskOrders::default(),
                )
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
        lock(&t.inner).remove(&id);
        due_control(&t);
        t.paged_once(
            &|_, body| {
                let req = protocol::Request::parse(body).unwrap().request;
                assert!(req.page.is_none() && req.reads.is_empty());
                response(
                    Disposition::Control,
                    Position::FIRST,
                    false,
                    TaskOrders::default(),
                )
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
        due_page(&t);
        t.paged_once(
            &|_, body| {
                let req = protocol::Request::parse(body).unwrap();
                let p = req.request.page.as_ref().unwrap();
                assert!(p.final_page && p.tasks.is_empty());
                acknowledge(&req)
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
    }

    #[test]
    fn opts_in_before_applying_any_inflight_legacy_orders_or_refusal() {
        for status in [200, 405] {
            let t = table();
            let id = register(&t, 1, b"", false);
            let orders = TaskOrders {
                stop: vec![id.clone()],
                forget: vec![id.clone()],
                ..TaskOrders::default()
            };
            t.report_once(&|_| {
                t.accept_paging_offer(0);
                Exchange::answered(status, orders.to_json().into_bytes())
            });
            let g = lock(&t.inner);
            assert!(!g.refused);
            assert!(g.tasks[&id].stop.is_none() && !g.tasks[&id].forgotten);
        }
    }

    #[test]
    fn negotiated_admission_is_not_limited_by_the_legacy_bare_list() {
        let _spawning = crate::test_gate::spawning();
        let t = table();
        for n in 1..=9000 {
            register(&t, n, &[], false);
        }
        let id = wire::task_id(9001);
        let folder = tempfile::tempdir().unwrap();
        let start = || {
            let prepared = exec::prepare_task(
                "true",
                folder.path(),
                &crate::config::Sandbox::None,
                &id,
                RI,
            )
            .unwrap();
            t.start(
                "s-1",
                &StartArgs {
                    task_id: id.clone(),
                    command: "true".into(),
                    label: None,
                },
                prepared,
            )
        };
        assert_eq!(start().unwrap_err(), TOO_MANY_TASKS);
        assert!(
            t.report_once(&|_| panic!("no partial or empty legacy report"))
                .is_none()
        );
        open(&t, false);
        assert_eq!(start().unwrap().generation, 9001);
    }

    #[test]
    fn a_large_durable_journal_can_be_read_after_restart() {
        let _exclusive = crate::test_gate::exclusive();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("state");
        let records: Vec<_> = (2..50002)
            .map(|pid| StateTask {
                id: wire::task_id(pid as u64),
                pid,
                pgid: pid,
                start_time: 123456,
                container: Some(format!("metro-runner-{pid}")),
                docker_created: false,
                docker_id: Some(format!("{pid:064x}").try_into().unwrap()),
            })
            .collect();
        let (file, _) = StateFile::open(&folder, "large").unwrap();
        file.write(RI, records.clone()).unwrap();
        assert!(fs::metadata(file.path()).unwrap().len() > 8 * 1024 * 1024);
        drop(file);
        let (_file, doc) = StateFile::open(&folder, "large").unwrap();
        assert_eq!(doc.unwrap().tasks, records);
    }
}
