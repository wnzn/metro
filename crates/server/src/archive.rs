//! A person's own archive of Space rooms and threads, Chat threads, Spaces and Pages.
//!
//! Archiving only hides an item from the archiver's own lists; nothing
//! changes for anyone else, and access stays exactly what it was. Lists
//! (`GET /v1/spaces`, `GET /v1/spaces/{sid}/rooms`, `GET /v1/chat/threads`,
//! `GET /v1/pages`) say `archived` per item, for the caller only.
//!
//! - `GET /v1/archive`: the caller's archived items they can still read,
//!   newest first. Rows for something they can no longer read are left out
//!   (and are purged by the rules below).
//! - `PUT /v1/archive/{kind}/{id}`: archive (204). `kind` is `space`,
//!   `room`, `thread` (a Space thread, agent-made or reply), `chat_thread` or
//!   `page`. Access is checked now, as for reading the item: outsiders and
//!   unknown ids get 404. A `room` or `thread` id is looked up in the caller's
//!   Spaces; `?space_id=` names its Space (the desktop always sends it;
//!   without it an id found in more than one of them is 409).
//!   Archiving again keeps the first time.
//! - `DELETE /v1/archive/{kind}/{id}`: unarchive (204, also when it wasn't
//!   archived). Access is checked as for archiving (404 otherwise); it only
//!   ever removes the caller's own row.
//!
//! Triggers on the same tables keep the rows honest, in the transaction of
//! the change that causes them (so no write path can miss one):
//!
//! - A new `message` or `agent` event in a Space room or thread unarchives it
//!   for everyone who archived it; one in a Chat thread unarchives
//!   it for its owner.
//! - Leaving or being removed from a Space drops that person's rows for
//!   the Space, its rooms, threads and Pages. Deleting any archived item
//!   (including a soft-deleted Page) drops every
//!   row for it.

use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, db};
use crate::auth::Human;

/// Upgrade the 0.7.1 CHECK constraint and recreate its triggers atomically.
/// `space_id` is `''` for Chat threads and personal Pages.
pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let old: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table'
          AND name = 'archived_items' AND instr(sql, '''room''') = 0)",
        [],
        |r| r.get(0),
    )?;
    if old {
        tx.execute_batch(
            "DROP TRIGGER IF EXISTS archive_unarchive_space_thread;
             DROP TRIGGER IF EXISTS archive_thread_deleted;
             DROP TRIGGER IF EXISTS archive_unarchive_chat_thread;
             DROP TRIGGER IF EXISTS archive_member_removed;
             DROP TRIGGER IF EXISTS archive_space_deleted;
             DROP TRIGGER IF EXISTS archive_chat_thread_deleted;
             DROP TRIGGER IF EXISTS archive_page_deleted;
             DROP TRIGGER IF EXISTS archive_page_soft_deleted;
             ALTER TABLE archived_items RENAME TO archived_items_071;
             DROP INDEX IF EXISTS archived_items_item;
             DROP INDEX IF EXISTS archived_items_space;",
        )?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS archived_items (
             user_id     TEXT NOT NULL,
             kind        TEXT NOT NULL CHECK (kind IN ('space', 'room', 'thread', 'chat_thread', 'page')),
             space_id    TEXT NOT NULL DEFAULT '',
             item_id     TEXT NOT NULL,
             archived_at INTEGER NOT NULL,
             PRIMARY KEY (user_id, kind, space_id, item_id)
         );
         CREATE INDEX IF NOT EXISTS archived_items_item ON archived_items (kind, item_id);
         CREATE INDEX IF NOT EXISTS archived_items_space ON archived_items (space_id, user_id);
         CREATE TRIGGER IF NOT EXISTS archive_unarchive_space_room
         AFTER INSERT ON space_events WHEN NEW.kind IN ('message', 'agent')
         BEGIN
             DELETE FROM archived_items
               WHERE kind IN ('room', 'thread') AND space_id = NEW.space_id AND item_id = NEW.room_id;
         END;
         CREATE TRIGGER IF NOT EXISTS archive_unarchive_chat_thread
         AFTER INSERT ON personal_events
         WHEN NEW.thread_id IS NOT NULL AND NEW.kind IN ('message', 'agent')
         BEGIN
             DELETE FROM archived_items
              WHERE kind = 'chat_thread' AND user_id = NEW.user_id AND item_id = NEW.thread_id;
         END;
         CREATE TRIGGER IF NOT EXISTS archive_member_removed
         AFTER DELETE ON space_members
         BEGIN
             DELETE FROM archived_items WHERE space_id = OLD.space_id AND user_id = OLD.user_id;
         END;
         CREATE TRIGGER IF NOT EXISTS archive_space_deleted
         AFTER DELETE ON spaces
         BEGIN
             DELETE FROM archived_items WHERE space_id = OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS archive_room_deleted
         AFTER DELETE ON space_rooms
         BEGIN
             DELETE FROM archived_items
               WHERE kind IN ('room', 'thread') AND space_id = OLD.space_id AND item_id = OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS archive_chat_thread_deleted
         AFTER DELETE ON chat_threads
         BEGIN
             DELETE FROM archived_items
              WHERE kind = 'chat_thread' AND user_id = OLD.user_id AND item_id = OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS archive_page_deleted
         AFTER DELETE ON pages
         BEGIN
             DELETE FROM archived_items WHERE kind = 'page' AND item_id = OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS archive_page_soft_deleted
         AFTER UPDATE OF deleted_at ON pages WHEN NEW.deleted_at IS NOT NULL
         BEGIN
             DELETE FROM archived_items WHERE kind = 'page' AND item_id = NEW.id;
         END;",
    )?;
    if old {
        tx.execute_batch(
            "INSERT INTO archived_items SELECT * FROM archived_items_071;
             DROP TABLE archived_items_071;",
        )?;
    }
    tx.commit()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Space,
    Room,
    Thread,
    ChatThread,
    Page,
}

