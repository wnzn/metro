//! Durable paging head, one exact-request receipt, and one publication
//! awaiting omission reconciliation, per authenticated logical runner.

use super::*;
use protocol::{
    Disposition, OpenDecision, OpenReply, OpenRequest, PageDecision, Position, Receipt, TerminalIds,
};
use sha2::{Digest, Sha256};
use wire::paging as protocol;

mod claims;
pub(crate) use claims::{bind_start_result, claim, complete};

#[cfg(test)]
mod tests;

const SWEEP_BATCH: usize = 256;

pub(super) fn init(conn: &Connection) -> rusqlite::Result<()> {
    for (name, kind) in [
        ("paging_epoch", "INTEGER"),
        ("paging_claim_instance", "TEXT"),
        ("paging_legacy_claim", "INTEGER NOT NULL DEFAULT 0"),
        ("paging_seen_epoch", "INTEGER"),
        ("paging_seen_snapshot", "INTEGER"),
        ("paging_defer_epoch", "INTEGER"),
        ("paging_defer_snapshot", "INTEGER"),
    ] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('runner_tasks') WHERE name = ?1)",
            [name],
            |r| r.get(0),
        )?;
        if !exists {
            conn.execute_batch(&format!(
                "ALTER TABLE runner_tasks ADD COLUMN {name} {kind}"
            ))?;
        }
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS runner_task_paging (
            runner_key TEXT PRIMARY KEY NOT NULL,
            epoch INTEGER NOT NULL,
            instance TEXT,
            opened_after INTEGER NOT NULL,
            snapshot INTEGER NOT NULL DEFAULT 1,
            page INTEGER NOT NULL DEFAULT 0,
            gen INTEGER NOT NULL DEFAULT 0,
            receipt_snapshot INTEGER,
            receipt_page INTEGER,
            receipt_digest BLOB,
            stop_after TEXT NOT NULL DEFAULT ''
         );
         CREATE TABLE IF NOT EXISTS runner_task_publications (
            runner_key TEXT PRIMARY KEY NOT NULL,
            epoch INTEGER NOT NULL,
            instance TEXT NOT NULL,
            snapshot INTEGER NOT NULL,
            gen INTEGER NOT NULL,
            after_id TEXT NOT NULL DEFAULT '',
            sweep_turn INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS runner_task_publication_turn
             ON runner_task_publications (sweep_turn, runner_key);
         CREATE INDEX IF NOT EXISTS runner_task_paging_sweep
             ON runner_tasks (runner_key, id)
             WHERE state IN ('running', 'stopping') AND instance IS NOT NULL;
         CREATE INDEX IF NOT EXISTS runner_task_paging_stop
             ON runner_tasks (runner_key, coalesce(instance, paging_claim_instance), id)
             WHERE state = 'stopping';
         CREATE TRIGGER IF NOT EXISTS runner_task_paging_retire_dedicated
         AFTER UPDATE OF runner_token_hash ON spaces
         WHEN OLD.runner_token_hash IS NOT NULL AND NEW.runner_token_hash IS NULL
         BEGIN
            DELETE FROM runner_task_publications WHERE runner_key = 'space:' || OLD.id;
            UPDATE runner_task_paging SET epoch = epoch + 1, instance = NULL, opened_after = epoch,
                snapshot = 1, page = 0, gen = 0, receipt_snapshot = NULL, receipt_page = NULL,
                receipt_digest = NULL, stop_after = '' WHERE runner_key = 'space:' || OLD.id;
            DELETE FROM runner_task_reports WHERE runner_key = 'space:' || OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS runner_task_paging_delete_space AFTER DELETE ON spaces BEGIN
            DELETE FROM runner_task_publications WHERE runner_key = 'space:' || OLD.id;
            DELETE FROM runner_task_paging WHERE runner_key = 'space:' || OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS runner_task_paging_delete_runner AFTER DELETE ON runners BEGIN
            DELETE FROM runner_task_publications WHERE runner_key = 'runner:' || OLD.id;
            DELETE FROM runner_task_paging WHERE runner_key = 'runner:' || OLD.id;
         END;",
    )
}

