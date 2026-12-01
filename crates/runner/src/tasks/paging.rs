//! Local half of the negotiated, full-snapshot task channel (§3.8).
use super::*;
use protocol::{Disposition, OpenReply, OpenRequest, Page, Position, Reply, Request, SentTerminal};
use wire::REPORT_EVERY;
use wire::paging as protocol;

const PAGE_PACE: Duration = Duration::from_millis(100);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lane {
    Page,
    Control,
}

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
    sweep_at: Position,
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
    registrations: Arc<BTreeMap<String, u64>>,
    position: Position,
    successor: Position,
    walked: u64,
    final_page: bool,
    terminals: Vec<SentTerminal>,
    ended: Vec<(String, u64)>,
}

enum Kind {
    Open,
    Page(Arc<BTreeMap<String, u64>>),
    Control(Vec<(String, Instant)>),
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

    pub(super) fn ready(&self, now: Instant, lane: Lane) -> bool {
        match (self, lane) {
            (Self::Opening(o), Lane::Page) => now >= o.at,
            (Self::Active(a), Lane::Page) => !a.sweeping && now >= a.page_at,
            (Self::Active(a), Lane::Control) => now >= a.control_at,
            _ => false,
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
        let off = lock(&self.off);
        if off.is_some() {
            return;
        }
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

    pub(super) fn run_paged_control(self: &Arc<Self>, client: &crate::client::ServerClient) {
        let post = |open, body: &[u8]| client.post_paged_tasks(open, body, Some(CONTROL_TIMEOUT));
        while !crate::shutdown_requested() {
            let mut g = lock(&self.inner);
            let now = Instant::now();
            g.compact_due_output(now);
            if g.closed || g.refused || !g.paging.ready(now, Lane::Control) {
                drop(self.changed.wait_timeout(g, PAGE_PACE));
                continue;
            }
            drop(g);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.paged_on(Lane::Control, &post, wire::MAX_REPORT_BYTES, false)
            }));
            match result {
                Ok(Some(Err(e))) => eprintln!("metro-runner: task control exchange failed: {e}"),
                Err(_) => {
                    eprintln!("metro-runner: task control failed; restarting it");
                    self.delay_paged(&Kind::Control(Vec::new()));
                }
                _ => {}
            }
        }
    }

    #[cfg(test)]
    fn paged_once(self: &Arc<Self>, post: &Post<'_>, limit: usize) -> Option<Result<(), String>> {
        let lane = if lock(&self.inner)
            .paging
            .ready(Instant::now(), Lane::Control)
        {
            Lane::Control
        } else {
            Lane::Page
        };
        self.paged_on(lane, post, limit, false)
    }

    pub(super) fn paged_on(
        self: &Arc<Self>,
        lane: Lane,
        post: &Post<'_>,
        limit: usize,
        flushing: bool,
    ) -> Option<Result<(), String>> {
        // One page/open and one control exchange can coexist. Neither their
        // network waits nor a busy lane block the other lane or the flush.
        let _page;
        let _control;
        match lane {
            Lane::Page => _page = try_lock(&self.sending)?,
            Lane::Control => _control = try_lock(&self.control_sending)?,
        }
        let now = Instant::now();
        let (req, generation) = {
            let mut g = lock(&self.inner);
            if g.refused || (!flushing && g.closed) || !g.paging.ready(now, lane) {
                return None;
            }
            g.reads.retain(|_, r| r.expires > now);
            match outbound(&mut g, &self.instance, lane, limit) {
                Ok(req) => (req, g.generation),
                Err(e) => {
                    if let Mode::Active(a) = &mut g.paging {
                        match lane {
                            Lane::Page => a.page_at = now + REPORT_EVERY,
                            Lane::Control => a.control_at = now + REPORT_EVERY,
                        }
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
                    self.finish_exchange(req.kind, &exchange.body, generation)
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
            sweep_at: Position::FIRST,
            page_retry: backoff(),
            control_retry: backoff(),
        }));
        Ok(())
    }

    fn delay_paged(&self, kind: &Kind) {
        let now = Instant::now();
        let mut g = lock(&self.inner);
        if g.refused {
            return;
        }
        match (&mut g.paging, kind) {
            (Mode::Opening(o), Kind::Open) => o.at = now + o.retry.next_delay(),
            (Mode::Active(a), Kind::Page(_)) => a.page_at = now + a.page_retry.next_delay(),
            (Mode::Active(a), Kind::Control(_)) => {
                a.control_at = now + a.control_retry.next_delay()
            }
            _ => {}
        }
    }

    fn finish_exchange(
        self: &Arc<Self>,
        kind: Kind,
        body: &[u8],
        generation: u64,
    ) -> Result<(), String> {
        let mut reply = match Reply::parse_with_terminal(body) {
            Ok(reply) => reply,
            Err(e) => {
                self.delay_paged(&kind);
                return Err(e);
            }
        };
        let now = Instant::now();
        let progress = reply.progress;
        let orders = std::mem::take(&mut reply.orders);
        let mut issue = None;
        // An ACK is cursor progress, not a per-task terminal receipt.
        // Progress and independent orders land together, unless the other
        // lane already fenced this instance. The local credential is fixed.
        let order_matches = |id: &str, registered: u64| {
            // Orders scoped to entries in the page follow the exact body
            // across retries. Other orders retain the dispatch-time fence.
            let frozen = match &kind {
                Kind::Page(registrations) => registrations.get(id),
                _ => None,
            };
            match frozen {
                Some(original) => registered == *original,
                None => registered <= generation,
            }
        };
        self.apply_guarded(orders, Vec::new(), order_matches, |g| {
            if g.refused {
                return false;
            }
            let Mode::Active(a) = &mut g.paging else {
                return false;
            };
            let mut accepted = None;
            if let Some(progress) = progress {
                // A sweep can start only when publishing a final page
                // advances `next`; at the same cursor it can only finish.
                // An out-of-order response cannot restore an old sweep.
                if (progress.next, !progress.sweep_pending) >= (a.sweep_at, !a.sweeping) {
                    a.sweep_at = progress.next;
                    a.sweeping = progress.sweep_pending;
                }
            }
            match &kind {
                Kind::Page(_) => {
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
                        if p.final_page {
                            a.scan = None;
                            a.page_at = now + REPORT_EVERY;
                        } else {
                            a.scan.as_mut().unwrap().after = p.walked;
                            a.page_at = now + PAGE_PACE;
                        }
                        accepted = Some(p);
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
                        for (id, expires) in ids {
                            if let Some(read) =
                                g.reads.get_mut(id).filter(|r| r.expires == *expires)
                            {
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
            if let Some(p) = accepted {
                g.confirm_terminals(reply.confirmed_terminals(
                    p.position,
                    p.successor,
                    &p.terminals,
                ));
                // Release expired, proven terminals only after their
                // registration was enumerated by this snapshot.
                for (id, generation) in p.ended {
                    if g.tasks.get(&id).is_some_and(|e| {
                        e.generation == generation
                            && e.end_acked
                            && e.end
                                .as_ref()
                                .is_some_and(|end| end.at.elapsed() >= wire::RETAIN_ENDED)
                    }) {
                        g.remove(&id);
                    }
                }
            }
            true
        });
        issue.map_or(Ok(()), Err)
    }

    pub(super) fn flush_paged(self: &Arc<Self>, client: &crate::client::ServerClient) {
        self.flush_paged_until(client, Instant::now() + SHUTDOWN_EXTRA);
    }

    fn flush_paged_until(
        self: &Arc<Self>,
        client: &crate::client::ServerClient,
        deadline: Instant,
    ) {
        // Best effort, like v1 shutdown, but finish the outstanding scan
        // and make a fresh terminal scan when the server is accepting pages.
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
            for lane in [Lane::Control, Lane::Page] {
                let post = |open, body: &[u8]| {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return (Exchange::failed("shutdown flush deadline elapsed"), false);
                    }
                    let timeout = if lane == Lane::Control {
                        remaining.min(CONTROL_TIMEOUT)
                    } else {
                        remaining
                    };
                    client.post_paged_tasks(open, body, Some(timeout))
                };
                if let Some(Err(e)) = self.paged_on(lane, &post, wire::MAX_REPORT_BYTES, true) {
                    eprintln!("metro-runner: the last paged task report failed: {e}");
                    if lane == Lane::Page {
                        return;
                    }
                }
            }
            std::thread::sleep(PAGE_PACE.min(deadline.saturating_duration_since(Instant::now())));
        }
        eprintln!("metro-runner: timed out flushing the paged task snapshot");
    }
}

fn try_lock<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(p)) => Some(p.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

fn outbound(g: &mut Inner, instance: &str, lane: Lane, limit: usize) -> Result<Outbound, String> {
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
    if lane == Lane::Control {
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
        let ids = request
            .reads
            .iter()
            .map(|r| (r.id.clone(), reads[&r.id].expires))
            .collect();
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
        let mut terminals = Vec::new();
        let mut ended = Vec::new();
        let mut frozen_registrations = BTreeMap::new();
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
            e.compact_expired_output();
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
                    let mut entry = ReportedTask::ended(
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
                        entry.tail = None;
                    }
                    entry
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
            if entry.is_ended() {
                ended.push((id.clone(), e.generation));
                if let Some(terminal) = SentTerminal::from_entry(&entry, e.generation) {
                    terminals.push(terminal);
                }
            }
            size += extra;
            walked = registration;
            frozen_registrations.insert(id.clone(), registration);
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
            registrations: Arc::new(frozen_registrations),
            position: a.next,
            successor,
            walked,
            final_page,
            terminals,
            ended,
        });
    }
    let pending = a.pending.as_ref().unwrap();
    Ok(Outbound {
        bytes: pending.bytes.clone(),
        kind: Kind::Page(pending.registrations.clone()),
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
    fn deferred_legacy_and_paged_ends_survive_ring_expiry_until_replayed_receipt() {
        let t = table();
        let raw = vec![0xff; wire::TAIL_BYTES * 2];
        let full = register(&t, 1, &raw, true);
        let empty = register(&t, 2, b"", true);
        let expected = wire::tail_from_raw(&raw);
        let check = |tasks: &[ReportedTask]| {
            assert_eq!(tasks.len(), 2);
            assert_eq!(tasks[0].id, full);
            assert_eq!(tasks[0].tail.as_deref(), Some(expected.as_str()));
            assert_eq!(tasks[0].output_bytes, raw.len() as u64);
            assert_eq!(tasks[1].id, empty);
            assert_eq!(tasks[1].tail.as_deref(), Some(""));
        };
        // The start's origin has not bound. A plain legacy reply is not
        // proof; even a receipt from a v1 callback after handover is inert.
        t.report_once(&|body| {
            check(&TaskReport::parse(body.as_bytes()).unwrap().tasks);
            Exchange::answered(200, b"{}".to_vec())
        })
        .unwrap()
        .unwrap();
        t.report_once(&|body| {
            check(&TaskReport::parse(body.as_bytes()).unwrap().tasks);
            t.accept_paging_offer(0);
            Exchange::answered(
                200,
                serde_json::to_vec(&serde_json::json!({
                    "terminal_ids": [&full, &empty],
                }))
                .unwrap(),
            )
        })
        .unwrap()
        .unwrap();
        open(&t, false);
        // Cursor progress still earns no receipt while the origin is unbound.
        due_page(&t);
        t.paged_once(
            &|_, body| {
                let req = protocol::Request::parse(body).unwrap();
                check(&req.request.page.as_ref().unwrap().tasks);
                acknowledge(&req)
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();

        {
            let mut g = lock(&t.inner);
            let now = Instant::now();
            for id in [&full, &empty] {
                let entry = g.tasks.get_mut(id).unwrap();
                assert!(!entry.end_acked);
                entry.end.as_mut().unwrap().at = now - wire::RETAIN_ENDED;
                let generation = entry.generation;
                g.output_expiries.insert((now, generation), id.clone());
            }
            g.compact_due_output(now);
            let ring = lock(&g.tasks[&full].ring);
            assert_eq!(ring.buf.len(), wire::TAIL_BYTES);
            assert_eq!(ring.buf.capacity(), wire::TAIL_BYTES);
        }
        due_page(&t);
        t.paged_once(&|_, body| {
            let req = protocol::Request::parse(body).unwrap();
            let page = req.request.page.unwrap();
            check(&page.tasks);
            let (snapshot, index) = (page.position.snapshot, page.position.page);
            let successor = page.position.after(true).unwrap().snapshot;
            let body = format!(r#"{{"progress":{{"next":{{"snapshot":{successor},"page":0}},"sweep_pending":false,"disposition":{{"kind":"ack","accepted":{{"snapshot":{snapshot},"page":{index}}},"terminal_ids":["{full}"],"terminal_ids":["{full}"]}}}},"orders":{{}}}}"#);
            (Exchange::answered(200, body.into_bytes()), false)
        }, wire::MAX_REPORT_BYTES).unwrap().unwrap();
        {
            let g = lock(&t.inner);
            assert!(g.tasks.values().all(|e| !e.end_acked));
        }
        let committed = std::cell::OnceCell::new();
        due_page(&t);
        assert!(
            t.paged_once(
                &|_, body| {
                    let req = protocol::Request::parse(body).unwrap();
                    let page = req.request.page.unwrap();
                    check(&page.tasks);
                    let ack = Reply {
                        progress: Progress {
                            disposition: Disposition::Ack {
                                accepted: page.position,
                            },
                            next: page.position.after(true).unwrap(),
                            sweep_pending: false,
                        },
                        orders: TaskOrders::default(),
                    };
                    let ids =
                        protocol::TerminalIds::try_new(vec![full.clone(), empty.clone()]).unwrap();
                    committed
                        .set((body.to_vec(), ack.encode_with_terminal(&ids).unwrap()))
                        .unwrap();
                    (Exchange::failed("lost response after durability"), false)
                },
                wire::MAX_REPORT_BYTES
            )
            .unwrap()
            .is_err()
        );
        assert_eq!(lock(&t.inner).tasks.len(), 2);
        due_page(&t);
        t.paged_once(
            &|_, body| {
                let (original, ack) = committed.get().unwrap();
                assert_eq!(body, original);
                (Exchange::answered(200, ack.clone()), false)
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
        assert!(lock(&t.inner).tasks.is_empty());
    }

    #[test]
    fn expired_terminal_output_is_empty_for_fresh_reads_but_still_reported() {
        for paged in [false, true] {
            let t = table();
            let raw = vec![b'x'; wire::TAIL_BYTES * 2];
            let total = raw.len() as u64;
            let id = register(&t, 1, &raw, true);
            if paged {
                open(&t, false);
            }
            let old = ReadOrder {
                id: wire::read_id(1),
                task_id: id.clone(),
                offset: Some(0),
                max: wire::READ_MAX,
            };
            let fresh = ReadOrder {
                id: wire::read_id(2),
                ..old.clone()
            };
            let exchange = |orders: TaskOrders, check: &dyn Fn(&[ReadAnswer])| {
                if paged {
                    due_control(&t);
                    t.paged_once(
                        &|_, body| {
                            let req = protocol::Request::parse(body).unwrap().request;
                            assert!(req.page.is_none());
                            check(&req.reads);
                            response(Disposition::Control, Position::FIRST, false, orders.clone())
                        },
                        wire::MAX_REPORT_BYTES,
                    )
                    .unwrap()
                    .unwrap();
                } else {
                    t.report_once(&|body| {
                        let report = TaskReport::parse(body.as_bytes()).unwrap();
                        assert_eq!(
                            report.tasks[0].tail.as_deref(),
                            Some(&"x".repeat(wire::TAIL_BYTES)[..])
                        );
                        check(&report.reads);
                        Exchange::answered(200, orders.to_json().into_bytes())
                    })
                    .unwrap()
                    .unwrap();
                }
            };
            exchange(
                TaskOrders {
                    reads: vec![old.clone()],
                    ..TaskOrders::default()
                },
                &|reads| assert!(reads.is_empty()),
            );
            {
                let mut g = lock(&t.inner);
                let entry = g.tasks.get_mut(&id).unwrap();
                entry.end.as_mut().unwrap().at = Instant::now() - wire::RETAIN_ENDED;
                entry.compact_expired_output();
                assert_eq!(lock(&entry.ring).buf.len(), wire::TAIL_BYTES);
            }
            exchange(
                TaskOrders {
                    reads: vec![old.clone(), fresh.clone()],
                    ..TaskOrders::default()
                },
                &|reads| {
                    assert_eq!(reads, &[ReadAnswer::ok(&old, 0, &raw, total, 0)]);
                },
            );
            exchange(TaskOrders::default(), &|reads| {
                assert_eq!(reads, &[ReadAnswer::ok(&fresh, total, &[], total, total)]);
            });
            if paged {
                due_page(&t);
                t.paged_once(
                    &|_, body| {
                        let req = protocol::Request::parse(body).unwrap();
                        let task = &req.request.page.as_ref().unwrap().tasks[0];
                        assert_eq!(task.output_bytes, total);
                        assert_eq!(
                            task.tail.as_deref(),
                            Some(&"x".repeat(wire::TAIL_BYTES)[..])
                        );
                        acknowledge(&req)
                    },
                    wire::MAX_REPORT_BYTES,
                )
                .unwrap()
                .unwrap();
            }
        }
    }

    #[test]
    fn replayed_forget_applies_only_to_the_registration_frozen_in_the_page() {
        let t = table();
        let id = register(&t, 1, b"A", true);
        open(&t, false);
        due_page(&t);
        let frozen = std::cell::OnceCell::new();
        assert!(
            t.paged_once(
                &|_, body| {
                    let req = protocol::Request::parse(body).unwrap();
                    assert_eq!(
                        req.request.page.unwrap().tasks[0].tail.as_deref(),
                        Some("A")
                    );
                    frozen.set(body.to_vec()).unwrap();
                    (Exchange::failed("lost ACK"), false)
                },
                wire::MAX_REPORT_BYTES
            )
            .unwrap()
            .is_err()
        );

        let next = Position::FIRST.after(true).unwrap();
        due_control(&t);
        t.paged_once(
            &|_, _| {
                response(
                    Disposition::Control,
                    next,
                    false,
                    TaskOrders {
                        forget: vec![id.clone()],
                        ..TaskOrders::default()
                    },
                )
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
        assert!(!lock(&t.inner).tasks.contains_key(&id));
        assert_eq!(register(&t, 1, b"B", false), id);
        let outside = register(&t, 2, b"unrelated", false);

        due_page(&t);
        t.paged_once(
            &|_, body| {
                assert_eq!(body, frozen.get().unwrap());
                let orders = TaskOrders {
                    stop: vec![id.clone(), outside.clone()],
                    forget: vec![id.clone()],
                    reads: vec![ReadOrder {
                        id: wire::read_id(1),
                        task_id: id.clone(),
                        offset: None,
                        max: 16,
                    }],
                };
                response(
                    Disposition::Ack {
                        accepted: Position::FIRST,
                    },
                    next,
                    false,
                    orders,
                )
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
        let mut g = lock(&t.inner);
        assert_eq!(active(&mut g).next, next);
        assert!(!g.tasks[&id].forgotten);
        assert!(g.tasks[&id].stop.is_none());
        assert_eq!(lock(&g.tasks[&id].ring).tail(), "B");
        assert!(g.reads.is_empty());
        assert_eq!(g.tasks[&outside].stop, Some(EndedReason::Requested));
    }

    #[test]
    fn a_receipt_cannot_clear_a_replacement_registration() {
        let t = table();
        let id = register(&t, 1, b"old", true);
        open(&t, false);
        due_page(&t);
        t.paged_once(
            &|_, body| {
                let req = protocol::Request::parse(body).unwrap();
                let page = req.request.page.unwrap();
                assert_eq!(page.tasks[0].tail.as_deref(), Some("old"));
                lock(&t.inner).remove(&id);
                assert_eq!(register(&t, 1, b"new", true), id);
                let reply = Reply {
                    progress: Progress {
                        disposition: Disposition::Ack {
                            accepted: page.position,
                        },
                        next: page.position.after(true).unwrap(),
                        sweep_pending: false,
                    },
                    orders: TaskOrders::default(),
                };
                let ids = protocol::TerminalIds::try_new(vec![id.clone()]).unwrap();
                (
                    Exchange::answered(200, reply.encode_with_terminal(&ids).unwrap()),
                    false,
                )
            },
            wire::MAX_REPORT_BYTES,
        )
        .unwrap()
        .unwrap();
        let g = lock(&t.inner);
        assert!(!g.tasks[&id].end_acked);
        assert_eq!(lock(&g.tasks[&id].ring).tail(), "new");
    }

    #[test]
    fn a_legacy_report_rotates_deferred_tails_without_omitting_tasks() {
        let t = table();
        let ids: BTreeSet<_> = (1..=160)
            .map(|n| register(&t, n, &vec![b'"'; wire::TAIL_BYTES], true))
            .collect();
        let seen = std::cell::RefCell::new(BTreeSet::new());
        for _ in 0..4 {
            t.report_once(&|body| {
                let report = TaskReport::parse(body.as_bytes()).unwrap();
                assert!(body.len() <= wire::MAX_REPORT_BYTES);
                assert_eq!(report.tasks.len(), ids.len());
                assert!(report.tasks.iter().any(|task| task.tail.is_none()));
                seen.borrow_mut().extend(
                    report
                        .tasks
                        .into_iter()
                        .filter(|task| task.tail.is_some())
                        .map(|task| task.id),
                );
                Exchange::answered(200, b"{}".to_vec())
            })
            .unwrap()
            .unwrap();
        }
        assert_eq!(seen.into_inner(), ids);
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
            lock(&t.inner)
                .tasks
                .get_mut(&wire::task_id(1))
                .unwrap()
                .end
                .as_mut()
                .unwrap()
                .at = Instant::now() - wire::RETAIN_ENDED;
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
            // The next scan refreshes live tails and repeats the expired
            // terminal record: a page ACK does not settle that obligation.
            due_page(&t);
            t.paged_once(
                &|_, body| {
                    let req = protocol::Request::parse(body).unwrap();
                    let p = req.request.page.as_ref().unwrap();
                    assert_eq!(p.position.snapshot, 2);
                    assert_eq!(p.generation, count + 1);
                    assert_eq!(p.tasks[0].id, wire::task_id(1));
                    assert!(p.tasks[0].ended.is_some());
                    assert!(p.tasks.iter().all(|e| e.tail.is_some()));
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
    fn a_control_fence_invalidates_an_outstanding_page_callback() {
        let t = table();
        let id = register(&t, 1, b"final", true);
        open(&t, false);
        due_page(&t);
        t.paged_on(
            Lane::Page,
            &|_, body| {
                let req = protocol::Request::parse(body).unwrap();
                // The page is outstanding, so neither the main loop nor a
                // shutdown flush may issue a second page.
                assert!(
                    t.paged_on(Lane::Page, &|_, _| panic!(), wire::MAX_REPORT_BYTES, true)
                        .is_none()
                );
                due_control(&t);
                assert!(
                    t.paged_on(
                        Lane::Control,
                        &|_, _| (Exchange::answered(410, vec![]), true),
                        wire::MAX_REPORT_BYTES,
                        false,
                    )
                    .unwrap()
                    .is_err()
                );
                let page = req.request.page.unwrap();
                let reply = Reply {
                    progress: Progress {
                        disposition: Disposition::Ack {
                            accepted: page.position,
                        },
                        next: page.position.after(page.final_page).unwrap(),
                        sweep_pending: false,
                    },
                    orders: TaskOrders::default(),
                };
                let ids = protocol::TerminalIds::try_new(vec![id.clone()]).unwrap();
                (
                    Exchange::answered(200, reply.encode_with_terminal(&ids).unwrap()),
                    false,
                )
            },
            wire::MAX_REPORT_BYTES,
            false,
        )
        .unwrap()
        .unwrap();
        let mut g = lock(&t.inner);
        assert!(g.refused);
        assert!(!g.tasks[&id].end_acked);
        let a = active(&mut g);
        assert_eq!(a.next, Position::FIRST);
        assert!(a.pending.is_some());
    }

    #[test]
    fn late_page_ack_cannot_restore_a_finished_sweep_or_stop_a_new_registration() {
        let t = table();
        open(&t, false);
        let next = Position::FIRST.after(true).unwrap();
        due_page(&t);
        t.paged_on(
            Lane::Page,
            &|_, _| {
                let id = register(&t, 1, b"", false);
                due_control(&t);
                t.paged_on(
                    Lane::Control,
                    &|_, _| response(Disposition::Control, next, false, TaskOrders::default()),
                    wire::MAX_REPORT_BYTES,
                    false,
                )
                .unwrap()
                .unwrap();
                assert_eq!(active(&mut lock(&t.inner)).next, Position::FIRST);
                response(
                    Disposition::Ack {
                        accepted: Position::FIRST,
                    },
                    next,
                    true,
                    TaskOrders {
                        stop: vec![id],
                        ..TaskOrders::default()
                    },
                )
            },
            wire::MAX_REPORT_BYTES,
            false,
        )
        .unwrap()
        .unwrap();
        let mut g = lock(&t.inner);
        assert!(g.tasks[&wire::task_id(1)].stop.is_none());
        let a = active(&mut g);
        assert_eq!(a.next, next);
        assert!(!a.sweeping);
    }

    #[test]
    fn shutdown_flush_neither_waits_for_a_busy_page_nor_stalls_on_a_response_body() {
        use std::io::{BufRead, Write};
        let t = table();
        open(&t, false);
        due_page(&t);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = crate::client::ServerClient::with(
            &format!("http://{}", listener.local_addr().unwrap()),
            "test-token",
            Duration::from_secs(5),
        );
        {
            let _busy = lock(&t.sending);
            let at = Instant::now();
            t.flush_paged_until(&client, at + Duration::from_millis(100));
            assert!(at.elapsed() < Duration::from_millis(600));
            assert!(active(&mut lock(&t.inner)).pending.is_none());
        }
        let (sent, headers) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut input = std::io::BufReader::new(&stream);
            loop {
                let mut line = String::new();
                assert!(input.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n")
                .unwrap();
            sent.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(2));
        });
        let at = Instant::now();
        t.flush_paged_until(&client, at + Duration::from_millis(250));
        assert!(at.elapsed() < Duration::from_secs(1));
        headers.recv_timeout(Duration::from_secs(1)).unwrap();
        let mut g = lock(&t.inner);
        assert!(active(&mut g).pending.is_some());
        assert_eq!(active(&mut g).next, Position::FIRST);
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
