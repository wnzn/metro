//! Background tasks started from a personal Chat: what happens when one ends.
//!
//! The end is a `task_ended` event in the conversation the task was started
//! from (the main Chat, or that Chat thread), written in the same
//! transaction as the row that ends the task. When the Chat's agent is to
//! hear of it (a wake: not when the agent itself stopped it), a durable row
//! in `chat_wakes` is written with it. A drain then starts a Chat turn in
//! that conversation, as its owner, with the end as its trigger, queued in
//! the person's line like any message: the turn that started the task has
//! ended by then, or the wake waits for it. Several ends of one conversation
//! make one turn (the latest is its trigger; the earlier ones are in its
//! history).
//!
//! Unlike a room's, a Chat wake isn't delivered into a run that is still
//! going; it always starts its own turn. Nothing else about a task changes:
//! the same shell policy, approvals and fences apply, and the task outlives
//! the turn that started it.
//!
//! A wake whose conversation is deleted or cleared while it waits goes with
//! it (the task rows are deleted, and the rows here follow by foreign key),
//! and writes no event and starts no turn. After a restart, wakes older than
//! an hour are dropped with a visible note and never run
//! ([`crate::decisions::STALE_AFTER`]).

use std::collections::BTreeMap;

use rusqlite::{Connection, TransactionBehavior, params};

use crate::AppState;
use crate::db::{Addressed, Author, Db, actor, kind};
use crate::tasks::{CHAT_MAIN, Refusal, TaskEnded};

pub(crate) fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_wakes (
             task_id       TEXT PRIMARY KEY NOT NULL REFERENCES runner_tasks (id) ON DELETE CASCADE,
             user_id       TEXT NOT NULL,
             thread_id     TEXT,
             event_id      INTEGER NOT NULL,
             origin_run_id TEXT NOT NULL,
             claimed_by    TEXT,
             created_at    INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS chat_wakes_group
             ON chat_wakes (claimed_by, user_id, thread_id, event_id);",
    )
}

/// Store the wake of a Chat task's end, in the transaction that wrote the
/// end's event. The thread (or the main Chat) is where the task started.
pub(crate) fn insert_in(conn: &Connection, end: &TaskEnded) -> anyhow::Result<()> {
    let Some(event) = end.event_id else {
        return Ok(());
    };
    let thread = (end.room_id != CHAT_MAIN).then_some(end.room_id.as_str());
    conn.execute(
        "INSERT INTO chat_wakes (task_id, user_id, thread_id, event_id, origin_run_id,
             claimed_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, (SELECT epoch FROM temp.wake_epoch), ?6)",
        params![
            end.task_id,
            end.started_by,
            thread,
            event,
            end.run_id,
            end.created_at
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
struct Row {
    task: String,
    user: String,
    thread: Option<String>,
    event: i64,
}

fn rows_in(conn: &Connection, epoch: &str) -> rusqlite::Result<Vec<Row>> {
    let mut stmt = conn.prepare(
        "SELECT task_id, user_id, thread_id, event_id FROM chat_wakes
         WHERE claimed_by = ?1 ORDER BY created_at, event_id",
    )?;
    stmt.query_map([epoch], |r| {
        Ok(Row {
            task: r.get(0)?,
            user: r.get(1)?,
            thread: r.get(2)?,
            event: r.get(3)?,
        })
    })?
    .collect()
}

/// Take every wake of this process, one conversation at a time: the rows go
/// in one transaction, the latest end of each conversation is returned with
/// the conversation and its owner. A wake whose event is gone (cleared or
/// deleted since) is dropped without a word.
fn take_in(
    conn: &mut Connection,
    epoch: &str,
) -> anyhow::Result<Vec<(String, Option<String>, crate::db::Event)>> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows = rows_in(&tx, epoch)?;
    let mut groups: BTreeMap<(String, Option<String>), Vec<Row>> = BTreeMap::new();
    for r in rows {
        groups
            .entry((r.user.clone(), r.thread.clone()))
            .or_default()
            .push(r);
    }
    let mut out = Vec::new();
    for ((user, thread), rows) in groups {
        let mut last = None;
        for r in &rows {
            tx.execute(
                "DELETE FROM chat_wakes WHERE task_id = ?1 AND claimed_by = ?2",
                params![r.task, epoch],
            )?;
            if let Some(e) = Db::personal_event_in(&tx, &user, r.event)?
                && e.kind == kind::TASK_ENDED
            {
                last = Some(e);
            }
        }
        if let Some(e) = last {
            out.push((user, thread, e));
        }
    }
    tx.commit()?;
    Ok(out)
}

/// Start the Chat turns the ends of tasks are waiting for.
pub(crate) async fn drain(state: &AppState) -> anyhow::Result<()> {
    let epoch = state.decisions.epoch().to_owned();
    let due = state
        .db
        .call(move |db| take_in(&mut db.lock(), &epoch))
        .await?;
    for (user, thread, event) in due {
        if state.decisions.shutting_down() {
            break;
        }
        crate::api::wake_chat_turn(state, user, thread, event).await;
    }
    Ok(())
}

/// At startup: take every wake left behind. Those older than an hour are
/// dropped with a note in their conversation; the rest are drained.
pub(crate) fn recover_in(conn: &mut Connection, epoch: &str, now: i64) -> anyhow::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("UPDATE chat_wakes SET claimed_by = ?1", [epoch])?;
    let cutoff = now - crate::decisions::STALE_AFTER.as_millis() as i64;
    let stale: Vec<(String, String, Option<String>)> = {
        let mut stmt =
            tx.prepare("SELECT task_id, user_id, thread_id FROM chat_wakes WHERE created_at < ?1")?;
        stmt.query_map([cutoff], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?
    };
    for (task, user, thread) in stale {
        tx.execute("DELETE FROM chat_wakes WHERE task_id = ?1", [&task])?;
        let Some(row) = crate::tasks::get_in(&tx, &task)? else {
            continue;
        };
        let note = crate::tasks::refusal_note(&row.title(), None, &Refusal::Restarted);
        // A conversation deleted meanwhile has nowhere to say it.
        let _ = Db::append_personal_in(
            &tx,
            &user,
            thread.as_deref(),
            kind::ERROR,
            &Author::server(actor::SYSTEM),
            &note,
            &Addressed::room(),
            None,
        );
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests;