struct Head {
    session: protocol::Session,
    next: Position,
    generation: u64,
    receipt: Option<Receipt>,
}

impl Head {
    fn get(tx: &Connection, key: &str) -> rusqlite::Result<Option<Self>> {
        tx.query_row(
            "SELECT epoch, instance, opened_after, snapshot, page, gen, receipt_snapshot,
                    receipt_page, receipt_digest FROM runner_task_paging WHERE runner_key = ?1",
            [key],
            |r| {
                Ok(Self {
                    session: protocol::Session {
                        epoch: r.get::<_, i64>(0)? as u64,
                        instance: r.get(1)?,
                        opened_after: r.get::<_, i64>(2)? as u64,
                    },
                    next: Position {
                        snapshot: r.get::<_, i64>(3)? as u64,
                        page: r.get::<_, i64>(4)? as u64,
                    },
                    generation: r.get::<_, i64>(5)? as u64,
                    receipt: if let Some(snapshot) = r.get::<_, Option<i64>>(6)? {
                        Some(Receipt {
                            position: Position {
                                snapshot: snapshot as u64,
                                page: r.get::<_, i64>(7)? as u64,
                            },
                            digest: r.get(8)?,
                        })
                    } else {
                        None
                    },
                })
            },
        )
        .optional()
    }
}

pub(super) fn active_in(tx: &Connection, key: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM runner_task_paging WHERE runner_key = ?1
                        AND instance IS NOT NULL)",
        [key],
        |r| r.get(0),
    )
}

fn pending_in(tx: &Connection, key: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM runner_task_publications WHERE runner_key = ?1)",
        [key],
        |r| r.get(0),
    )
}

fn auth_of(runner: &Runner, headers: &axum::http::HeaderMap) -> ApiResult<ReportAuth> {
    Ok(ReportAuth {
        credential: runner.credential.clone(),
        token_hash: crate::auth::runner_token_hash(
            presented_token(headers).ok_or_else(ApiError::unauthorized)?,
        ),
        spaces: runner.spaces.clone(),
    })
}

fn fenced() -> Response {
    (
        StatusCode::GONE,
        [(protocol::FENCE_HEADER, protocol::SUPERSEDED_MARKER)],
    )
        .into_response()
}

fn encoded(body: Vec<u8>) -> Response {
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response()
}

fn invalid(body: &[u8], e: String) -> ApiError {
    if body.len() > wire::MAX_REPORT_BYTES {
        ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, e)
    } else {
        ApiError::bad_request(e)
    }
}

pub(super) async fn open(
    State(state): State<AppState>,
    runner: Runner,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult<Response> {
    let auth = auth_of(&runner, &headers)?;
    let key = key_of(&runner);
    let req = OpenRequest::parse(&body).map_err(|e| invalid(&body, e))?;
    db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Err(refused) = verify_report_auth(&tx, &auth)? {
            return Ok(Err(refused.error()));
        }
        let Some(reply) = open_in(&tx, &key, &req)? else {
            return Ok(Ok(fenced()));
        };
        let body = reply.encode().map_err(anyhow::Error::msg)?;
        tx.commit()?;
        Ok(Ok(encoded(body)))
    })
    .await?
}