impl Kind {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "space" => Self::Space,
            "room" => Self::Room,
            "thread" => Self::Thread,
            "chat_thread" => Self::ChatThread,
            "page" => Self::Page,
            _ => return None,
        })
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Space => "space",
            Self::Room => "room",
            Self::Thread => "thread",
            Self::ChatThread => "chat_thread",
            Self::Page => "page",
        }
    }
}

/// The ids of `user`'s archived items of `kind` (Space rooms and threads: of
/// `space`; other kinds ignore it).
pub fn ids_in(
    conn: &Connection,
    user: &str,
    kind: Kind,
    space: Option<&str>,
) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT item_id FROM archived_items
         WHERE user_id = ?1 AND kind = ?2 AND (?3 IS NULL OR space_id = ?3)",
    )?;
    let rows = stmt.query_map(params![user, kind.as_str(), space], |r| r.get(0))?;
    rows.collect()
}

/// Add `"archived": bool` to each JSON object by its `"id"`.
pub fn mark(items: &mut [Value], archived: &HashSet<String>) {
    for item in items {
        let on = item["id"].as_str().is_some_and(|id| archived.contains(id));
        if let Some(o) = item.as_object_mut() {
            o.insert("archived".into(), Value::Bool(on));
        }
    }
}

/// Archive or unarchive outcome for a target the caller may not read.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NotFound,
    Ambiguous,
}

