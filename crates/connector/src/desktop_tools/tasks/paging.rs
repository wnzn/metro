//! The built-in runner's paged transport. The cursor is local authority:
//! `open.next` and control replies never acknowledge unconfirmed bytes.
use super::*;
use metro_runner_ext::tasks::paging as protocol;
use std::ops::Bound::{Excluded, Included, Unbounded};

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(super) struct Scan {
    pub cutoff: u64,
    after: Option<String>,
    through: Option<String>,
}

impl Scan {
    pub fn protects(&self, id: &str, task: &Task) -> bool {
        task.registration.is_some_and(|r| r <= self.cutoff)
            && self.after.as_deref().is_none_or(|after| id > after)
    }
}

struct Pending {
    body: Vec<u8>,
    accepted: protocol::Position,
    next: protocol::Position,
    final_page: bool,
    after: Option<String>,
    /// Sorted by ID, with registrations frozen alongside the exact bytes.
    visited: Vec<(String, u64)>,
    terminals: Vec<SentTerminal>,
}

#[derive(Clone)]
pub(super) enum RequestKind {
    Open,
    Page,
    Control(Vec<String>),
}

pub(super) struct Exchange {
    pub path: &'static str,
    pub body: Vec<u8>,
    pub kind: RequestKind,
}

pub(super) struct Paging {
    base: u64,
    open: Vec<u8>,
    open_retry: Instant,
    pub epoch: Option<u64>,
    pub opening: bool,
    position: protocol::Position,
    pending: Option<Pending>,
    sweep: bool,
    page_deferred: bool,
    conflict: bool,
    next_control: Instant,
    last_was_control: bool,
    next_snapshot: Instant,
    page_retry: Instant,
    pub completed: u64,
    pub issue: Option<&'static str>,
}

impl Paging {
    pub fn new(instance: &str, base: u64) -> Self {
        let now = Instant::now();
        Self {
            base,
            open: protocol::OpenRequest {
                instance: instance.into(),
                previous_epoch: base,
            }
            .encode()
            .expect("valid claim offer and local instance"),
            open_retry: now,
            epoch: None,
            opening: true,
            position: protocol::Position::FIRST,
            pending: None,
            sweep: false,
            page_deferred: false,
            conflict: false,
            next_control: now,
            last_was_control: false,
            next_snapshot: now,
            page_retry: now,
            completed: 0,
            issue: None,
        }
    }

    pub fn reconnect(&mut self) {
        self.opening = true;
        self.open_retry = Instant::now();
        self.page_retry = Instant::now();
        // A received open must not turn an outstanding page into an ack.
        self.conflict = false;
        self.page_deferred = false;
    }

    pub fn plan(
        &mut self,
        instance: &str,
        table: &mut Table,
        finalizing: bool,
    ) -> Option<Exchange> {
        let now = Instant::now();
        if self.opening {
            if now < self.open_retry {
                return None;
            }
            return Some(Exchange {
                path: protocol::OPEN_PATH,
                body: self.open.clone(),
                kind: RequestKind::Open,
            });
        }
        let epoch = self.epoch?;
        let control_due = now >= self.next_control;
        if !control_due || self.last_was_control {
            // A slow control can already be due again when it returns.
            // Give an eligible page its turn even in that case. Conversely,
            // a page never gets two turns while control is due.
            if let Some(page) = self.plan_page(instance, epoch, table, finalizing, now) {
                self.last_was_control = false;
                return Some(page);
            }
        }
        if control_due {
            self.next_control = now + wire::REPORT_EVERY;
            self.last_was_control = true;
            let mut request = protocol::Request {
                instance: instance.into(),
                epoch,
                page: None,
                reads: Vec::new(),
            };
            let mut body = request.encode().ok()?;
            for answer in table.answers.iter().take(protocol::MAX_READ_ANSWERS) {
                request.reads.push(answer.clone());
                match request.encode() {
                    Ok(encoded) => body = encoded,
                    Err(_) => {
                        request.reads.pop();
                        break;
                    }
                }
            }
            return Some(Exchange {
                path: protocol::REPORT_PATH,
                body,
                kind: RequestKind::Control(request.reads.into_iter().map(|r| r.id).collect()),
            });
        }
        None
    }