fn open_in(tx: &Connection, key: &str, req: &OpenRequest) -> anyhow::Result<Option<OpenReply>> {
    let head = Head::get(tx, key)?;
    let (epoch, next) = match req.decide(head.as_ref().map(|head| &head.session)) {
        OpenDecision::Superseded => return Ok(None),
        OpenDecision::Resume => {
            let head = head.expect("resume requires a head");
            (head.session.epoch, head.next)
        }
        OpenDecision::Create => {
            let epoch = head.map_or(1, |h| h.session.epoch + 1);
            anyhow::ensure!(epoch <= wire::MAX_SAFE_INT, "task paging epoch exhausted");
            tx.execute(
                "INSERT INTO runner_task_paging (runner_key, epoch, instance, opened_after)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT (runner_key) DO UPDATE SET
                    epoch = excluded.epoch, instance = excluded.instance,
                    opened_after = excluded.opened_after, snapshot = 1, page = 0, gen = 0,
                    receipt_snapshot = NULL, receipt_page = NULL, receipt_digest = NULL,
                    receipt_terminal_ids = NULL, stop_after = ''",
                params![key, epoch as i64, req.instance, req.previous_epoch as i64],
            )?;
            (epoch, Position::FIRST)
        }
    };
    Ok(Some(OpenReply {
        epoch,
        next,
        sweep_pending: pending_in(tx, key)?,
    }))
}

#[derive(Default)]
struct TaskOrigin {
    epoch: Option<u64>,
    instance: Option<String>,
    seen_epoch: Option<u64>,
    seen_snapshot: Option<u64>,
    legacy_claim: bool,
}

impl TaskOrigin {
    fn observed_epoch(&self) -> Option<u64> {
        self.epoch.or(self.seen_epoch)
    }

    fn matches(&self, exchange: &Exchange<'_>, row: &TaskRow) -> bool {
        let expected = self.instance.as_deref().or(row.instance.as_deref());
        self.observed_epoch()
            .is_none_or(|epoch| epoch == exchange.epoch)
            && expected == Some(exchange.instance)
            && row
                .instance
                .as_deref()
                .is_none_or(|i| i == exchange.instance)
    }

    fn unbound_legacy(&self, row: &TaskRow) -> bool {
        self.legacy_claim
            && self.observed_epoch().is_none()
            && self.instance.is_none()
            && row.instance.is_none()
            && !row.start_ack
            && row.state.is_live()
    }
}

fn origin(tx: &Connection, id: &str) -> rusqlite::Result<TaskOrigin> {
    tx.query_row(
        "SELECT paging_epoch, paging_claim_instance, paging_seen_epoch, paging_seen_snapshot,
                paging_legacy_claim FROM runner_tasks WHERE id = ?1",
        [id],
        |r| {
            Ok(TaskOrigin {
                epoch: r.get::<_, Option<i64>>(0)?.map(|epoch| epoch as u64),
                instance: r.get(1)?,
                seen_epoch: r.get::<_, Option<i64>>(2)?.map(|epoch| epoch as u64),
                seen_snapshot: r.get::<_, Option<i64>>(3)?.map(|snapshot| snapshot as u64),
                legacy_claim: r.get(4)?,
            })
        },
    )
}

fn assigned(tx: &Connection, row: &TaskRow, key: &str) -> rusqlite::Result<bool> {
    Ok(assignment_in(tx, &row.space_id)?
        .is_some_and(|(current, fence)| current == key && fence == row.fence))
}

struct Exchange<'a> {
    key: &'a str,
    instance: &'a str,
    epoch: u64,
}