/// The Space of the item `user` may read now, or why not. `''` when none.
fn target_in(
    conn: &Connection,
    user: &str,
    kind: Kind,
    id: &str,
    space: Option<&str>,
) -> anyhow::Result<Result<String, Refused>> {
    let member = |sid: &str| -> rusqlite::Result<bool> {
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM space_members WHERE space_id = ?1 AND user_id = ?2)",
            params![sid, user],
            |r| r.get(0),
        )
    };
    Ok(match kind {
        Kind::Space => {
            if member(id)? {
                Ok(id.to_owned())
            } else {
                Err(Refused::NotFound)
            }
        }
        Kind::Room | Kind::Thread => {
            let mut stmt = conn.prepare_cached(
                "SELECT r.space_id FROM space_rooms r
                 JOIN space_members m ON m.space_id = r.space_id AND m.user_id = ?2
                 WHERE r.id = ?1 AND (?3 IS NULL OR r.space_id = ?3)
                   AND (r.parent_room_id IS NULL) = ?4",
            )?;
            let found: Vec<String> = stmt
                .query_map(params![id, user, space, kind == Kind::Room], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            match found.as_slice() {
                [] => Err(Refused::NotFound),
                [one] => Ok(one.clone()),
                _ => Err(Refused::Ambiguous),
            }
        }
        Kind::ChatThread => {
            if crate::chat_threads::exists_in(conn, user, id)? {
                Ok(String::new())
            } else {
                Err(Refused::NotFound)
            }
        }
        Kind::Page => {
            let page: Option<(Option<String>, Option<String>)> = conn
                .query_row(
                    "SELECT owner_id, space_id FROM pages WHERE id = ?1 AND deleted_at IS NULL",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match page {
                Some((Some(owner), None)) if owner == user => Ok(String::new()),
                Some((None, Some(sid))) if member(&sid)? => Ok(sid),
                _ => Err(Refused::NotFound),
            }
        }
    })
}

/// Archive an item for `user`, checking access in the same transaction.
pub fn archive(
    conn: &mut Connection,
    user: &str,
    kind: Kind,
    id: &str,
    space: Option<&str>,
) -> anyhow::Result<Result<(), Refused>> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let sid = match target_in(&tx, user, kind, id, space)? {
        Ok(sid) => sid,
        Err(r) => return Ok(Err(r)),
    };
    tx.execute(
        "INSERT OR IGNORE INTO archived_items (user_id, kind, space_id, item_id, archived_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![user, kind.as_str(), sid, id, crate::db::now_ms()],
    )?;
    tx.commit()?;
    Ok(Ok(()))
}

/// Unarchive for `user`, checking access in the same transaction as
/// [`archive`]; removes only their own row for the item.
pub fn unarchive(
    conn: &mut Connection,
    user: &str,
    kind: Kind,
    id: &str,
    space: Option<&str>,
) -> anyhow::Result<Result<(), Refused>> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let sid = match target_in(&tx, user, kind, id, space)? {
        Ok(sid) => sid,
        Err(r) => return Ok(Err(r)),
    };
    tx.execute(
        "DELETE FROM archived_items
         WHERE user_id = ?1 AND kind = ?2 AND space_id = ?3 AND item_id = ?4",
        params![user, kind.as_str(), sid, id],
    )?;
    tx.commit()?;
    Ok(Ok(()))
}

