//! Deleting a Space room or thread.
//!
//! `DELETE /v1/spaces/{sid}/rooms/{rid}`: the Space owner permanently
//! deletes a room and its threads, or just one thread. The last top-level
//! room cannot be deleted (409). No admin bypass: outsiders and unknown ids get 404, members who
//! don't own the Space 403.
//!
//! One transaction removes the room or thread's own data (and the same
//! data for each child of a top-level room): events,
//! reactions, attachment links (the library files stay), everyone's search
//! vectors, its summaries, usage, pending decisions and planned runs,
//! everyone's read positions and mutes, archive rows (by trigger) and the
//! `#` tags of it: in people's messages' metadata (their text stays as
//! written) and agents' links to it in stored replies and thread results,
//! which become plain labels; other links stay. Agent replies and thread
//! results written later keep a room link only while the room exists,
//! checked in their write ([`crate::refs::live_room_links_in`]).
//!
//! The parent room's events stay: the anchor (one already deleted and kept
//! only as this thread's tombstone goes with it, and a `message_deleted`
//! event says so) and `thread` results an agent-made thread already
//! mirrored there, which stay parent history (minus links to the thread).
//! A [`kind::ROOM_DELETED`] event in the parent room (when deleting a
//! thread) or the surviving top-level rooms tells readers.
//!
//! Right after the commit, under the same database lock, its runs are
//! stopped and its waiting shell approvals cancelled. What the runs write
//! later has nowhere to go and is dropped quietly
//! ([`crate::db::ThreadGone`]): no late result is mirrored into the parent
//! and no usage is recorded. A run about to start finds the thread gone in
//! its acceptance transaction.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, db};
use crate::auth::Human;
use crate::db::{Addressed, Author, Db, Event, kind, new_event, now_ms};
use crate::deletion::DeletionPayload;
use crate::orchestration::{RunRegistry, RunStatus};

/// The JSON `text` of a [`kind::ROOM_DELETED`] event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomDeletedPayload {
    /// The deleted room or thread.
    pub room_id: String,
}

/// Why nothing was deleted.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not a member, or no such room.
    NotFound,
    /// A member, but not the Space's owner.
    Forbidden,
    /// The last top-level room in this Space.
    LastRoom,
}

impl From<Refused> for ApiError {
    fn from(r: Refused) -> Self {
        match r {
            Refused::NotFound => ApiError::not_found("no such room"),
            Refused::Forbidden => {
                ApiError::forbidden("only the Space owner can delete rooms and threads")
            }
            Refused::LastRoom => ApiError::new(
                StatusCode::CONFLICT,
                "the Space must keep at least one room",
            ),
        }
    }
}

/// What deleting a room or thread wrote and left.
#[derive(Debug)]
pub struct Deleted {
    pub parent_room_id: Option<String>,
    /// In the parent room, in order: the `message_deleted` event of a
    /// tombstoned anchor (if any), then the `room_deleted` event.
    pub events: Vec<Event>,
    /// Its runs that were running.
    pub stopped_runs: usize,
    /// Shell approvals that were waiting in the thread.
    pub cancelled_approvals: usize,
}

/// What runs in memory when a thread goes: its runs and shell approvals.
pub struct Live<'a> {
    pub runs: &'a RunRegistry,
    pub approvals: &'a crate::shell::Approvals,
}

