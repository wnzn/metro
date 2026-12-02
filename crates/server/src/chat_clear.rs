//! Clearing a personal Chat conversation.
//!
//! `POST /v1/chat/clear[?thread={tid}] {}`: the owner of a Chat permanently
//! deletes the whole history of the conversation it names: the main Chat
//! (no `thread`) or one of their Chat threads. Nothing else is touched: a
//! cleared main Chat leaves every Chat thread's own events alone, and a
//! cleared thread leaves the main Chat alone (a reply thread's anchor is
//! a main-Chat message and stays there).
//!
//! There is no admin bypass: an unknown thread, or someone else's, is 404;
//! a conversation with a turn running, queued or waiting for its decision
//! is 409 (`reply_running`), so nothing is cleared underneath a model.
//!
//! One transaction removes every event of the conversation (messages,
//! replies, tool and activity events, reactions and their events, summaries
//! and earlier clear markers), the reactions, the attachment links (library
//! files stay), everyone's search vectors, the usage rows and any pending
//! decisions, with the same statements as [`crate::deletion`] and
//! [`crate::chat_threads::delete`]. In the main Chat a message or reply that
//! anchors a Chat reply thread stays as a [`kind::DELETED`] tombstone while
//! the thread exists (as deleting that message does), and a summary in
//! that reply thread that covered the anchor goes with a `message_deleted`
//! event, so the thread's history never reaches a model through it.
//!
//! A [`kind::CHAT_CLEARED`] event written into the conversation tells open
//! readers: they drop every earlier event of it except the listed
//! `tombstones`, which become tombstones. It is not a message, is never
//! model history, is never indexed and is never unread. The next clear
//! replaces it. Read positions and mutes are kept; later events always have
//! higher ids.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, ChatQuery, db, empty_object};
use crate::auth::Human;
use crate::db::{Addressed, Author, Db, Event, kind, new_event, now_ms};

/// The JSON `text` of a [`kind::CHAT_CLEARED`] event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClearedPayload {
    /// Earlier events of the conversation that stay, as `deleted` rows,
    /// because each anchors a Chat reply thread.
    pub tombstones: Vec<i64>,
}

/// Why nothing was cleared.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// No such Chat thread of the caller's.
    NotFound,
    /// A turn is running, queued or waiting to start there.
    Busy,
}

impl From<Refused> for ApiError {
    fn from(r: Refused) -> Self {
        match r {
            Refused::NotFound => ApiError::not_found("no such Chat thread"),
            Refused::Busy => {
                ApiError::new(StatusCode::CONFLICT, "Wait for the current reply to finish")
                    .with_code("reply_running")
            }
        }
    }
}