/// `user`'s archived items they can still read, newest first.
pub fn list_in(conn: &Connection, user: &str) -> rusqlite::Result<Vec<Value>> {
    // Every branch joins the caller's current access, as reading would.
    let mut stmt = conn.prepare_cached(
        "SELECT a.kind, a.item_id, s.name, a.archived_at, s.id, s.name, NULL, s.icon, NULL, NULL
           FROM archived_items a
           JOIN space_members m ON m.space_id = a.item_id AND m.user_id = a.user_id
           JOIN spaces s ON s.id = a.item_id
          WHERE a.user_id = ?1 AND a.kind = 'space'
         UNION ALL
         SELECT a.kind, a.item_id, r.name, a.archived_at, s.id, s.name, r.parent_room_id, r.icon,
                p.name, r.anchor_event_id
           FROM archived_items a
           JOIN space_members m ON m.space_id = a.space_id AND m.user_id = a.user_id
           JOIN spaces s ON s.id = a.space_id
           JOIN space_rooms r ON r.space_id = a.space_id AND r.id = a.item_id
                              AND (r.parent_room_id IS NULL) = (a.kind = 'room')
           LEFT JOIN space_rooms p ON p.space_id = r.space_id AND p.id = r.parent_room_id
          WHERE a.user_id = ?1 AND a.kind IN ('room', 'thread')
         UNION ALL
         SELECT a.kind, a.item_id, t.title, a.archived_at, NULL, NULL, NULL, NULL, NULL,
                t.anchor_event_id
           FROM archived_items a
           JOIN chat_threads t ON t.id = a.item_id AND t.user_id = a.user_id
          WHERE a.user_id = ?1 AND a.kind = 'chat_thread'
         UNION ALL
         SELECT a.kind, a.item_id, pg.title, a.archived_at, s.id, s.name, NULL, pg.icon, NULL, NULL
           FROM archived_items a
           JOIN pages pg ON pg.id = a.item_id AND pg.deleted_at IS NULL
           LEFT JOIN spaces s ON s.id = pg.space_id
          WHERE a.user_id = ?1 AND a.kind = 'page'
            AND (pg.owner_id = a.user_id
                 OR (pg.space_id IS NOT NULL AND EXISTS (SELECT 1 FROM space_members m
                     WHERE m.space_id = pg.space_id AND m.user_id = a.user_id)))
         ORDER BY 4 DESC, 2",
    )?;
    let rows = stmt.query_map([user], |r| {
        let at: i64 = r.get(3)?;
        Ok(json!({
            "kind": r.get::<_, String>(0)?,
            "id": r.get::<_, String>(1)?,
            "name": r.get::<_, String>(2)?,
            "archived_at": crate::db::rfc3339_utc(at),
            "space_id": r.get::<_, Option<String>>(4)?,
            "space_name": r.get::<_, Option<String>>(5)?,
            "parent_room_id": r.get::<_, Option<String>>(6)?,
            "icon": r.get::<_, Option<String>>(7)?,
            "parent_room_name": r.get::<_, Option<String>>(8)?,
            "anchor_event_id": r.get::<_, Option<i64>>(9)?,
        }))
    })?;
    rows.collect()
}

fn parse(kind: &str, id: &str) -> ApiResult<Kind> {
    let kind = Kind::parse(kind).ok_or_else(|| {
        ApiError::bad_request("kind must be space, room, thread, chat_thread or page")
    })?;
    if crate::config::validate_id(id).is_err() {
        return Err(not_found());
    }
    Ok(kind)
}