impl Exchange<'_> {
    fn readable(&self, tx: &Connection, id: &str) -> rusqlite::Result<bool> {
        let Some(row) = get_in(tx, id)? else {
            return Ok(false);
        };
        Ok(row.runner_key == self.key
            && row.state != TaskState::Lost
            && row.instance.as_deref() == Some(self.instance)
            && origin(tx, &row.id)?.matches(self, &row)
            && assigned(tx, &row, self.key)?)
    }

    fn page_effects(
        &self,
        tx: &Connection,
        page: &protocol::Page,
        rejected: Vec<String>,
        inner: &Inner,
        replay: bool,
    ) -> anyhow::Result<Reconciled> {
        if replay {
            let mut out = Reconciled::default();
            for id in rejected {
                out.refuse(&id);
            }
            for entry in &page.tasks {
                let Some(row) = get_in(tx, &entry.id)? else {
                    out.refuse(&entry.id);
                    continue;
                };
                if row.runner_key != self.key
                    || row.space_id != entry.space_id
                    || !assigned(tx, &row, self.key)?
                {
                    out.refuse(&entry.id);
                    continue;
                }
                let origin = origin(tx, &row.id)?;
                if origin.unbound_legacy(&row) {
                    continue;
                }
                if !origin.matches(self, &row) {
                    out.refuse(&entry.id);
                    continue;
                }
                if !row.registered_by(self.instance, page.generation) {
                    continue;
                }
                if !row.state.is_live() && entry.state == ReportedState::Running {
                    out.refuse(&entry.id);
                    continue;
                }
                if row.state == TaskState::Stopping {
                    out.stop.push(entry.id.clone());
                }
                if row.state.is_live()
                    && entry.state == ReportedState::Running
                    && origin.seen_epoch == Some(self.epoch)
                    && origin.seen_snapshot == Some(page.position.snapshot)
                    && !inner
                        .live
                        .contains_key(&(self.key.to_owned(), entry.id.clone()))
                {
                    out.live
                        .push((entry.id.clone(), entry.tail.clone(), entry.output_bytes));
                }
            }
            return Ok(out);
        }
        let known = page
            .tasks
            .iter()
            .filter_map(|task| {
                inner
                    .live
                    .get(&(self.key.to_owned(), task.id.clone()))
                    .map(|live| (task.id.clone(), live.clone()))
            })
            .collect();
        let report = ParsedReport {
            instance: self.instance.to_owned(),
            generation: page.generation,
            tasks: page.tasks.clone(),
            rejected,
            reads: Vec::new(),
            rejected_reads: Vec::new(),
        };
        reconcile_entries_in(tx, self.key, &report, &known, |row, entry| {
            if !assigned(tx, row, self.key)? {
                return Ok(EntryAccess::AssignmentChanged);
            }
            let origin = origin(tx, &row.id)?;
            if origin.unbound_legacy(row) {
                // A real legacy claim may not have returned its instance
                // yet. Ack the page without trusting this entry.
                return Ok(EntryAccess::Deferred);
            }
            if !origin.matches(self, row) {
                return Ok(EntryAccess::Refused);
            }
            if !row.registered_by(self.instance, page.generation) {
                return Ok(EntryAccess::Deferred);
            }
            if row.state.is_live() {
                tx.execute(
                    "UPDATE runner_tasks SET paging_seen_epoch = ?2, paging_seen_snapshot = ?3
                     WHERE id = ?1",
                    params![entry.id, self.epoch as i64, page.position.snapshot as i64],
                )?;
            }
            Ok(EntryAccess::Current)
        })
    }
}