    fn plan_page(
        &mut self,
        instance: &str,
        epoch: u64,
        table: &mut Table,
        finalizing: bool,
        now: Instant,
    ) -> Option<Exchange> {
        if self.conflict
            || now < self.page_retry
            || (self.sweep && (self.pending.is_none() || self.page_deferred))
        {
            return None;
        }
        if self.pending.is_none() {
            if table.scan.is_none() && table.tasks.is_empty() && self.completed > 0 && !finalizing {
                return None; // Empty steady-state needs control, not repeated sweeps.
            }
            if table.scan.is_none() && (now < self.next_snapshot && !finalizing) {
                return None;
            }
            self.pending = build(instance, epoch, self.position, table);
        }
        self.pending.as_ref().map(|p| Exchange {
            path: protocol::REPORT_PATH,
            body: p.body.clone(),
            kind: RequestKind::Page,
        })
    }

    pub fn reply(&mut self, shared: &Shared, kind: RequestKind, body: &[u8]) -> bool {
        match kind {
            RequestKind::Open => {
                let Ok(reply) = protocol::OpenReply::parse(body) else {
                    return false;
                };
                // A fresh CAS allocates the next epoch. Resume must return
                // the same epoch, never reinterpret a later cursor as ack.
                let expected = self.epoch.or_else(|| self.base.checked_add(1));
                if Some(reply.epoch) != expected {
                    self.issue = Some(
                        "Task paging returned a different epoch; waiting without falling back.",
                    );
                    return false;
                }
                self.epoch = Some(reply.epoch);
                self.opening = false;
                self.sweep = reply.sweep_pending;
                self.conflict = self.pending.is_none() && reply.next != self.position;
                self.issue = self.conflict.then_some(
                    "Task paging cursor diverged; only Stop and output reads are being polled.",
                );
                self.next_control = Instant::now();
                self.last_was_control = false;
                lock(&shared.table).paged = true;
                true
            }
            kind => {
                let Ok(reply) = protocol::Reply::parse_with_terminal(body) else {
                    return false;
                };
                let mut acknowledged = None;
                match kind {
                    RequestKind::Control(ids) => {
                        if let Some(p) = reply
                            .progress
                            .filter(|p| p.disposition == protocol::Disposition::Control)
                        {
                            // Only a control reply acknowledges this batch. Keep
                            // it buffered on bad progress so repeated read orders
                            // cannot replace the original answers.
                            lock(&shared.table).answers.retain(|r| !ids.contains(&r.id));
                            self.sweep = p.sweep_pending;
                        }
                    }
                    RequestKind::Page => {
                        let Some(pending) = &self.pending else {
                            return false;
                        };
                        if let Some(p) = reply.progress {
                            self.sweep = p.sweep_pending;
                            if p.disposition
                                == (protocol::Disposition::Ack {
                                    accepted: pending.accepted,
                                })
                                && p.next == pending.next
                            {
                                let page =
                                    acknowledged.insert(self.pending.take().expect("matched page"));
                                let mut table = lock(&shared.table);
                                Shared::confirm_terminals(
                                    &mut table,
                                    reply.confirmed_terminals(
                                        page.accepted,
                                        page.next,
                                        &page.terminals,
                                    ),
                                );
                                for (id, registration) in &page.visited {
                                    if table.tasks.get(id).is_some_and(|task| {
                                        task.registration == Some(*registration)
                                            && Shared::expire_task(task)
                                    }) {
                                        table.tasks.remove(id);
                                    }
                                }
                                self.position = page.next;
                                self.conflict = false;
                                self.page_deferred = false;
                                self.issue = None;
                                if page.final_page {
                                    table.scan = None;
                                    self.completed += 1;
                                    self.next_snapshot = Instant::now() + wire::REPORT_EVERY;
                                } else if let Some(scan) = &mut table.scan {
                                    scan.after.clone_from(&page.after);
                                }
                            } else if p.disposition == protocol::Disposition::Conflict {
                                self.conflict = true;
                                self.issue = Some(
                                    "Task paging cursor diverged; only Stop and output reads are being polled.",
                                );
                            } else {
                                self.page_deferred =
                                    p.disposition == protocol::Disposition::SweepPending;
                                self.page_retry = Instant::now() + wire::REPORT_EVERY;
                            }
                        } else {
                            self.page_retry = Instant::now() + wire::REPORT_EVERY;
                        }
                        // Even an unusable ACK can carry valid orders. Bind
                        // IDs in this page to the original registrations,
                        // not to whatever owns those IDs at retry time.
                        let page = acknowledged
                            .as_ref()
                            .or(self.pending.as_ref())
                            .expect("sent page");
                        shared.apply_orders_for(reply.orders, &page.visited);
                        return true;
                    }
                    RequestKind::Open => unreachable!(),
                }
                shared.apply_orders(reply.orders);
                true
            }
        }
    }