fn not_found() -> ApiError {
    ApiError::not_found("nothing to archive with that id")
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Target {
    #[serde(default)]
    space_id: Option<String>,
}

async fn list(State(state): State<AppState>, who: Human) -> ApiResult<Json<Value>> {
    let items = db(&state, move |db| Ok(list_in(&db.lock(), &who.id)?)).await?;
    Ok(Json(json!({ "items": items })))
}

async fn put_item(
    State(state): State<AppState>,
    who: Human,
    Path((kind, id)): Path<(String, String)>,
    query: Result<Query<Target>, axum::extract::rejection::QueryRejection>,
) -> ApiResult<StatusCode> {
    let Query(q) = query?;
    let kind = parse(&kind, &id)?;
    refused(
        db(&state, move |db| {
            archive(&mut db.lock(), &who.id, kind, &id, q.space_id.as_deref())
        })
        .await?,
    )
}

async fn delete_item(
    State(state): State<AppState>,
    who: Human,
    Path((kind, id)): Path<(String, String)>,
    query: Result<Query<Target>, axum::extract::rejection::QueryRejection>,
) -> ApiResult<StatusCode> {
    let Query(q) = query?;
    let kind = parse(&kind, &id)?;
    refused(
        db(&state, move |db| {
            unarchive(&mut db.lock(), &who.id, kind, &id, q.space_id.as_deref())
        })
        .await?,
    )
}

fn refused(r: Result<(), Refused>) -> ApiResult<StatusCode> {
    match r {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(Refused::NotFound) => Err(not_found()),
        Err(Refused::Ambiguous) => Err(ApiError::conflict(
            "more than one of your Spaces has a room or thread with this id; add ?space_id=",
        )),
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/archive", get(list))
        .route("/v1/archive/{kind}/{id}", put(put_item).delete(delete_item))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Addressed, Author, Db, kind as ev};

    fn alice() -> Author {
        crate::auth::Human {
            id: "alice".into(),
            name: "alice".into(),
        }
        .author()
    }

    fn has(db: &Db, user: &str, kind: Kind, id: &str) -> bool {
        ids_in(&db.lock(), user, kind, None).unwrap().contains(id)
    }

    fn thread(db: &Db, sid: &str) -> String {
        db.create_room(sid, "t", Some(crate::db::LOBBY_ID), 10, 10)
            .unwrap()
            .id
    }

    #[test]
    fn archive_is_personal_and_access_checked() {
        let db = Db::open_in_memory().unwrap();
        let s = db.create_space("alice", "a", 10).unwrap();
        db.add_member(&s.id, "bob", 10).unwrap();
        let t = thread(&db, &s.id);
        let mut conn = db.lock();
        assert_eq!(
            archive(&mut conn, "alice", Kind::Thread, &t, None).unwrap(),
            Ok(())
        );
        assert_eq!(
            archive(&mut conn, "alice", Kind::Space, &s.id, None).unwrap(),
            Ok(())
        );
        // Outsiders and unknown ids alike.
        for (k, id) in [
            (Kind::Thread, t.as_str()),
            (Kind::Space, s.id.as_str()),
            (Kind::Thread, "lobby"),
            (Kind::ChatThread, "ct-x"),
            (Kind::Page, "pg-x"),
        ] {
            assert_eq!(
                archive(&mut conn, "eve", k, id, None).unwrap(),
                Err(Refused::NotFound)
            );
        }
        drop(conn);
        assert!(has(&db, "alice", Kind::Thread, &t));
        assert!(!has(&db, "bob", Kind::Thread, &t));
        let items = list_in(&db.lock(), "alice").unwrap();
        assert_eq!(items.len(), 2);
        let th = items.iter().find(|i| i["kind"] == "thread").unwrap();
        assert_eq!(th["space_id"], s.id.as_str());
        assert_eq!(th["space_name"], "a");
        assert_eq!(th["parent_room_id"], "lobby");
        assert!(list_in(&db.lock(), "bob").unwrap().is_empty());
        assert_eq!(
            unarchive(&mut db.lock(), "eve", Kind::Thread, &t, None).unwrap(),
            Err(Refused::NotFound)
        );
        unarchive(&mut db.lock(), "bob", Kind::Thread, &t, None)
            .unwrap()
            .unwrap();
        assert!(has(&db, "alice", Kind::Thread, &t));
        unarchive(&mut db.lock(), "alice", Kind::Thread, &t, Some(&s.id))
            .unwrap()
            .unwrap();
        assert!(!has(&db, "alice", Kind::Thread, &t));
    }

    #[test]
    fn a_new_message_or_reply_unarchives_a_thread_in_the_same_write() {
        let db = Db::open_in_memory().unwrap();
        let s = db.create_space("alice", "a", 10).unwrap();
        db.add_member(&s.id, "bob", 10).unwrap();
        let t = thread(&db, &s.id);
        for who in ["alice", "bob"] {
            archive(&mut db.lock(), who, Kind::Thread, &t, None)
                .unwrap()
                .unwrap();
        }
        archive(&mut db.lock(), "alice", Kind::Space, &s.id, None)
            .unwrap()
            .unwrap();
        let author = Author::server("carol");
        // Not messages: no change. A message in the parent room: no change.
        db.append_event(&s.id, &t, ev::STATUS, &author, "x", &Addressed::room())
            .unwrap();
        db.append_event(
            &s.id,
            "lobby",
            ev::MESSAGE,
            &author,
            "x",
            &Addressed::room(),
        )
        .unwrap();
        assert!(has(&db, "alice", Kind::Thread, &t) && has(&db, "bob", Kind::Thread, &t));
        db.append_event(&s.id, &t, ev::AGENT, &author, "x", &Addressed::room())
            .unwrap();
        assert!(!has(&db, "alice", Kind::Thread, &t) && !has(&db, "bob", Kind::Thread, &t));
        // A Space stays archived.
        assert!(has(&db, "alice", Kind::Space, &s.id));

        let ct = crate::chat_threads::create(&db, "alice", "c")
            .unwrap()
            .unwrap();
        archive(&mut db.lock(), "alice", Kind::ChatThread, &ct.id, None)
            .unwrap()
            .unwrap();
        crate::db::insert_personal_in(
            &db.lock(),
            "alice",
            Some(&ct.id),
            ev::MESSAGE,
            &alice(),
            "hi",
            &Addressed::room(),
            1,
            None,
        )
        .unwrap();
        assert!(!has(&db, "alice", Kind::ChatThread, &ct.id));
    }

    #[test]
    fn leaving_and_deleting_drop_the_rows() {
        let db = Db::open_in_memory().unwrap();
        let s = db.create_space("alice", "a", 10).unwrap();
        db.add_member(&s.id, "bob", 10).unwrap();
        let t = thread(&db, &s.id);
        for who in ["alice", "bob"] {
            let mut c = db.lock();
            archive(&mut c, who, Kind::Thread, &t, None)
                .unwrap()
                .unwrap();
            archive(&mut c, who, Kind::Space, &s.id, None)
                .unwrap()
                .unwrap();
        }
        db.remove_member(&s.id, "bob").unwrap();
        assert!(
            ids_in(&db.lock(), "bob", Kind::Thread, None)
                .unwrap()
                .is_empty()
        );
        assert!(
            ids_in(&db.lock(), "bob", Kind::Space, None)
                .unwrap()
                .is_empty()
        );
        assert!(has(&db, "alice", Kind::Thread, &t));
        let ct = crate::chat_threads::create(&db, "alice", "c")
            .unwrap()
            .unwrap();
        archive(&mut db.lock(), "alice", Kind::ChatThread, &ct.id, None)
            .unwrap()
            .unwrap();
        crate::chat_threads::delete(
            &db,
            &crate::auth::Human {
                id: "alice".into(),
                name: "alice".into(),
            },
            &ct.id,
        )
        .unwrap()
        .unwrap();
        assert!(!has(&db, "alice", Kind::ChatThread, &ct.id));
        assert!(matches!(
            db.delete_space(&s.id, "alice", "a").unwrap(),
            crate::spaces::Deleted::Done { .. }
        ));
        let n: i64 = db
            .lock()
            .query_row("SELECT COUNT(*) FROM archived_items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn a_070_database_gains_the_archive_and_keeps_its_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v070.sqlite3");
        let (sid, t) = {
            let db = Db::open(&path).unwrap();
            let s = db.create_space("alice", "a", 10).unwrap();
            let t = thread(&db, &s.id);
            // As 0.7.0 left it: no archive table or triggers.
            db.lock()
                .execute_batch(
                    "DROP TABLE archived_items;
                     DROP TRIGGER IF EXISTS archive_unarchive_space_room;
                     DROP TRIGGER IF EXISTS archive_unarchive_chat_thread;
                     DROP TRIGGER IF EXISTS archive_member_removed;
                     DROP TRIGGER IF EXISTS archive_space_deleted;
                     DROP TRIGGER IF EXISTS archive_room_deleted;
                     DROP TRIGGER IF EXISTS archive_chat_thread_deleted;
                     DROP TRIGGER IF EXISTS archive_page_deleted;
                     DROP TRIGGER IF EXISTS archive_page_soft_deleted;",
                )
                .unwrap();
            (s.id, t)
        };
        let db = Db::open(&path).unwrap();
        assert_eq!(db.list_spaces("alice").unwrap().len(), 1);
        assert!(db.get_room(&sid, &t).unwrap().is_some());
        assert!(list_in(&db.lock(), "alice").unwrap().is_empty());
        archive(&mut db.lock(), "alice", Kind::Thread, &t, None)
            .unwrap()
            .unwrap();
        db.append_event(&sid, &t, ev::MESSAGE, &alice(), "x", &Addressed::room())
            .unwrap();
        assert!(!has(&db, "alice", Kind::Thread, &t));
        // Reopening again changes nothing.
        drop(db);
        Db::open(&path).unwrap();
    }

    #[test]
    fn upgrade_from_071_keeps_archive_rows_and_makes_room_archive_personal_and_live() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v071.sqlite3");
        let (sid, tid) = {
            let db = Db::open(&path).unwrap();
            let s = db.create_space("alice", "a", 10).unwrap();
            db.add_member(&s.id, "bob", 10).unwrap();
            let tid = thread(&db, &s.id);
            let conn = db.lock();
            conn.execute_batch(
                "DROP TRIGGER archive_unarchive_space_room;
                 DROP TRIGGER archive_room_deleted;
                 DROP TABLE archived_items;
                 CREATE TABLE archived_items (
                      user_id TEXT NOT NULL,
                      kind TEXT NOT NULL CHECK (kind IN ('space', 'thread', 'chat_thread', 'page')),
                      space_id TEXT NOT NULL DEFAULT '',
                      item_id TEXT NOT NULL,
                      archived_at INTEGER NOT NULL,
                      PRIMARY KEY (user_id, kind, space_id, item_id)
                 );
                 CREATE INDEX archived_items_item ON archived_items(kind, item_id);
                 CREATE INDEX archived_items_space ON archived_items(space_id, user_id);
                 CREATE TRIGGER archive_unarchive_space_thread
                 AFTER INSERT ON space_events WHEN NEW.kind IN ('message', 'agent')
                 BEGIN
                     DELETE FROM archived_items
                      WHERE kind = 'thread' AND space_id = NEW.space_id AND item_id = NEW.room_id;
                 END;",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO archived_items VALUES ('alice', 'thread', ?1, ?2, 1234)",
                params![s.id, tid],
            )
            .unwrap();
            (s.id, tid)
        };
        let db = Db::open(&path).unwrap();
        assert_eq!(
            list_in(&db.lock(), "alice").unwrap()[0]["archived_at"],
            json!(crate::db::rfc3339_utc(1234))
        );
        assert!(has(&db, "alice", Kind::Thread, &tid));
        let archive_room =
            |who| archive(&mut db.lock(), who, Kind::Room, "lobby", Some(&sid)).unwrap();
        assert_eq!(archive_room("eve"), Err(Refused::NotFound));
        assert_eq!(archive_room("alice"), Ok(()));
        assert!(has(&db, "alice", Kind::Room, "lobby"));
        assert!(!has(&db, "bob", Kind::Room, "lobby"));
        assert_eq!(archive_room("bob"), Ok(()));
        db.append_event(
            &sid,
            "lobby",
            ev::STATUS,
            &alice(),
            "status",
            &Addressed::room(),
        )
        .unwrap();
        assert!(has(&db, "alice", Kind::Room, "lobby"));
        db.append_event(
            &sid,
            "lobby",
            ev::MESSAGE,
            &alice(),
            "hi",
            &Addressed::room(),
        )
        .unwrap();
        assert!(!has(&db, "alice", Kind::Room, "lobby"));
        assert!(!has(&db, "bob", Kind::Room, "lobby"));
        assert!(has(&db, "alice", Kind::Thread, &tid));
        for who in ["alice", "bob"] {
            assert_eq!(archive_room(who), Ok(()));
        }
        db.remove_member(&sid, "bob").unwrap();
        assert!(!has(&db, "bob", Kind::Room, "lobby"));
        assert!(has(&db, "alice", Kind::Room, "lobby"));
        drop(db);
        let db = Db::open(&path).unwrap();
        assert!(has(&db, "alice", Kind::Room, "lobby"));
    }
}