pub(super) async fn post(
    State(state): State<AppState>,
    runner: Runner,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult<Response> {
    let auth = auth_of(&runner, &headers)?;
    let key = key_of(&runner);
    let digest = Sha256::digest(&body).into();
    let parsed = protocol::Request::parse(&body).map_err(|e| invalid(&body, e))?;
    let tasks = state.tasks.clone();
    db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Err(refused) = verify_report_auth(&tx, &auth)? {
            return Ok(Err(refused.error()));
        }
        let request = parsed.request;
        let Some(head) = Head::get(&tx, &key)?.filter(|head| {
            head.session.epoch == request.epoch
                && head.session.instance.as_deref() == Some(&request.instance)
        }) else {
            return Ok(Ok(fenced()));
        };
        let exchange = Exchange {
            key: &key,
            instance: &request.instance,
            epoch: request.epoch,
        };
        let mut inner = tasks.lock();
        let (mut done, progress, published) = accept_in(
            &tx,
            &exchange,
            head,
            request.page,
            parsed.rejected_tasks,
            digest,
            &inner,
        )?;

        let now = now_ms();
        let written = done.changed
            || inner
                .report_written
                .get(&key)
                .is_none_or(|(i, at)| i != &request.instance || now - at >= REPORT_WRITE_EVERY_MS);
        if written {
            record_report_in(&tx, &key, &request.instance, now)?;
        }
        let mut orders = TaskOrders {
            stop: std::mem::take(&mut done.stop),
            forget: std::mem::take(&mut done.forget),
            reads: Vec::new(),
        };
        for list in [&mut orders.stop, &mut orders.forget] {
            list.sort_unstable();
            list.dedup();
        }
        exchange.stop_orders(&tx, &mut orders.stop)?;
        let (answers, refused) =
            exchange.answers(&tx, &inner, request.reads, parsed.rejected_reads)?;
        orders.reads = exchange.read_orders(&tx, &inner, &answers, &refused)?;
        let sent: Vec<_> = orders.reads.iter().map(|order| order.id.clone()).collect();
        let Ok(body) =
            (protocol::Reply { progress, orders }).encode_with_terminal(&done.terminal_ids)
        else {
            return Ok(Ok(StatusCode::PAYLOAD_TOO_LARGE.into_response()));
        };
        tx.commit()?;
        inner.reports.insert(key.clone(), now);
        if written {
            inner
                .report_written
                .insert(key.clone(), (request.instance, now));
        }
        for (id, tail, output_bytes) in done.live {
            let live = inner.live.entry((key.clone(), id)).or_default();
            if tail.is_some() {
                live.tail = tail;
            }
            live.output_bytes = output_bytes;
        }
        finish_reads(&mut inner, &key, answers, &refused, &sent);
        drop(inner);
        tasks.announce(&done.ended);
        if published {
            tasks.paging_sweep.notify_one();
        }
        Ok(Ok(encoded(body)))
    })
    .await?
}

fn accept_in(
    tx: &Connection,
    exchange: &Exchange<'_>,
    head: Head,
    incoming: Option<protocol::Page>,
    rejected: Vec<String>,
    digest: [u8; 32],
    inner: &Inner,
) -> anyhow::Result<(Reconciled, protocol::Progress, bool)> {
    let mut done = Reconciled::default();
    let mut progress = protocol::Progress {
        next: head.next,
        sweep_pending: pending_in(tx, exchange.key)?,
        disposition: Disposition::Control,
    };
    let mut published = false;
    if let Some(page) = incoming {
        let position = page.position;
        let receipt = Receipt { position, digest };
        let decision =
            protocol::decide_page(head.next, head.receipt, receipt, progress.sweep_pending);
        progress.disposition = match decision {
            PageDecision::Replay => {
                done = exchange.page_effects(tx, &page, rejected, inner, true)?;
                let ids: Option<String> = tx.query_row(
                    "SELECT receipt_terminal_ids FROM runner_task_paging WHERE runner_key = ?1",
                    [exchange.key],
                    |r| r.get(0),
                )?;
                done.terminal_ids = match ids {
                    Some(ids) => serde_json::from_str::<TerminalIds>(&ids)?,
                    None => TerminalIds::default(),
                };
                Disposition::Ack { accepted: position }
            }
            PageDecision::SweepPending => Disposition::SweepPending,
            PageDecision::Accept
                if page.generation >= head.generation
                    && (position.page == 0 || page.generation == head.generation) =>
            {
                let Some(next) = position.after(page.final_page) else {
                    progress.disposition = Disposition::Conflict;
                    return Ok((done, progress, false));
                };
                done = exchange.page_effects(tx, &page, rejected, inner, false)?;
                let terminal_ids = if done.terminal_ids.as_slice().is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(&done.terminal_ids)?)
                };
                tx.execute(
                    "UPDATE runner_task_paging SET snapshot = ?2, page = ?3, gen = ?4,
                        receipt_snapshot = ?5, receipt_page = ?6, receipt_digest = ?7,
                        receipt_terminal_ids = ?8
                     WHERE runner_key = ?1",
                    params![
                        exchange.key,
                        next.snapshot as i64,
                        next.page as i64,
                        page.generation as i64,
                        position.snapshot as i64,
                        position.page as i64,
                        digest.as_slice(),
                        terminal_ids,
                    ],
                )?;
                if page.final_page {
                    tx.execute(
                        "INSERT INTO runner_task_publications
                             (runner_key, epoch, instance, snapshot, gen, sweep_turn)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            exchange.key,
                            exchange.epoch as i64,
                            exchange.instance,
                            position.snapshot as i64,
                            page.generation as i64,
                            next_sweep_turn(tx)?
                        ],
                    )?;
                    progress.sweep_pending = true;
                    published = true;
                }
                progress.next = next;
                Disposition::Ack { accepted: position }
            }
            _ => Disposition::Conflict,
        };
    }
    Ok((done, progress, published))
}