/// Clear `who`'s main Chat (`thread` `None`) or Chat thread `thread`. The
/// events written: the `chat_cleared` marker first, then the
/// `message_deleted` events of reply-thread summaries that covered a
/// tombstoned anchor. `turn_live` is asked inside the transaction, after
/// the database lock is held, whether a turn of the conversation is
/// registered: a turn settles its pending decision under that same lock,
/// so one of the two checks always sees it.
pub fn clear(
    db: &Db,
    who: &Human,
    thread: Option<&str>,
    turn_live: impl FnOnce() -> bool,
) -> anyhow::Result<Result<Vec<Event>, Refused>> {
    let mut conn = db.lock();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(t) = thread
        && !crate::chat_threads::exists_in(&tx, &who.id, t)?
    {
        return Ok(Err(Refused::NotFound));
    }
    if turn_live() {
        return Ok(Err(Refused::Busy));
    }
    let waiting: bool = tx.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM pending_decisions p
             JOIN personal_events e ON e.id = p.event_id
             WHERE p.scope = 'personal' AND e.user_id = ?1 AND e.thread_id IS ?2)",
        params![who.id, thread],
        |r| r.get(0),
    )?;
    if waiting {
        return Ok(Err(Refused::Busy));
    }

    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare(
            "SELECT id, kind FROM personal_events WHERE user_id = ?1 AND thread_id IS ?2",
        )?;
        stmt.query_map(params![who.id, thread], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    // Main-Chat events that anchor a Chat reply thread: (event, thread).
    let anchors: Vec<(i64, String)> = if thread.is_none() {
        let mut stmt = tx.prepare(
            "SELECT t.anchor_event_id, t.id FROM chat_threads t
             JOIN personal_events e ON e.id = t.anchor_event_id AND e.user_id = t.user_id
             WHERE t.user_id = ?1 AND e.thread_id IS NULL",
        )?;
        stmt.query_map([&who.id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    } else {
        Vec::new()
    };
    let anchored = |id: i64| anchors.iter().any(|(a, _)| *a == id);
    // The anchors that still hold content become tombstones; one already
    // deleted stays as it is.
    let tombstones: Vec<i64> = rows
        .iter()
        .filter(|(id, k)| anchored(*id) && (k == kind::MESSAGE || k == kind::AGENT))
        .map(|(id, _)| *id)
        .collect();
    let removed: Vec<i64> = rows
        .iter()
        .filter(|(id, _)| !anchored(*id))
        .map(|(id, _)| *id)
        .collect();
    // Everything whose content goes: the events and the new tombstones.
    let content: Vec<i64> = removed.iter().chain(&tombstones).copied().collect();

    let content = serde_json::to_string(&content)?;
    tx.execute(
        "DELETE FROM personal_reactions
         WHERE user_id = ?1 AND target_event_id IN (SELECT value FROM json_each(?2))",
        params![who.id, content],
    )?;
    tx.execute(
        "DELETE FROM message_attachments
         WHERE scope = 'personal' AND event_id IN (SELECT value FROM json_each(?1))",
        [&content],
    )?;
    tx.execute(
        "DELETE FROM search_vectors WHERE user_id = ?1 AND source = 'chat'
           AND event_id IN (SELECT value FROM json_each(?2))",
        params![who.id, content],
    )?;
    tx.execute(
        "DELETE FROM pending_decisions WHERE scope = 'personal'
           AND event_id IN (SELECT value FROM json_each(?1))",
        [&content],
    )?;
    tx.execute(
        "UPDATE personal_events SET kind = ?3, text = '', mentions = '[]', audience = 'room',
             activity = NULL
         WHERE user_id = ?1 AND id IN (SELECT value FROM json_each(?2))",
        params![who.id, serde_json::to_string(&tombstones)?, kind::DELETED],
    )?;
    tx.execute(
        "DELETE FROM personal_events WHERE user_id = ?1 AND id IN (SELECT value FROM json_each(?2))",
        params![who.id, serde_json::to_string(&removed)?],
    )?;
    match thread {
        None => tx.execute(
            "DELETE FROM run_usage
             WHERE user_id = ?1 AND scope = 'chat' AND space_id IS NULL AND scope_id IS NULL",
            [&who.id],
        )?,
        Some(t) => tx.execute(
            "DELETE FROM run_usage
             WHERE user_id = ?1 AND scope = 'chat_thread' AND space_id IS NULL AND scope_id = ?2",
            params![who.id, t],
        )?,
    };

    // Background tasks started from this conversation go with it: no event,
    // no wake (what they would wake is gone).
    crate::tasks::chat_conversation_deleted(&tx, &who.id, thread)?;

    // A summary in a reply thread whose range includes its (now empty)
    // anchor: its history begins with that anchor.
    let mut summaries: Vec<(i64, String)> = Vec::new();
    for (anchor, tid) in anchors.iter().filter(|(a, _)| tombstones.contains(a)) {
        let mut stmt = tx.prepare(&format!(
            "SELECT id FROM personal_events
             WHERE user_id = ?1 AND thread_id = ?3 AND kind = 'compaction' AND {}",
            crate::deletion::covers(2)
        ))?;
        let ids: Vec<i64> = stmt
            .query_map(params![who.id, anchor, tid], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        summaries.extend(ids.into_iter().map(|id| (id, tid.clone())));
    }
    for (id, _) in &summaries {
        tx.execute(
            "DELETE FROM search_vectors WHERE user_id = ?1 AND source = 'chat' AND event_id = ?2",
            params![who.id, id],
        )?;
        tx.execute("DELETE FROM personal_events WHERE id = ?1", [id])?;
    }

    let payload = ClearedPayload { tombstones };
    let text = serde_json::to_string(&payload)?;
    let at = now_ms();
    tx.execute(
        "INSERT INTO personal_events
             (user_id, thread_id, kind, actor, actor_id, text, mentions, audience, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, '[]', 'room', ?7)",
        params![
            who.id,
            thread,
            kind::CHAT_CLEARED,
            who.name,
            who.id,
            text,
            at
        ],
    )?;
    let author = Author {
        id: Some(who.id.clone()),
        name: who.name.clone(),
    };
    let mut written = vec![new_event(
        tx.last_insert_rowid(),
        kind::CHAT_CLEARED,
        &author,
        &text,
        &Addressed::room(),
        None,
        at,
    )];
    for (id, tid) in summaries {
        written.push(crate::deletion::note_chat_in(
            &tx,
            who,
            Some(&tid),
            id,
            false,
        )?);
    }
    tx.commit()?;
    Ok(Ok(written))
}

async fn clear_chat(
    State(state): State<AppState>,
    who: Human,
    query: Result<Query<ChatQuery>, axum::extract::rejection::QueryRejection>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let Query(query) = query?;
    empty_object(&body)?;
    // 404 for a thread that isn't the caller's, before anything else.
    let thread = crate::chat_threads::checked(&state, &who, query.thread).await?;
    let turns = state.chat_runs.clone();
    let (user, home) = (who.id.clone(), thread.clone());
    let events = db(&state, move |db| {
        clear(db, &who, thread.as_deref(), || {
            turns.running_for(&user, home.as_deref())
        })
    })
    .await??;
    Ok(Json(json!({ "cleared": true, "events": events })))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/v1/chat/clear", post(clear_chat))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alice() -> Human {
        Human {
            id: "alice".into(),
            name: "alice".into(),
        }
    }

    fn note(db: &Db, thread: Option<&str>, text: &str) -> Event {
        db.append_personal_with(
            "alice",
            thread,
            kind::MESSAGE,
            &Author {
                id: Some("alice".into()),
                name: "alice".into(),
            },
            text,
            &Addressed::room(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_registered_turn_blocks_clearing_and_nothing_changes() {
        let db = Db::open_in_memory().unwrap();
        let e = note(&db, None, "hello");
        assert_eq!(
            clear(&db, &alice(), None, || true).unwrap(),
            Err(Refused::Busy)
        );
        assert_eq!(db.chat_after("alice", None, 0, 10).unwrap().len(), 1);
        let written = clear(&db, &alice(), None, || false).unwrap().unwrap();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].kind, kind::CHAT_CLEARED);
        assert!(written[0].id > e.id);
    }

    #[test]
    fn the_marker_is_never_unread() {
        let db = Db::open_in_memory().unwrap();
        db.append_personal_with(
            "alice",
            None,
            kind::AGENT,
            &Author::server("agent"),
            "a reply",
            &Addressed::room(),
            None,
        )
        .unwrap();
        let unread = |db: &Db| {
            crate::notifications::chat_counts(&db.lock(), "alice")
                .unwrap()
                .unread
        };
        assert_eq!(unread(&db), 1);
        clear(&db, &alice(), None, || false).unwrap().unwrap();
        assert_eq!(unread(&db), 0);
    }
}