    pub fn retry(&mut self, kind: &RequestKind) {
        match kind {
            RequestKind::Open => self.open_retry = Instant::now() + wire::REPORT_EVERY,
            RequestKind::Page => self.page_retry = Instant::now() + wire::REPORT_EVERY,
            RequestKind::Control(_) => {}
        }
    }
}

/// Walk at most one bounded batch of keys per invocation, without cloning
/// the table. Use exact encoded entry sizes. An empty final page acts as
/// the snapshot delimiter, including when the table was empty at start.
fn build(
    instance: &str,
    epoch: u64,
    position: protocol::Position,
    table: &mut Table,
) -> Option<Pending> {
    let scan = table.scan.get_or_insert_with(|| Scan {
        cutoff: table.generation,
        after: None,
        through: table.tasks.last_key_value().map(|(id, _)| id.clone()),
    });
    let mut request = protocol::Request {
        instance: instance.into(),
        epoch,
        reads: Vec::new(),
        page: Some(protocol::Page {
            position,
            generation: scan.cutoff,
            final_page: true,
            tasks: Vec::new(),
        }),
    };
    // `false` consumes one more byte than `true`; each entry also needs a
    // comma except the first. Overestimate by one comma, never undercount.
    let mut size = request.encode().ok()?.len() + 1;
    let mut visited = Vec::new();
    let mut terminals = Vec::new();
    let mut after = scan.after.clone();
    let mut exhausted = true;
    if let Some(through) = &scan.through
        && scan.after.as_ref().is_none_or(|after| after < through)
    {
        let lower = scan.after.as_ref().map_or(Unbounded, Excluded);
        for (i, (id, task)) in table
            .tasks
            .range::<String, _>((lower, Included(through)))
            .enumerate()
        {
            if i == protocol::MAX_PAGE_TASKS {
                exhausted = false;
                break;
            }
            if let Some(registration) = task.registration.filter(|&r| r <= scan.cutoff) {
                let ring = lock(&task.out);
                let entry = match &task.end {
                    None => ReportedTask::running(
                        id,
                        &task.space_id,
                        task.started_at,
                        ring.total,
                        Some(ring.tail()),
                    ),
                    Some(end) => ReportedTask::ended(
                        id,
                        &task.space_id,
                        task.started_at,
                        ring.total,
                        ring.tail(),
                        end.ended,
                        end.at,
                    ),
                };
                let cost = serde_json::to_vec(&entry).ok()?.len() + 1;
                if size + cost > wire::MAX_REPORT_BYTES {
                    exhausted = false;
                    break;
                }
                size += cost;
                terminals.extend(SentTerminal::from_entry(&entry, registration));
                request.page.as_mut()?.tasks.push(entry);
                visited.push((id.clone(), registration));
            }
            after = Some(id.clone());
        }
    }
    if visited.is_empty() && !exhausted {
        // We've only walked post-cutoff keys; no page or ack is needed.
        scan.after = after;
        return None;
    }
    request.page.as_mut()?.final_page = exhausted;
    Some(Pending {
        body: request.encode().ok()?,
        accepted: position,
        next: position.after(exhausted)?,
        final_page: exhausted,
        after,
        visited,
        terminals,
    })
}