impl Exchange<'_> {
    fn stop_orders(&self, tx: &Connection, stop: &mut Vec<String>) -> rusqlite::Result<()> {
        let after: String = tx.query_row(
            "SELECT stop_after FROM runner_task_paging WHERE runner_key = ?1",
            [self.key],
            |r| r.get(0),
        )?;
        let mut last = after.clone();
        let mut visited = 0;
        for (bound, wrap) in [(&after[..], false), ("", true)] {
            // Advance over a bounded candidate window, including a fenced
            // row if its assignment hook hasn't cleaned it up yet.
            let mut stmt = tx.prepare_cached(
                "WITH candidates AS MATERIALIZED (
                    SELECT id, space_id, runner_key, fence, paging_epoch, paging_seen_epoch
                    FROM runner_tasks WHERE runner_key = ?1 AND state = 'stopping'
                      AND coalesce(instance, paging_claim_instance) = ?2
                      AND id > ?3 AND (NOT ?4 OR id <= ?5)
                    ORDER BY id LIMIT ?7
                 )
                 SELECT t.id, coalesce(
                   coalesce(t.paging_epoch, t.paging_seen_epoch, ?6) = ?6
                   AND t.fence = coalesce(s.runner_drop_before, c.runner_drop_before)
                   AND t.runner_key = CASE WHEN a.runner_id IS NOT NULL THEN 'runner:' || a.runner_id
                                           WHEN s.runner_token_hash IS NOT NULL THEN 'space:' || s.id
                                           WHEN c.runner_id IS NOT NULL THEN 'runner:' || c.runner_id END,
                   0
                 )
                 FROM candidates t LEFT JOIN spaces s ON s.id = t.space_id
                 LEFT JOIN space_runners a ON a.space_id = s.id
                 LEFT JOIN chat_scopes c ON c.scope_id = t.space_id
                 ORDER BY t.id",
            )?;
            for candidate in stmt.query_map(
                params![
                    self.key,
                    self.instance,
                    bound,
                    wrap,
                    after,
                    self.epoch as i64,
                    (SWEEP_BATCH - visited) as i64
                ],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
            )? {
                let (id, eligible) = candidate?;
                if eligible && !stop.contains(&id) {
                    stop.push(id.clone());
                }
                last = id;
                visited += 1;
            }
            if visited == SWEEP_BATCH {
                break;
            }
        }
        tx.execute(
            "UPDATE runner_task_paging SET stop_after = ?2 WHERE runner_key = ?1",
            params![self.key, last],
        )?;
        Ok(())
    }

    fn answers(
        &self,
        tx: &Connection,
        inner: &Inner,
        answers: Vec<ReadAnswer>,
        rejected: Vec<String>,
    ) -> rusqlite::Result<(HashMap<String, ReadAnswer>, HashSet<String>)> {
        let mut valid = HashMap::new();
        for answer in answers {
            if let Some(wait) = inner.waiting.get(&answer.id)
                && wait.key == self.key
                && wait.task_id == answer.task_id
                && self.readable(tx, &answer.task_id)?
            {
                valid.entry(answer.id.clone()).or_insert(answer);
            }
        }
        let mut refused = HashSet::new();
        for id in rejected {
            if let Some(wait) = inner.waiting.get(&id)
                && wait.key == self.key
                && self.readable(tx, &wait.task_id)?
                && !valid.contains_key(&id)
            {
                refused.insert(id);
            }
        }
        Ok((valid, refused))
    }

    fn read_orders(
        &self,
        tx: &Connection,
        inner: &Inner,
        answers: &HashMap<String, ReadAnswer>,
        refused: &HashSet<String>,
    ) -> rusqlite::Result<Vec<ReadOrder>> {
        let mut reads = Vec::new();
        for order in inner.reads.get(self.key).into_iter().flatten() {
            if inner.waiting.contains_key(&order.id)
                && !answers.contains_key(&order.id)
                && !refused.contains(&order.id)
                && self.readable(tx, &order.task_id)?
            {
                reads.push(order.clone());
                if reads.len() == wire::MAX_READS_PER_ORDER {
                    break;
                }
            }
        }
        Ok(reads)
    }
}