/// Delete room or thread `rid` of Space `sid` as `who`, in one transaction. Once it
/// is committed, still under the database lock (and in the same blocking
/// call, so a dropped request can't skip it), `live` runs are stopped and
/// approvals cancelled: a run registers and an approval is decided under
/// that lock too, so none can start or win after the thread is gone.
pub fn delete_in(
    db: &Db,
    sid: &str,
    rid: &str,
    who: &Human,
    live: Option<Live<'_>>,
) -> anyhow::Result<Result<Deleted, Refused>> {
    let mut conn = db.lock();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let role: Option<String> = tx
        .query_row(
            "SELECT role FROM space_members WHERE space_id = ?1 AND user_id = ?2",
            params![sid, who.id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(role) = role else {
        return Ok(Err(Refused::NotFound));
    };
    let Some(room) = Db::room_in(&tx, sid, rid)? else {
        return Ok(Err(Refused::NotFound));
    };
    if role != "owner" {
        return Ok(Err(Refused::Forbidden));
    }
    let parent = room.parent_room_id;
    let mut targets = Vec::new();
    let mut recipients = Vec::new();
    if parent.is_none() {
        let mut query = tx.prepare(
            "SELECT id FROM space_rooms WHERE space_id = ?1 AND parent_room_id IS NULL AND id != ?2",
        )?;
        recipients = query
            .query_map(params![sid, rid], |r| r.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        if recipients.is_empty() {
            return Ok(Err(Refused::LastRoom));
        }
        let mut query =
            tx.prepare("SELECT id FROM space_rooms WHERE space_id = ?1 AND parent_room_id = ?2")?;
        targets = query
            .query_map(params![sid, rid], |r| r.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
    }
    targets.push(rid.to_owned());
    for id in &targets {
        purge_in(&tx, sid, id)?;
    }
    let at = now_ms();
    let mut events = Vec::new();
    if let Some(ref parent) = parent {
        // A deleted anchor stayed only for its thread: it goes with it.
        if let Some(anchor) = room.anchor_event_id {
            let gone = tx.execute(
                "DELETE FROM space_events
                 WHERE id = ?1 AND space_id = ?2 AND room_id = ?3 AND kind = ?4",
                params![anchor, sid, parent, kind::DELETED],
            )?;
            if gone == 1 {
                let payload = DeletionPayload {
                    target_event_id: anchor,
                    tombstone: false,
                };
                events.push(note_in(
                    &tx,
                    sid,
                    parent,
                    who,
                    kind::MESSAGE_DELETED,
                    &serde_json::to_string(&payload)?,
                    at,
                )?);
            }
        }
        recipients.push(parent.clone());
    }
    let text = serde_json::to_string(&RoomDeletedPayload {
        room_id: rid.to_owned(),
    })?;
    for recipient in recipients {
        events.push(note_in(
            &tx,
            sid,
            &recipient,
            who,
            kind::ROOM_DELETED,
            &text,
            at,
        )?);
    }
    tx.commit()?;
    // Committed; `conn` is still held.
    let (stopped_runs, cancelled_approvals) = match live {
        Some(live) => (
            live.runs
                .list()
                .iter()
                .filter(|run| run.space_id == sid && targets.contains(&run.room_id))
                .filter(|run| run.status == RunStatus::Running)
                .filter(|run| live.runs.stop(&run.id).is_some())
                .count(),
            targets
                .iter()
                .map(|id| live.approvals.room_deleted(sid, id))
                .sum(),
        ),
        None => (0, 0),
    };
    drop(conn);
    Ok(Ok(Deleted {
        parent_room_id: parent,
        events,
        stopped_runs,
        cancelled_approvals,
    }))
}

fn purge_in(tx: &Connection, sid: &str, rid: &str) -> anyhow::Result<()> {
    let ids: Vec<i64> = {
        let mut stmt =
            tx.prepare("SELECT id FROM space_events WHERE space_id = ?1 AND room_id = ?2")?;
        stmt.query_map(params![sid, rid], |r| r.get(0))?
            .collect::<Result<_, _>>()?
    };
    let json_ids = serde_json::to_string(&ids)?;
    tx.execute(
        "DELETE FROM space_reactions WHERE space_id = ?1 AND room_id = ?2",
        params![sid, rid],
    )?;
    tx.execute(
        "DELETE FROM message_attachments
         WHERE scope = 'space' AND event_id IN (SELECT value FROM json_each(?1))",
        [&json_ids],
    )?;
    tx.execute(
        "DELETE FROM search_vectors WHERE source = ?1
           AND (room_id = ?2 OR event_id IN (SELECT value FROM json_each(?3)))",
        params![format!("space:{sid}"), rid, json_ids],
    )?;
    tx.execute(
        "DELETE FROM pending_decisions WHERE scope = 'space' AND space_id = ?1
           AND (room_id = ?2 OR event_id IN (SELECT value FROM json_each(?3)))",
        params![sid, rid, json_ids],
    )?;
    tx.execute(
        "DELETE FROM pending_targets WHERE space_id = ?1
           AND (room_id = ?2 OR event_id IN (SELECT value FROM json_each(?3)))",
        params![sid, rid, json_ids],
    )?;
    tx.execute(
        "DELETE FROM run_usage WHERE space_id = ?1 AND scope IN ('room', 'thread') AND scope_id = ?2",
        params![sid, rid],
    )?;
    crate::notifications::space_room_deleted(tx, sid, rid)?;
    // Its background tasks go: no event, no wake; the runner stops them at
    // its next report.
    crate::tasks::room_deleted(tx, sid, rid)?;
    untag_in(tx, sid, rid)?;
    tx.execute(
        "DELETE FROM space_events WHERE space_id = ?1 AND room_id = ?2",
        params![sid, rid],
    )?;
    // Its archive rows go by trigger ([`crate::archive`]).
    tx.execute(
        "DELETE FROM space_rooms WHERE space_id = ?1 AND id = ?2",
        params![sid, rid],
    )?;
    Ok(())
}

/// Write a deletion marker by `who` into `room`.
fn note_in(
    tx: &Connection,
    sid: &str,
    room: &str,
    who: &Human,
    event_kind: &str,
    text: &str,
    at: i64,
) -> anyhow::Result<Event> {
    tx.execute(
        "INSERT INTO space_events
             (space_id, room_id, kind, actor, actor_id, text, mentions, audience, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, '[]', 'room', ?7)",
        params![sid, room, event_kind, who.name, who.id, text, at],
    )?;
    let author = Author {
        id: Some(who.id.clone()),
        name: who.name.clone(),
    };
    Ok(new_event(
        tx.last_insert_rowid(),
        event_kind,
        &author,
        text,
        &Addressed::room(),
        None,
        at,
    ))
}

/// Remove the `#` tags of thread `rid` of `sid`: from people's messages'
/// metadata (this Space's messages and anyone's Chat messages, since Metro
/// in Chat tags Space items; their text stays exactly as written), and
/// agents' `[label](metro:room/<sid>/<rid>)` links in this Space's agent
/// replies and thread results and anyone's Chat and Page agent replies,
/// which become their label.
fn untag_in(tx: &Connection, sid: &str, rid: &str) -> anyhow::Result<()> {
    let target = format!("{sid}/{rid}");
    for (select, update) in [
        (
            "SELECT id, activity FROM space_events
             WHERE space_id = ?1 AND kind = 'message' AND instr(activity, ?2) > 0",
            "UPDATE space_events SET activity = ?2 WHERE id = ?1",
        ),
        (
            "SELECT id, activity FROM personal_events
             WHERE ?1 IS NOT NULL AND kind = 'message' AND instr(activity, ?2) > 0",
            "UPDATE personal_events SET activity = ?2 WHERE id = ?1",
        ),
    ] {
        let rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(select)?;
            stmt.query_map(params![sid, target], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        for (id, raw) in rows {
            if let Some(changed) = untag(&raw, &target) {
                tx.execute(update, params![id, changed])?;
            }
        }
    }
    // Agents' links to it (replies, and thread results mirrored with them)
    // become their plain label; other links and text stay.
    let link = format!("](metro:room/{target})");
    for (select, update) in [
        (
            "SELECT id, text FROM space_events
             WHERE space_id = ?1 AND kind IN ('agent', 'thread') AND instr(text, ?2) > 0",
            "UPDATE space_events SET text = ?2 WHERE id = ?1",
        ),
        (
            "SELECT id, text FROM personal_events
             WHERE ?1 IS NOT NULL AND kind = 'agent' AND instr(text, ?2) > 0",
            "UPDATE personal_events SET text = ?2 WHERE id = ?1",
        ),
        (
            "SELECT id, text FROM page_events
             WHERE ?1 IS NOT NULL AND kind = 'agent' AND instr(text, ?2) > 0",
            "UPDATE page_events SET text = ?2 WHERE id = ?1",
        ),
    ] {
        let rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(select)?;
            stmt.query_map(params![sid, link], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        for (id, text) in rows {
            if let Some(changed) = crate::refs::unlink_room(&text, sid, rid) {
                tx.execute(update, params![id, changed])?;
            }
        }
    }
    Ok(())
}

/// `raw` metadata without refs to room `target`; `None` when it has none.
fn untag(raw: &str, target: &str) -> Option<String> {
    let mut meta: Value = serde_json::from_str(raw).ok()?;
    let obj = meta.as_object_mut()?;
    let refs = obj.get_mut("refs")?.as_array_mut()?;
    let before = refs.len();
    refs.retain(|r| !(r["kind"] == "room" && r["id"] == target));
    if refs.len() == before {
        return None;
    }
    if refs.is_empty() {
        obj.remove("refs");
    }
    serde_json::to_string(&meta).ok()
}

pub(crate) async fn delete_room(
    State(state): State<AppState>,
    who: Human,
    Path((sid, rid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    if crate::config::validate_id(&sid).is_err() || crate::config::validate_id(&rid).is_err() {
        return Err(Refused::NotFound.into());
    }
    let (s, r, h) = (sid.clone(), rid.clone(), who.clone());
    let (runs, approvals) = (state.runs.clone(), state.shell.clone());
    let deleted = db(&state, move |db| {
        let live = Live {
            runs: &runs,
            approvals: &approvals,
        };
        delete_in(db, &s, &r, &h, Some(live))
    })
    .await??;
    tracing::info!(
        space = %sid,
        room = %rid,
        stopped = deleted.stopped_runs,
        approvals = deleted.cancelled_approvals,
        "Space room or thread deleted"
    );
    Ok(Json(json!({
        "deleted": true,
        "room_id": rid,
        "parent_room_id": deleted.parent_room_id,
        "events": deleted.events,
        "stopped_runs": deleted.stopped_runs,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::{Append, Place, append_message};
    use crate::db::MessageMeta;
    use crate::refs::{Kind, Ref};

    fn human(id: &str) -> Human {
        Human {
            id: id.into(),
            name: id.into(),
        }
    }

    #[test]
    fn nothing_reaches_a_deleted_thread_and_its_tags_are_refused() {
        let db = Db::open_in_memory().unwrap();
        let space = db.create_space("alice", "S", 10).unwrap();
        let t = db
            .create_room(&space.id, "Plans", Some("lobby"), 10, 10)
            .unwrap();
        let alice = Author {
            id: Some("alice".into()),
            name: "alice".into(),
        };
        let lobby = Place::Space {
            space_id: space.id.clone(),
            room_id: "lobby".into(),
        };
        let tagged = MessageMeta {
            refs: Some(vec![Ref {
                kind: Kind::Room,
                id: format!("{}/{}", space.id, t.id),
                start: 4,
                end: 10,
            }]),
            ..MessageMeta::default()
        };
        let post = |db: &Db| {
            append_message(
                db,
                &lobby,
                &alice,
                "see #Plans",
                &Addressed::room(),
                &[],
                &[],
                &tagged,
                None,
                None,
            )
            .unwrap()
        };
        assert!(matches!(post(&db), Append::Posted(_)));
        // The last top-level room isn't deleted; a stranger learns nothing.
        assert_eq!(
            delete_in(&db, &space.id, "lobby", &human("alice"), None)
                .unwrap()
                .unwrap_err(),
            Refused::LastRoom
        );
        assert_eq!(
            delete_in(&db, &space.id, &t.id, &human("bob"), None)
                .unwrap()
                .unwrap_err(),
            Refused::NotFound
        );
        delete_in(&db, &space.id, &t.id, &human("alice"), None)
            .unwrap()
            .unwrap();
        // A tag checked before the deletion is refused when it's stored.
        assert!(matches!(post(&db), Append::StaleRef));
        // A late write into it is dropped, as a thread gone.
        let e = db
            .append_event(
                &space.id,
                &t.id,
                kind::STATUS,
                &Author::server("agent"),
                "late",
                &Addressed::room(),
            )
            .unwrap_err();
        assert!(e.is::<crate::db::ThreadGone>());
        let left: i64 = db
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM space_events WHERE room_id = ?1",
                [&t.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn only_exact_links_to_the_thread_outside_code_are_unlinked() {
        let text = "See [Plans](metro:room/s-1/r-2), [Other](metro:room/s-1/r-23), \
                    [Lobby](metro:room/s-1/lobby), [f](metro:file/as-1), \
                    `[Plans](metro:room/s-1/r-2)` and [web](https://x.test/r-2).\n\
                    ```\n[Plans](metro:room/s-1/r-2)\n```\nThen [again](metro:room/s-1/r-2)!";
        let out = crate::refs::unlink_room(text, "s-1", "r-2").unwrap();
        assert_eq!(
            out,
            "See Plans, [Other](metro:room/s-1/r-23), \
             [Lobby](metro:room/s-1/lobby), [f](metro:file/as-1), \
             `[Plans](metro:room/s-1/r-2)` and [web](https://x.test/r-2).\n\
             ```\n[Plans](metro:room/s-1/r-2)\n```\nThen again!"
        );
        assert!(crate::refs::unlink_room(text, "s-1", "r-9").is_none());
        assert!(crate::refs::unlink_room("no links", "s-1", "r-2").is_none());
    }

    #[test]
    fn agents_links_to_a_deleted_thread_become_labels_stored_or_late() {
        let db = Db::open_in_memory().unwrap();
        let space = db.create_space("alice", "S", 10).unwrap();
        let sid = space.id.clone();
        let t = db
            .create_room(&sid, "Plans", Some("lobby"), 10, 10)
            .unwrap();
        let link = format!("[Plans](metro:room/{sid}/{})", t.id);
        let lobby = format!("[lobby](metro:room/{sid}/lobby)");
        let text = format!("See {link} and {lobby}; `{link}` stays.");
        let unlinked = format!("See Plans and {lobby}; `{link}` stays.");
        let agent = Author::server("agent");
        // Checked while the thread exists: the links stay.
        let checked = crate::refs::sanitize_reply_in(
            &db.lock(),
            Some("alice"),
            &crate::refs::Scope::Space(sid.clone()),
            &text,
        )
        .unwrap();
        assert_eq!(checked, text);
        // Stored before the deletion: a Space reply, a thread result, a
        // Chat reply, and a person's message (plain text, never rewritten).
        let reply = db
            .append_event(
                &sid,
                "lobby",
                kind::AGENT,
                &agent,
                &checked,
                &Addressed::room(),
            )
            .unwrap();
        let mirror = db
            .append_event(
                &sid,
                "lobby",
                kind::THREAD,
                &agent,
                &checked,
                &Addressed::room(),
            )
            .unwrap();
        let said = db
            .append_event(
                &sid,
                "lobby",
                kind::MESSAGE,
                &Author {
                    id: Some("alice".into()),
                    name: "alice".into(),
                },
                &checked,
                &Addressed::room(),
            )
            .unwrap();
        let chat = db
            .append_personal_with(
                "alice",
                None,
                kind::AGENT,
                &agent,
                &checked,
                &Addressed::room(),
                None,
            )
            .unwrap();
        // And a reply in alice's conversation about one of her Pages.
        db.lock()
            .execute(
                "INSERT INTO pages (id, scope, owner_id, creator_id, title, head_version,
                     created_at, updated_at)
                 VALUES ('pg-1', 'personal', 'alice', 'alice', 'P', 1, 1, 1)",
                [],
            )
            .unwrap();
        let page = crate::pages::store::append_page_event(
            &db,
            "pg-1",
            "alice",
            kind::AGENT,
            &agent,
            &checked,
            None,
        )
        .unwrap();
        delete_in(&db, &sid, &t.id, &human("alice"), None)
            .unwrap()
            .unwrap();
        let stored = |table: &str, id: i64| -> String {
            db.lock()
                .query_row(
                    &format!("SELECT text FROM {table} WHERE id = ?1"),
                    [id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(stored("space_events", reply.id), unlinked);
        assert_eq!(stored("space_events", mirror.id), unlinked);
        assert_eq!(stored("space_events", said.id), text);
        assert_eq!(stored("personal_events", chat.id), unlinked);
        // Checked before the deletion, written after: unlinked in the write.
        let late = db
            .append_event(
                &sid,
                "lobby",
                kind::AGENT,
                &agent,
                &checked,
                &Addressed::room(),
            )
            .unwrap();
        assert_eq!(late.text, unlinked);
        assert_eq!(stored("space_events", late.id), unlinked);
        let late_chat = db
            .append_personal_with(
                "alice",
                None,
                kind::AGENT,
                &agent,
                &checked,
                &Addressed::room(),
                None,
            )
            .unwrap();
        assert_eq!(late_chat.text, unlinked);
        assert_eq!(stored("personal_events", late_chat.id), unlinked);
        assert_eq!(stored("page_events", page.id), unlinked);
        let late_page = crate::pages::store::append_page_event(
            &db,
            "pg-1",
            "alice",
            kind::AGENT,
            &agent,
            &checked,
            None,
        )
        .unwrap();
        assert_eq!(late_page.text, unlinked);
        assert_eq!(stored("page_events", late_page.id), unlinked);
        // Other kinds are written as given.
        let status = db
            .append_event(
                &sid,
                "lobby",
                kind::STATUS,
                &agent,
                &checked,
                &Addressed::room(),
            )
            .unwrap();
        assert_eq!(stored("space_events", status.id), text);
    }

    #[test]
    fn untag_keeps_other_refs_and_drops_an_empty_list() {
        let raw = json!({
            "spans": [],
            "refs": [
                {"kind": "room", "id": "s-1/r-2", "start": 0, "end": 3},
                {"kind": "page", "id": "s-1/r-2", "start": 4, "end": 6},
                {"kind": "room", "id": "s-1/r-3", "start": 7, "end": 9},
            ],
        })
        .to_string();
        let out: Value = serde_json::from_str(&untag(&raw, "s-1/r-2").unwrap()).unwrap();
        assert_eq!(out["refs"].as_array().unwrap().len(), 2);
        assert_eq!(out["spans"], json!([]));
        let only = json!({"refs": [{"kind": "room", "id": "s-1/r-2", "start": 0, "end": 3}]});
        let out: Value =
            serde_json::from_str(&untag(&only.to_string(), "s-1/r-2").unwrap()).unwrap();
        assert!(out.get("refs").is_none());
        assert!(untag(&raw, "s-1/r-9").is_none());
        assert!(untag("not json", "s-1/r-2").is_none());
    }
}
