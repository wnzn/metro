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
//! A wake row is removed only in the transaction that writes the `started`
//! marker of the turn it starts ([`Db::append_personal_for_message`]), so a
//! crash, a shutdown or a turn that fails before its marker leaves it for the
//! next start; a turn that cannot start and says why in the Chat drops it
//! after that note. `dispatched` only keeps one process from starting a
//! group twice; startup clears it.
//!
//! A wake whose conversation is deleted or cleared while it waits goes with
//! it (the task rows are deleted, and the rows here follow by foreign key),
//! and writes no event and starts no turn. After a restart, wakes older than
//! an hour are dropped with a visible note and never run
//! ([`crate::decisions::STALE_AFTER`]).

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
             dispatched    INTEGER NOT NULL DEFAULT 0,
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

/// One conversation's pending ends: the latest is the new turn's trigger,
/// the rest are in its history.
pub(crate) struct Group {
    pub user: String,
    pub thread: Option<String>,
    pub event: crate::db::Event,
}

/// Claim the next conversation whose ends no turn has been started for in
/// this process, marking its rows dispatched (nothing is deleted). A row
/// whose event is gone (cleared or deleted since) is dropped without a word.
pub(crate) fn claim_next_in(conn: &mut Connection, epoch: &str) -> anyhow::Result<Option<Group>> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    loop {
        let first: Option<(String, Option<String>)> = {
            let mut stmt = tx.prepare(
                "SELECT user_id, thread_id FROM chat_wakes
                 WHERE claimed_by = ?1 AND dispatched = 0 ORDER BY created_at, event_id LIMIT 1",
            )?;
            let mut rows = stmt.query([epoch])?;
            rows.next()?
                .map(|r| Ok::<_, rusqlite::Error>((r.get(0)?, r.get(1)?)))
                .transpose()?
        };
        let Some((user, thread)) = first else {
            tx.commit()?;
            return Ok(None);
        };
        let rows: Vec<(String, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT task_id, event_id FROM chat_wakes
                 WHERE claimed_by = ?1 AND dispatched = 0 AND user_id = ?2 AND thread_id IS ?3
                 ORDER BY created_at, event_id",
            )?;
            stmt.query_map(params![epoch, user, thread], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        let mut last = None;
        for (task, event) in rows {
            match Db::personal_event_in(&tx, &user, event)? {
                Some(e) if e.kind == kind::TASK_ENDED => {
                    tx.execute(
                        "UPDATE chat_wakes SET dispatched = 1 WHERE task_id = ?1",
                        [&task],
                    )?;
                    last = Some(e);
                }
                _ => {
                    tx.execute("DELETE FROM chat_wakes WHERE task_id = ?1", [&task])?;
                }
            }
        }
        if let Some(event) = last {
            tx.commit()?;
            return Ok(Some(Group {
                user,
                thread,
                event,
            }));
        }
    }
}

/// Give a claimed group back (its turn failed before it started, with
/// nothing said): the next drain, or the next start, takes it again.
pub(crate) fn release_in(
    conn: &Connection,
    epoch: &str,
    user: &str,
    thread: Option<&str>,
    upto: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE chat_wakes SET dispatched = 0
         WHERE claimed_by = ?1 AND user_id = ?2 AND thread_id IS ?3 AND event_id <= ?4",
        params![epoch, user, thread, upto],
    )?;
    Ok(())
}

/// Drop a group whose turn could not start and said why in the Chat.
pub(crate) fn drop_in(
    conn: &Connection,
    epoch: &str,
    user: &str,
    thread: Option<&str>,
    upto: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM chat_wakes
         WHERE claimed_by = ?1 AND user_id = ?2 AND thread_id IS ?3 AND event_id <= ?4",
        params![epoch, user, thread, upto],
    )?;
    Ok(())
}

/// Start the Chat turns the ends of tasks are waiting for, one conversation
/// at a time. After a shutdown begins nothing more is claimed: what's left
/// waits for the next start.
pub(crate) async fn drain(state: &AppState) -> anyhow::Result<()> {
    loop {
        if state.decisions.shutting_down() {
            return Ok(());
        }
        let epoch = state.decisions.epoch().to_owned();
        let group = state
            .db
            .call(move |db| claim_next_in(&mut db.lock(), &epoch))
            .await?;
        let Some(group) = group else {
            return Ok(());
        };
        crate::api::wake_chat_turn(state, group).await;
    }
}

/// At startup: take every wake left behind. Those older than an hour are
/// dropped with a note in their conversation; the rest are drained.
pub(crate) fn recover_in(conn: &mut Connection, epoch: &str, now: i64) -> anyhow::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE chat_wakes SET claimed_by = ?1, dispatched = 0",
        [epoch],
    )?;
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