fn finish_reads(
    inner: &mut Inner,
    key: &str,
    answers: HashMap<String, ReadAnswer>,
    refused: &HashSet<String>,
    sent: &[String],
) {
    for (id, answer) in answers {
        if let Some(wait) = inner.waiting.remove(&id) {
            let _ = wait.tx.send(answer);
        }
    }
    for id in refused {
        inner.waiting.remove(id);
    }
    if let Some(queue) = inner.reads.get_mut(key) {
        let mut repeat = Vec::new();
        queue.retain(|order| {
            if sent.contains(&order.id) {
                repeat.push(order.clone());
                false
            } else {
                inner.waiting.contains_key(&order.id)
            }
        });
        queue.extend(repeat);
        if queue.is_empty() {
            inner.reads.remove(key);
        }
    }
}

struct Publication {
    key: String,
    epoch: u64,
    instance: String,
    snapshot: u64,
    generation: u64,
    after: String,
}

// New publications and unfinished batches join the same durable FIFO.
// Only outstanding turns matter: an empty queue can start at zero again.
// SQLite orders BLOBs after integers and compares BLOBs bytewise. Widen to
// a big-endian BLOB rather than letting SQLite promote overflow to REAL.
// At an all-ones BLOB, its extension sorts after the shorter prefix.
fn next_sweep_turn(tx: &Connection) -> anyhow::Result<rusqlite::types::Value> {
    use rusqlite::types::Value as SqlValue;
    let tail = tx
        .query_row(
            "SELECT sweep_turn FROM runner_task_publications
         ORDER BY sweep_turn DESC, runner_key DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match tail {
        None => SqlValue::Integer(0),
        Some(SqlValue::Integer(i64::MAX)) => SqlValue::Blob(vec![0; 8]),
        Some(SqlValue::Integer(last)) => SqlValue::Integer(last + 1),
        Some(SqlValue::Blob(mut turn)) if !turn.is_empty() => {
            let mut carry = true;
            for byte in turn.iter_mut().rev() {
                let (next, overflow) = byte.overflowing_add(1);
                *byte = next;
                carry = overflow;
                if !carry {
                    break;
                }
            }
            if carry {
                // The next block sorts after the all-ones prefix.
                turn.fill(255);
                turn.extend_from_slice(&[0; 8]);
            }
            SqlValue::Blob(turn)
        }
        _ => anyhow::bail!("invalid persisted paged task sweep turn"),
    })
}

fn sweep_batch(tx: &Connection, inner: &Inner) -> anyhow::Result<Option<Vec<TaskEnded>>> {
    let publication = tx
        .query_row(
            "SELECT runner_key, epoch, instance, snapshot, gen, after_id
         FROM runner_task_publications ORDER BY sweep_turn, runner_key LIMIT 1",
            [],
            |r| {
                Ok(Publication {
                    key: r.get(0)?,
                    epoch: r.get::<_, i64>(1)? as u64,
                    instance: r.get(2)?,
                    snapshot: r.get::<_, i64>(3)? as u64,
                    generation: r.get::<_, i64>(4)? as u64,
                    after: r.get(5)?,
                })
            },
        )
        .optional()?;
    let Some(p) = publication else {
        return Ok(None);
    };
    let batch = rows_where(
        tx,
        "runner_key = ?1 AND id > ?2 AND state IN ('running', 'stopping')
         AND instance IS NOT NULL ORDER BY id LIMIT ?3",
        params![p.key, p.after, SWEEP_BATCH as i64],
    )?;
    let mut ended = Vec::new();
    for row in &batch {
        if !assigned(tx, row, &p.key)? {
            continue;
        }
        let deferred: bool = tx.query_row(
            "SELECT coalesce(paging_defer_epoch = ?2 AND paging_defer_snapshot >= ?3, 0)
             FROM runner_tasks WHERE id = ?1",
            params![row.id, p.epoch as i64, p.snapshot as i64],
            |r| r.get(0),
        )?;
        if deferred {
            continue;
        }
        let origin = origin(tx, &row.id)?;
        let instance = row.instance.as_deref();
        let same =
            origin.observed_epoch().is_none_or(|e| e == p.epoch) && instance == Some(&p.instance);
        let reason = if same {
            let seen =
                origin.seen_epoch == Some(p.epoch) && origin.seen_snapshot == Some(p.snapshot);
            // A legacy running report may have left a provisional
            // instance/gen while its start result is pending. A deferred
            // page entry has no seen mark, but it cannot authorize loss.
            if seen || !row.registered_by(&p.instance, p.generation) {
                continue;
            }
            reason::RUNNER_LOST
        } else if origin.observed_epoch().is_none_or(|e| e < p.epoch) {
            reason::RUNNER_RESTARTED
        } else {
            continue;
        };
        let known = inner.live.get(&(p.key.clone(), row.id.clone()));
        if let Some(e) = end_in(
            tx,
            &row.id,
            End {
                how: lost(reason),
                tail: known.and_then(|l| l.tail.clone()),
                tail_confirmed: false,
                output_bytes: known.map(|l| l.output_bytes),
                wake: None,
            },
        )? {
            ended.push(e);
        }
    }
    if batch.len() < SWEEP_BATCH {
        tx.execute(
            "DELETE FROM runner_task_publications WHERE runner_key = ?1",
            [&p.key],
        )?;
    } else {
        tx.execute(
            "UPDATE runner_task_publications SET after_id = ?2, sweep_turn = ?3
             WHERE runner_key = ?1",
            params![
                p.key,
                batch.last().expect("nonempty batch").id,
                next_sweep_turn(tx)?
            ],
        )?;
    }
    Ok(Some(ended))
}

pub(super) fn spawn(state: AppState) {
    tokio::spawn(async move {
        loop {
            state.tasks.paging_sweep.notified().await;
            loop {
                if state.decisions.shutting_down() {
                    return;
                }
                match sweep_once(&state).await {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        tracing::error!(error = %format!("{e:#}"), "paged task omission sweep");
                        break;
                    }
                }
                tokio::task::yield_now().await;
            }
        }
    });
}

pub(super) async fn sweep_once(state: &AppState) -> anyhow::Result<bool> {
    let tasks = state.tasks.clone();
    let ended = state
        .db
        .call(move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let ended = sweep_batch(&tx, &tasks.lock())?;
            tx.commit()?;
            Ok(ended)
        })
        .await?;
    if let Some(ended) = ended {
        state.tasks.announce(&ended);
        return Ok(true);
    }
    Ok(false)
}
