//! Unread counts, read positions, mutes and notification preferences, per
//! person.
//!
//! - **Read position**: per person and conversation, the highest event id
//!   they have seen (`PUT .../read`). It only moves forward and must name an
//!   event of that conversation. Space rooms and threads, the main Chat and
//!   each Chat thread keep theirs here; DMs keep theirs in `dm_state`.
//! - **Unread**: `message` and `agent` events after the read position that
//!   the person didn't write, at most 99 per conversation. In a Space, only
//!   events from after the person joined count; on a database from before
//!   0.7.1 only events written after the upgrade count (`BASELINE_KEY`).
//! - **Mentions** (Spaces): messages naming the person, replies to their
//!   messages and agent replies in runs they started. DMs and Chat are
//!   direct, so all of their unread count.
//! - **Mute**: a Space, one room or thread, a DM, the main Chat or a Chat
//!   thread. Muted conversations show no badge, play no sound and show no
//!   notification. A muted Space mutes all its rooms.
//! - **Preferences**: sound, system notifications, all messages or only
//!   mentions and replies, and three kinds (Spaces, direct messages, Chat).
//!
//! `GET /v1/notifications` returns everything the sidebar needs in one read
//! (no request per conversation) and, after a cursor, the new events worth
//! a notification. Every read rechecks access: only Spaces the person is a
//! member of now, their own DMs and their own Chat. Previews are bounded.
//! Leaving or removal from a Space, deleting it, deleting a Space thread or
//! a Chat thread and purging a DM remove the matching rows.

use std::{collections::HashMap, sync::Arc};

use axum::extract::{Path, Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::api::{self, ApiError, ApiResult, JsonBody};
use crate::auth::Human;

const BASELINE_KEY: &str = "notify_baseline";
/// Unread and mention counts stop here.
pub const MAX_COUNT: i64 = 99;
/// New events returned per read, newest kept.
pub const MAX_ITEMS: usize = 20;
/// Longest preview, in characters.
pub const MAX_PREVIEW: usize = 140;
/// The `scope` of personal Chat rows and of DM mutes in `notify_state`.
const CHAT: &str = "";
const DM: &str = "dm";
const MAX_CACHED_ACCOUNTS: usize = 256;

pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS notify_state (
             user_id   TEXT NOT NULL,
             -- A Space id; '' for personal Chat; 'dm' for DMs.
             scope     TEXT NOT NULL,
             -- A room or thread id, or '' for the whole Space; a Chat
             -- thread id, or '' for the main Chat; a DM id.
             conv      TEXT NOT NULL,
             last_read INTEGER NOT NULL DEFAULT 0,
             muted     INTEGER NOT NULL DEFAULT 0 CHECK (muted IN (0, 1)),
             PRIMARY KEY (user_id, scope, conv)
         );
         CREATE INDEX IF NOT EXISTS notify_state_scope ON notify_state (scope, conv);
         CREATE TABLE IF NOT EXISTS notify_prefs (
             user_id    TEXT PRIMARY KEY NOT NULL,
             prefs      TEXT NOT NULL,
             updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS notify_space_events ON space_events (space_id, id);
         CREATE TABLE IF NOT EXISTS notify_revision (
             scope TEXT NOT NULL,
             id TEXT NOT NULL,
             revision INTEGER NOT NULL,
             PRIMARY KEY (scope, id)
         ) WITHOUT ROWID;
         CREATE TRIGGER IF NOT EXISTS notify_revision_space_purge AFTER DELETE ON spaces
         BEGIN DELETE FROM notify_revision WHERE scope = 'space' AND id = OLD.id; END;
         CREATE TRIGGER IF NOT EXISTS notify_revision_dm_purge AFTER DELETE ON dms
         BEGIN DELETE FROM notify_revision WHERE scope = 'dm' AND id = OLD.id; END;",
    )?;
    // Keep revisions transactional, including deletes, tombstones and the
    // usage rows that determine whether an agent reply counts as a mention.
    // Grants are read live, not inferred from these revisions.
    for (table, scope, id) in [
        ("space_events", "space", "space_id"),
        ("space_rooms", "space", "space_id"),
        ("personal_events", "user", "user_id"),
        ("chat_threads", "user", "user_id"),
        ("notify_state", "user", "user_id"),
        ("run_usage", "user", "user_id"),
        ("dm_state", "user", "user_id"),
        ("dm_events", "dm", "dm_id"),
    ] {
        let bump = |row| {
            format!(
                "INSERT INTO notify_revision VALUES ('{scope}', {row}.{id}, 1)
             ON CONFLICT (scope, id) DO UPDATE SET revision = revision + 1;"
            )
        };
        let new = bump("NEW");
        let old = bump("OLD");
        conn.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS notify_revision_{table}_insert AFTER INSERT ON {table}
             BEGIN {new} END;
             CREATE TRIGGER IF NOT EXISTS notify_revision_{table}_delete AFTER DELETE ON {table}
             BEGIN {old} END;
             CREATE TRIGGER IF NOT EXISTS notify_revision_{table}_update AFTER UPDATE ON {table}
             BEGIN
                 {new}
                 INSERT INTO notify_revision SELECT '{scope}', OLD.{id}, 1 WHERE OLD.{id} <> NEW.{id}
                 ON CONFLICT (scope, id) DO UPDATE SET revision = revision + 1;
             END;"
        ))?;
    }
    // Once: on an existing database, what was there before counts as read.
    conn.execute(
        "INSERT OR IGNORE INTO metro_meta (key, value) VALUES (?1, json_object(
             'space', coalesce((SELECT max(id) FROM space_events), 0),
             'chat', coalesce((SELECT max(id) FROM personal_events), 0)))",
        [BASELINE_KEY],
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Baseline {
    space: i64,
    chat: i64,
}

fn baseline(conn: &Connection) -> rusqlite::Result<Baseline> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM metro_meta WHERE key = ?1",
            [BASELINE_KEY],
            |r| r.get(0),
        )
        .optional()?;
    let v: serde_json::Value = raw
        .and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default();
    Ok(Baseline {
        space: v["space"].as_i64().unwrap_or(0).max(0),
        chat: v["chat"].as_i64().unwrap_or(0).max(0),
    })
}

// ---- Purges ----

pub fn member_removed(conn: &Connection, space_id: &str, user_id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM notify_state WHERE scope = ?1 AND user_id = ?2",
        params![space_id, user_id],
    )?;
    Ok(())
}

pub fn space_deleted(conn: &Connection, space_id: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM notify_state WHERE scope = ?1", [space_id])?;
    Ok(())
}

/// Everyone's read position and mute of thread `thread` of `space_id`.
pub fn space_thread_deleted(
    conn: &Connection,
    space_id: &str,
    thread: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM notify_state WHERE scope = ?1 AND conv = ?2",
        params![space_id, thread],
    )?;
    Ok(())
}

pub fn chat_thread_deleted(conn: &Connection, user_id: &str, thread: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM notify_state WHERE user_id = ?1 AND scope = ?2 AND conv = ?3",
        params![user_id, CHAT, thread],
    )?;
    Ok(())
}

pub fn dm_deleted(conn: &Connection, dm_id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM notify_state WHERE scope = ?1 AND conv = ?2",
        params![DM, dm_id],
    )?;
    Ok(())
}

// ---- Preferences ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Every message in a Space.
    All,
    /// In Spaces, only mentions and replies. DMs and Chat are always direct.
    Mentions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prefs {
    /// Play Metro's sound.
    #[serde(default = "yes")]
    pub sound: bool,
    /// Show system (or browser) notifications.
    #[serde(default = "yes")]
    pub system: bool,
    #[serde(default = "all")]
    pub mode: Mode,
    /// Notify for Space rooms and threads.
    #[serde(default = "yes")]
    pub spaces: bool,
    /// Notify for direct messages.
    #[serde(default = "yes")]
    pub dms: bool,
    /// Notify for replies in personal Chat.
    #[serde(default = "yes")]
    pub chat: bool,
}

fn yes() -> bool {
    true
}

fn all() -> Mode {
    Mode::All
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            sound: true,
            system: true,
            mode: Mode::All,
            spaces: true,
            dms: true,
            chat: true,
        }
    }
}

pub(crate) fn load_prefs(conn: &Connection, user: &str) -> rusqlite::Result<Prefs> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT prefs FROM notify_prefs WHERE user_id = ?1",
            [user],
            |r| r.get(0),
        )
        .optional()?;
    // Unreadable preferences read as the defaults, never guessed.
    Ok(raw
        .and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default())
}

async fn get_prefs(State(state): State<AppState>, who: Human) -> ApiResult<Json<Prefs>> {
    let prefs = api::db(&state, move |db| Ok(load_prefs(&db.lock(), &who.id)?)).await?;
    Ok(Json(prefs))
}

async fn put_prefs(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<Prefs>,
) -> ApiResult<Json<Prefs>> {
    let Json(prefs) = body?;
    let saved = prefs.clone();
    api::db(&state, move |db| {
        db.lock().execute(
            "INSERT INTO notify_prefs (user_id, prefs, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (user_id) DO UPDATE SET prefs = excluded.prefs, updated_at = excluded.updated_at",
            params![who.id, serde_json::to_string(&saved)?, crate::db::now_ms()],
        )?;
        Ok(())
    })
    .await?;
    Ok(Json(prefs))
}

// ---- Counts ----

/// Notifiable events of others in a Space room `e`, for person `?1`.
const SPACE_UNREAD: &str =
    "e.kind IN ('message', 'agent') AND (e.actor_id IS NULL OR e.actor_id <> ?1)";

/// `e` names person `?1`, replies to their message, or is an agent reply in
/// a run they started.
const SPACE_MENTION: &str = "(CASE WHEN json_valid(e.mentions) THEN EXISTS (
         SELECT 1 FROM json_each(e.mentions) j
         WHERE json_type(j.value) = 'object'
           AND json_extract(j.value, '$.kind') = 'user' AND json_extract(j.value, '$.id') = ?1)
     ELSE 0 END
     OR CASE WHEN e.activity IS NOT NULL AND json_valid(e.activity) THEN
         (e.kind = 'message' AND EXISTS (
             SELECT 1 FROM space_events t
             WHERE t.id = json_extract(e.activity, '$.reply_to') AND t.space_id = e.space_id
               AND t.actor_id = ?1))
         OR (e.kind = 'agent' AND EXISTS (
             SELECT 1 FROM run_usage u
             WHERE u.run_id = json_extract(e.activity, '$.id') AND u.user_id = ?1))
     ELSE 0 END)";

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct RoomCount {
    pub id: String,
    pub unread: i64,
    pub mentions: i64,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct SpaceCount {
    pub id: String,
    /// Unread of its rooms and threads that aren't muted (at most 99); 0
    /// while the Space is muted.
    pub unread: i64,
    pub mentions: i64,
    pub muted: bool,
    /// Only rooms and threads with something unread or muted.
    pub rooms: Vec<RoomCount>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct ThreadCount {
    pub id: String,
    pub unread: i64,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct ChatCount {
    /// The main Chat's unread.
    pub unread: i64,
    pub muted: bool,
    /// The main Chat and its threads that aren't muted (at most 99).
    pub total: i64,
    /// Only threads with something unread or muted.
    pub threads: Vec<ThreadCount>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct DmCount {
    pub id: String,
    pub unread: i64,
    pub muted: bool,
}

pub(crate) fn space_counts(conn: &Connection, user: &str) -> rusqlite::Result<Vec<SpaceCount>> {
    let base = baseline(conn)?.space;
    let filter = |extra: &str| {
        format!(
            "(SELECT count(*) FROM (SELECT 1 FROM space_events e
                 WHERE e.space_id = r.space_id AND e.room_id = r.id
                   AND e.id > max(coalesce(st.last_read, 0), ?2) AND e.created_at >= m.added_at
                   AND {SPACE_UNREAD} {extra} LIMIT {MAX_COUNT}))"
        )
    };
    let sql = format!(
        "SELECT m.space_id, coalesce(sp.muted, 0), r.id, coalesce(st.muted, 0), {}, {}
         FROM space_members m
         JOIN spaces s ON s.id = m.space_id
         LEFT JOIN notify_state sp ON sp.user_id = ?1 AND sp.scope = m.space_id AND sp.conv = ''
         LEFT JOIN space_rooms r ON r.space_id = m.space_id
         LEFT JOIN notify_state st ON st.user_id = ?1 AND st.scope = r.space_id AND st.conv = r.id
         WHERE m.user_id = ?1
         ORDER BY s.created_at, s.rowid, r.created_at, r.id",
        filter(""),
        filter(&format!("AND {SPACE_MENTION}")),
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(params![user, base], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, bool>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, bool>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
        ))
    })?;
    let mut out: Vec<SpaceCount> = Vec::new();
    for row in rows {
        let (sid, space_muted, rid, muted, unread, mentions) = row?;
        if out.last().is_none_or(|s| s.id != sid) {
            out.push(SpaceCount {
                id: sid,
                muted: space_muted,
                ..SpaceCount::default()
            });
        }
        let space = out.last_mut().expect("pushed above");
        let Some(rid) = rid else { continue };
        if !muted && !space_muted {
            space.unread = (space.unread + unread).min(MAX_COUNT);
            space.mentions = (space.mentions + mentions).min(MAX_COUNT);
        }
        if unread > 0 || muted {
            space.rooms.push(RoomCount {
                id: rid,
                unread,
                mentions,
                muted,
            });
        }
    }
    Ok(out)
}

pub(crate) fn chat_counts(conn: &Connection, user: &str) -> rusqlite::Result<ChatCount> {
    let base = baseline(conn)?.chat;
    let unread = format!(
        "(SELECT count(*) FROM (SELECT 1 FROM personal_events e
             WHERE e.user_id = ?1 AND e.thread_id IS c.thread
               AND e.id > max(coalesce(st.last_read, 0), ?2)
               AND e.kind IN ('message', 'agent') AND (e.actor_id IS NULL OR e.actor_id <> ?1)
             LIMIT {MAX_COUNT}))"
    );
    let sql = format!(
        "WITH c (thread, created) AS (
             SELECT NULL, 0 UNION ALL
             SELECT id, created_at FROM chat_threads WHERE user_id = ?1
         )
         SELECT c.thread, coalesce(st.muted, 0), {unread}
         FROM c LEFT JOIN notify_state st
             ON st.user_id = ?1 AND st.scope = '' AND st.conv = coalesce(c.thread, '')
         ORDER BY c.created, c.thread"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(params![user, base], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, bool>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    let mut out = ChatCount::default();
    for row in rows {
        let (thread, muted, unread) = row?;
        if !muted {
            out.total = (out.total + unread).min(MAX_COUNT);
        }
        match thread {
            None => {
                out.unread = unread;
                out.muted = muted;
            }
            Some(id) if unread > 0 || muted => out.threads.push(ThreadCount { id, unread, muted }),
            Some(_) => {}
        }
    }
    Ok(out)
}

pub(crate) fn dm_counts(conn: &Connection, user: &str) -> rusqlite::Result<Vec<DmCount>> {
    let mut stmt = conn.prepare_cached(&format!(
        "WITH mine AS (
             SELECT id, user_hi AS peer_id FROM dms WHERE user_lo = ?1
             UNION ALL
             SELECT id, user_lo AS peer_id FROM dms WHERE user_hi = ?1
         )
         SELECT d.id, coalesce(n.muted, 0),
                (SELECT count(*) FROM (
                    SELECT 1 FROM dm_events u WHERE u.dm_id = d.id
                        AND u.id > max(coalesce(s.last_read, 0), coalesce(s.hidden_before, 0))
                        AND u.actor_id = d.peer_id LIMIT {MAX_COUNT}))
         FROM mine d
         LEFT JOIN dm_state s ON s.dm_id = d.id AND s.user_id = ?1
         LEFT JOIN notify_state n ON n.user_id = ?1 AND n.scope = 'dm' AND n.conv = d.id
         ORDER BY d.id"
    ))?;
    let mut out = stmt
        .query_map([user], |r| {
            Ok(DmCount {
                id: r.get(0)?,
                muted: r.get(1)?,
                unread: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    out.retain(|dm| dm.unread > 0 || dm.muted);
    Ok(out)
}

/// The live grants and the versions of everything that affects their counts.
/// Used only inside one read snapshot. No event history is read on a hit.
#[derive(Debug, PartialEq, Eq)]
struct CountVersion {
    user: i64,
    spaces: Vec<(String, i64, i64)>,
    dms: Vec<(String, i64)>,
}

impl CountVersion {
    fn read(conn: &Connection, user: &str) -> rusqlite::Result<Self> {
        let rev = conn.query_row(
            "SELECT coalesce((SELECT revision FROM notify_revision WHERE scope = 'user' AND id = ?1), 0)",
            [user],
            |r| r.get(0),
        )?;
        let spaces = conn
            .prepare_cached(
                "SELECT s.id, m.added_at, coalesce(n.revision, 0)
                 FROM space_members m JOIN spaces s ON s.id = m.space_id
                 LEFT JOIN notify_revision n ON n.scope = 'space' AND n.id = s.id
                 WHERE m.user_id = ?1 ORDER BY s.created_at, s.rowid",
            )?
            .query_map([user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let dms = conn
            .prepare_cached(&format!(
                "{MY_DMS}
                 SELECT d.id, coalesce(n.revision, 0) FROM mine d
                 LEFT JOIN notify_revision n ON n.scope = 'dm' AND n.id = d.id ORDER BY d.id",
            ))?
            .query_map([user], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            user: rev,
            spaces,
            dms,
        })
    }
}

const MY_DMS: &str = "WITH mine AS (
    SELECT id FROM dms WHERE user_lo = ?1 UNION ALL SELECT id FROM dms WHERE user_hi = ?1
)";

#[derive(Clone)]
struct Counts {
    spaces: Vec<SpaceCount>,
    chat: ChatCount,
    dms: Vec<DmCount>,
}

#[derive(Default)]
pub(crate) struct CountCache(HashMap<String, (CountVersion, Arc<Counts>)>);

impl CountCache {
    fn read(&mut self, conn: &Connection, user: &str) -> rusqlite::Result<Arc<Counts>> {
        let version = CountVersion::read(conn, user)?;
        if let Some((cached, counts)) = self.0.get(user)
            && *cached == version
        {
            return Ok(counts.clone());
        }
        let counts = Arc::new(Counts {
            spaces: space_counts(conn, user)?,
            chat: chat_counts(conn, user)?,
            dms: dm_counts(conn, user)?,
        });
        if self.0.len() >= MAX_CACHED_ACCOUNTS
            && !self.0.contains_key(user)
            && let Some(id) = self.0.keys().next().cloned()
        {
            // Bounded even if accounts keep coming and going.
            self.0.remove(&id);
        }
        self.0.insert(user.to_owned(), (version, counts.clone()));
        Ok(counts)
    }
}

// ---- New events worth a notification ----

/// Where an item is, as the desktop opens it.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Place {
    Room { space_id: String, room_id: String },
    Chat { thread_id: Option<String> },
    Dm { dm_id: String },
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Item {
    pub event_id: i64,
    pub place: Place,
    /// Who wrote it: a person's or agent's display name.
    pub author: String,
    /// Where: `Space › room`, a Chat thread's title, `Chat` or empty for a DM.
    pub context: String,
    /// The start of its text, at most [`MAX_PREVIEW`] characters on one line.
    pub preview: String,
    /// It names the person, replies to them, or is direct (DMs and Chat).
    pub mention: bool,
    /// When it was stored, to order items of different sources.
    #[serde(skip)]
    at: i64,
}

/// One cursor per event sequence: Space events, Chat events, DM events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub space: i64,
    pub chat: i64,
    pub dm: i64,
}

impl Cursor {
    fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw
            .split('.')
            .map(|p| p.parse::<i64>().ok().filter(|n| *n >= 0));
        let cursor = Self {
            space: parts.next()??,
            chat: parts.next()??,
            dm: parts.next()??,
        };
        parts.next().is_none().then_some(cursor)
    }

    fn render(self) -> String {
        format!("{}.{}.{}", self.space, self.chat, self.dm)
    }

    fn now(conn: &Connection, user: &str) -> rusqlite::Result<Self> {
        // Seek to each readable stream's indexed tail. Never return the
        // global sequences: those advance for other people's private work.
        conn.prepare_cached(&format!(
            "{MY_DMS}
             SELECT
                 coalesce((SELECT max((SELECT max(id) FROM space_events WHERE space_id = m.space_id))
                           FROM space_members m WHERE m.user_id = ?1), 0),
                 coalesce((SELECT max(id) FROM personal_events WHERE user_id = ?1), 0),
                 coalesce((SELECT max((SELECT max(id) FROM dm_events
                                       WHERE dm_id = d.id AND id > coalesce(s.hidden_before, 0)))
                           FROM mine d LEFT JOIN dm_state s ON s.dm_id = d.id AND s.user_id = ?1), 0)"
        ))?
        .query_row(
            [user],
            |r| {
                Ok(Self {
                    space: r.get(0)?,
                    chat: r.get(1)?,
                    dm: r.get(2)?,
                })
            },
        )
    }
}

/// The first line-ish of `text`, whitespace collapsed, at most
/// [`MAX_PREVIEW`] characters.
pub fn preview(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= MAX_PREVIEW {
        return flat;
    }
    let mut cut: String = flat.chars().take(MAX_PREVIEW - 1).collect();
    cut.push('…');
    cut
}

pub(crate) fn items(
    conn: &Connection,
    user: &str,
    after: Cursor,
    prefs: &Prefs,
) -> rusqlite::Result<Vec<Item>> {
    let mut out = Vec::new();
    let limit = MAX_ITEMS as i64;
    if prefs.spaces {
        let base = baseline(conn)?.space;
        let mentions_only = prefs.mode == Mode::Mentions;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT e.id, e.space_id, e.room_id,
                    coalesce(CASE WHEN e.kind = 'agent' AND json_valid(e.activity)
                             THEN json_extract(e.activity, '$.agent.name') END, e.actor),
                    s.name, r.name, substr(e.text, 1, 600), {SPACE_MENTION} AS mention, e.created_at
             FROM space_events e
             JOIN space_members m ON m.space_id = e.space_id AND m.user_id = ?1
             JOIN spaces s ON s.id = e.space_id
             JOIN space_rooms r ON r.space_id = e.space_id AND r.id = e.room_id
             LEFT JOIN notify_state st ON st.user_id = ?1 AND st.scope = e.space_id AND st.conv = e.room_id
             LEFT JOIN notify_state sp ON sp.user_id = ?1 AND sp.scope = e.space_id AND sp.conv = ''
              WHERE e.id > ?2 AND e.id > max(?3, coalesce(st.last_read, 0)) AND e.created_at >= m.added_at
               AND {SPACE_UNREAD}
               AND coalesce(st.muted, 0) = 0 AND coalesce(sp.muted, 0) = 0
               AND (?4 = 0 OR mention)
             ORDER BY e.id DESC LIMIT ?5"
        ))?;
        let rows = stmt.query_map(
            params![user, after.space, base, mentions_only, limit],
            |r| {
                Ok(Item {
                    event_id: r.get(0)?,
                    place: Place::Room {
                        space_id: r.get(1)?,
                        room_id: r.get(2)?,
                    },
                    author: r.get(3)?,
                    context: format!("{} › {}", r.get::<_, String>(4)?, r.get::<_, String>(5)?),
                    preview: preview(&r.get::<_, String>(6)?),
                    mention: r.get(7)?,
                    at: r.get(8)?,
                })
            },
        )?;
        for row in rows {
            out.push(row?);
        }
    }
    if prefs.chat {
        let base = baseline(conn)?.chat;
        let mut stmt = conn.prepare_cached(
            "SELECT e.id, e.thread_id, e.actor, t.title, substr(e.text, 1, 600), e.created_at
             FROM personal_events e
             LEFT JOIN chat_threads t ON t.id = e.thread_id AND t.user_id = ?1
             LEFT JOIN notify_state st
                 ON st.user_id = ?1 AND st.scope = '' AND st.conv = coalesce(e.thread_id, '')
              WHERE e.user_id = ?1 AND e.id > ?2 AND e.id > max(?3, coalesce(st.last_read, 0))
               AND e.kind IN ('message', 'agent') AND (e.actor_id IS NULL OR e.actor_id <> ?1)
               AND (e.thread_id IS NULL OR t.id IS NOT NULL)
               AND coalesce(st.muted, 0) = 0
             ORDER BY e.id DESC LIMIT ?4",
        )?;
        let rows = stmt.query_map(params![user, after.chat, base, limit], |r| {
            let thread: Option<String> = r.get(1)?;
            let title: Option<String> = r.get(3)?;
            Ok(Item {
                event_id: r.get(0)?,
                place: Place::Chat { thread_id: thread },
                author: r.get(2)?,
                context: title.map_or_else(|| "Chat".to_owned(), |t| format!("Chat › {t}")),
                preview: preview(&r.get::<_, String>(4)?),
                mention: true,
                at: r.get(5)?,
            })
        })?;
        for row in rows {
            out.push(row?);
        }
    }
    if prefs.dms {
        let mut stmt = conn.prepare_cached(
            "SELECT e.id, d.id, coalesce(p.display_name, e.actor), substr(e.text, 1, 600), e.created_at
             FROM dm_events e
             JOIN dms d ON d.id = e.dm_id AND ?1 IN (d.user_lo, d.user_hi)
             LEFT JOIN directory_cards p ON p.id = e.actor_id
             LEFT JOIN dm_state s ON s.dm_id = d.id AND s.user_id = ?1
             LEFT JOIN notify_state n ON n.user_id = ?1 AND n.scope = 'dm' AND n.conv = d.id
              WHERE e.id > ?2 AND e.id > max(coalesce(s.last_read, 0), coalesce(s.hidden_before, 0))
               AND e.actor_id IS NOT NULL AND e.actor_id <> ?1
               AND coalesce(n.muted, 0) = 0
             ORDER BY e.id DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![user, after.dm, limit], |r| {
            Ok(Item {
                event_id: r.get(0)?,
                place: Place::Dm { dm_id: r.get(1)? },
                author: r.get(2)?,
                context: String::new(),
                preview: preview(&r.get::<_, String>(3)?),
                mention: true,
                at: r.get(4)?,
            })
        })?;
        for row in rows {
            out.push(row?);
        }
    }
    // The newest of all sources, oldest first.
    out.sort_by_key(|i| std::cmp::Reverse(i.at));
    out.truncate(MAX_ITEMS);
    out.reverse();
    Ok(out)
}

#[derive(Serialize)]
struct Summary {
    cursor: String,
    spaces: Vec<SpaceCount>,
    chat: ChatCount,
    dms: Vec<DmCount>,
    /// Only after a cursor: new events worth a notification, oldest first.
    items: Vec<Item>,
    prefs: Prefs,
}

#[derive(Deserialize)]
struct SummaryQuery {
    /// `space.chat.dm` from an earlier read's `cursor`.
    after: Option<String>,
}

/// `GET /v1/notifications[?after=cursor]`.
async fn summary(
    State(state): State<AppState>,
    who: Human,
    query: Result<Query<SummaryQuery>, QueryRejection>,
) -> ApiResult<Json<Summary>> {
    let Query(query) = query?;
    let after =
        match query.after.as_deref() {
            None => None,
            Some(raw) => Some(Cursor::parse(raw).ok_or_else(|| {
                ApiError::bad_request("after must be a cursor from an earlier read")
            })?),
        };
    api::db(&state, move |db| {
        let mut conn = db.lock();
        // One snapshot: counts, items and the cursor agree.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let cursor = Cursor::now(&tx, &who.id)?;
        let prefs = load_prefs(&tx, &who.id)?;
        let counts = db
            .notify_counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .read(&tx, &who.id)?;
        let items = match after {
            Some(after) => items(
                &tx,
                &who.id,
                after,
                &Prefs {
                    spaces: prefs.spaces && cursor.space > after.space,
                    chat: prefs.chat && cursor.chat > after.chat,
                    dms: prefs.dms && cursor.dm > after.dm,
                    ..prefs.clone()
                },
            )?,
            None => Vec::new(),
        };
        tx.commit()?;
        drop(conn);
        let Counts { spaces, chat, dms } = counts.as_ref().clone();
        Ok(Json(Summary {
            spaces,
            chat,
            dms,
            items,
            cursor: cursor.render(),
            prefs,
        }))
    })
    .await
}

// ---- Read positions ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    last_read: i64,
}

fn advance(
    tx: &Transaction<'_>,
    user: &str,
    scope: &str,
    conv: &str,
    last_read: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO notify_state (user_id, scope, conv, last_read) VALUES (?1, ?2, ?3, ?4)
          ON CONFLICT (user_id, scope, conv) DO UPDATE
              SET last_read = excluded.last_read WHERE excluded.last_read > last_read",
        params![user, scope, conv, last_read],
    )?;
    Ok(())
}

/// A refusal, or a storage failure (500).
enum Fail {
    Api(ApiError),
    Db(rusqlite::Error),
}

impl From<ApiError> for Fail {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

async fn transact<T: Send + 'static>(
    state: &AppState,
    work: impl FnOnce(&Transaction<'_>) -> Result<T, Fail> + Send + 'static,
) -> ApiResult<T> {
    api::db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match work(&tx) {
            Ok(value) => {
                tx.commit()?;
                Ok(Ok(value))
            }
            Err(Fail::Api(e)) => Ok(Err(e)),
            Err(Fail::Db(e)) => Err(e.into()),
        }
    })
    .await?
}

fn member_room(tx: &Transaction<'_>, user: &str, sid: &str, rid: &str) -> rusqlite::Result<bool> {
    crate::db::Db::room_member_in(tx, sid, rid, user)
}

/// `PUT /v1/spaces/{sid}/rooms/{rid}/read {last_read}`: 204. `last_read`
/// must be an event of that room or thread; an older one changes nothing.
async fn read_room(
    State(state): State<AppState>,
    who: Human,
    Path((sid, rid)): Path<(String, String)>,
    body: JsonBody<Read>,
) -> ApiResult<StatusCode> {
    let Json(body) = body?;
    transact(&state, move |tx| {
        if !member_room(tx, &who.id, &sid, &rid)? {
            return Err(ApiError::not_found("no such room").into());
        }
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM space_events WHERE id = ?1 AND space_id = ?2 AND room_id = ?3)",
            params![body.last_read, sid, rid],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(ApiError::bad_request("last_read must name an event of this room").into());
        }
        advance(tx, &who.id, &sid, &rid, body.last_read)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatRead {
    last_read: i64,
    #[serde(default)]
    thread_id: Option<String>,
}

/// `PUT /v1/chat/read {last_read, thread_id?}`: 204.
async fn read_chat(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<ChatRead>,
) -> ApiResult<StatusCode> {
    let Json(body) = body?;
    transact(&state, move |tx| {
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM personal_events
                 WHERE id = ?1 AND user_id = ?2 AND thread_id IS ?3)",
            params![body.last_read, who.id, body.thread_id],
            |r| r.get(0),
        )?;
        if !exists {
            if let Some(thread) = &body.thread_id
                && !thread_of(tx, &who.id, thread)?
            {
                return Err(ApiError::not_found("no such thread").into());
            }
            return Err(
                ApiError::bad_request("last_read must name an event of this conversation").into(),
            );
        }
        let conv = body.thread_id.unwrap_or_default();
        advance(tx, &who.id, CHAT, &conv, body.last_read)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

fn thread_of(tx: &Transaction<'_>, user: &str, thread: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM chat_threads WHERE id = ?1 AND user_id = ?2)",
        params![thread, user],
        |r| r.get(0),
    )
}

// ---- Mutes ----

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Space { space_id: String },
    Room { space_id: String, room_id: String },
    Dm { dm_id: String },
    Chat { thread_id: Option<String> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MuteBody {
    target: Target,
    muted: bool,
}

/// `PUT /v1/notifications/mute {target, muted}`: 204. Only what the person
/// can read now; anything else is 404.
async fn put_mute(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<MuteBody>,
) -> ApiResult<StatusCode> {
    let Json(body) = body?;
    transact(&state, move |tx| {
        let (scope, conv) = match &body.target {
            Target::Space { space_id } => {
                if crate::db::Db::membership_in(tx, space_id, &who.id)?.is_none() {
                    return Err(ApiError::not_found("no such Space").into());
                }
                (space_id.clone(), String::new())
            }
            Target::Room { space_id, room_id } => {
                if room_id.is_empty() || !member_room(tx, &who.id, space_id, room_id)? {
                    return Err(ApiError::not_found("no such room").into());
                }
                (space_id.clone(), room_id.clone())
            }
            Target::Dm { dm_id } => {
                let mine: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM dms WHERE id = ?1 AND ?2 IN (user_lo, user_hi))",
                    params![dm_id, who.id],
                    |r| r.get(0),
                )?;
                if !mine {
                    return Err(ApiError::not_found("no such conversation").into());
                }
                (DM.to_owned(), dm_id.clone())
            }
            Target::Chat { thread_id } => match thread_id {
                Some(t) if t.is_empty() || !thread_of(tx, &who.id, t)? => {
                    return Err(ApiError::not_found("no such thread").into());
                }
                t => (CHAT.to_owned(), t.clone().unwrap_or_default()),
            },
        };
        tx.execute(
            "INSERT INTO notify_state (user_id, scope, conv, muted) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (user_id, scope, conv) DO UPDATE SET muted = excluded.muted",
            params![who.id, scope, conv, body.muted],
        )?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/notifications", get(summary))
        .route("/v1/notifications/prefs", get(get_prefs).put(put_prefs))
        .route("/v1/notifications/mute", put(put_mute))
        .route("/v1/spaces/{sid}/rooms/{rid}/read", put(read_room))
        .route("/v1/chat/read", put(read_chat))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_round_trip_and_refuse_anything_else() {
        let c = Cursor {
            space: 1,
            chat: 22,
            dm: 333,
        };
        assert_eq!(Cursor::parse(&c.render()), Some(c));
        for bad in ["", "1.2", "1.2.3.4", "1.-2.3", "a.b.c", "1..3"] {
            assert_eq!(Cursor::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn previews_are_one_bounded_line() {
        assert_eq!(preview("  hi\n\nthere  "), "hi there");
        let long = "é".repeat(500);
        let p = preview(&long);
        assert_eq!(p.chars().count(), MAX_PREVIEW);
        assert!(p.ends_with('…'));
    }

    use crate::db::{Activity, Addressed, Author, Db, kind};

    fn agent_reply(db: &Db, sid: &str, run: &str) -> i64 {
        db.append_event_with(
            sid,
            "lobby",
            kind::AGENT,
            &Author::server("Metro"),
            "done",
            &Addressed::room(),
            Some(&Activity::agent(run, "Metro")),
        )
        .unwrap()
        .id
    }

    fn say(db: &Db, sid: &str, who: &str, text: &str) -> i64 {
        db.append_event(
            sid,
            "lobby",
            kind::MESSAGE,
            &Author {
                id: Some(who.into()),
                name: who.into(),
            },
            text,
            &Addressed::room(),
        )
        .unwrap()
        .id
    }

    #[test]
    fn a_070_database_starts_with_everything_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metro.sqlite3");
        let sid = {
            let db = Db::open(&path).unwrap();
            let sid = db.create_space("alice", "Team", 10).unwrap().id;
            db.add_member(&sid, "bob", 10).unwrap();
            say(&db, &sid, "alice", "old news");
            db.append_personal(
                "bob",
                kind::AGENT,
                &Author::server("Metro"),
                "old reply",
                &Addressed::room(),
            )
            .unwrap();
            sid
        };
        // As 0.7.0 left it: none of this lane's tables or its baseline.
        {
            let conn = Connection::open(&path).unwrap();
            let triggers = conn
                .prepare("SELECT name FROM sqlite_schema WHERE type = 'trigger' AND name GLOB 'notify_revision_*'")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            for trigger in triggers {
                conn.execute_batch(&format!("DROP TRIGGER {trigger}"))
                    .unwrap();
            }
            conn.execute_batch(&format!(
                "DROP TABLE notify_state; DROP TABLE notify_prefs; DROP TABLE notify_revision;
                 DROP INDEX notify_space_events;
                 DELETE FROM metro_meta WHERE key = '{BASELINE_KEY}';"
            ))
            .unwrap();
        }
        for round in 0..2 {
            let db = Db::open(&path).unwrap();
            if round == 1 {
                say(&db, &sid, "alice", "new");
            }
            let conn = db.lock();
            let counts = CountCache::default().read(&conn, "bob").unwrap();
            assert_eq!(counts.spaces[0].unread, round, "round {round}");
            assert_eq!(counts.chat.unread, 0);
        }
        // A fresh database counts everything (its baseline is zero).
        let fresh = Db::open_in_memory().unwrap();
        assert_eq!(baseline(&fresh.lock()).unwrap(), Baseline::default());
    }

    #[test]
    fn idle_counts_reuse_the_snapshot_even_with_a_long_unread_tail() {
        let db = Db::open_in_memory().unwrap();
        let sid = db.create_space("alice", "Team", 10).unwrap().id;
        let other = db.create_space("alice", "Private", 10).unwrap().id;
        db.add_member(&sid, "bob", 10).unwrap();
        let conn = db.lock();
        conn.execute(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
             INSERT INTO space_events (space_id, room_id, kind, actor, actor_id, text, created_at)
             SELECT ?1, 'lobby', 'message', 'Alice', 'alice', 'ordinary message', ?2 FROM n",
            params![sid, crate::db::now_ms()],
        )
        .unwrap();
        let mut cache = CountCache::default();
        let first = cache.read(&conn, "bob").unwrap();
        let cursor = Cursor::now(&conn, "bob").unwrap();
        assert_eq!((first.spaces[0].unread, first.spaces[0].mentions), (99, 0));
        for _ in 0..5 {
            let idle = cache.read(&conn, "bob").unwrap();
            assert!(Arc::ptr_eq(&first, &idle), "no repeated unread scan");
        }
        drop(conn);
        say(&db, &other, "alice", "not readable by Bob");
        assert!(Arc::ptr_eq(&first, &cache.read(&db.lock(), "bob").unwrap()));
        // An agent reply's mention status can change with no new room event.
        let last = agent_reply(&db, &sid, "run_bob");
        let mut conn = db.lock();
        let no_usage = cache.read(&conn, "bob").unwrap();
        assert_eq!(no_usage.spaces[0].mentions, 0);
        conn.execute(
            "INSERT INTO run_usage (run_id, user_id, space_id, scope, scope_id, model, created_at)
             VALUES ('run_bob', 'bob', ?1, 'room', 'lobby', 'm', 0)",
            [&sid],
        )
        .unwrap();
        assert_eq!(cache.read(&conn, "bob").unwrap().spaces[0].mentions, 1);
        assert!(Cursor::now(&conn, "bob").unwrap().space > cursor.space);

        // Advance only through the displayed event. A later reply is still
        // unread, and turning it into a tombstone invalidates that count too.
        let tx = conn.transaction().unwrap();
        advance(&tx, "bob", &sid, "lobby", cursor.space).unwrap();
        tx.commit().unwrap();
        let partial = cache.read(&conn, "bob").unwrap();
        assert_eq!(
            (partial.spaces[0].unread, partial.spaces[0].mentions),
            (1, 1)
        );
        conn.execute(
            "UPDATE space_events SET kind = 'deleted' WHERE id = ?1",
            [last],
        )
        .unwrap();
        assert_eq!(cache.read(&conn, "bob").unwrap().spaces[0].unread, 0);

        // Even if the read/mute state had not changed, the live grant must
        // be checked, including when there are no remaining unread rows.
        conn.execute(
            "DELETE FROM space_members WHERE space_id = ?1 AND user_id = 'bob'",
            [&sid],
        )
        .unwrap();
        assert!(cache.read(&conn, "bob").unwrap().spaces.is_empty());
        assert_eq!(Cursor::now(&conn, "bob").unwrap(), Cursor::default());
    }

    #[test]
    fn agent_replies_in_your_runs_are_mentions_and_chat_replies_count() {
        let db = Db::open_in_memory().unwrap();
        let sid = db.create_space("alice", "Team", 10).unwrap().id;
        db.add_member(&sid, "bob", 10).unwrap();
        db.lock()
            .execute(
                "INSERT INTO run_usage (run_id, user_id, space_id, scope, scope_id, model, created_at)
                 VALUES ('run_bob', 'bob', ?1, 'room', 'lobby', 'm', 0)",
                [&sid],
            )
            .unwrap();
        agent_reply(&db, &sid, "run_bob");
        agent_reply(&db, &sid, "run_alice");
        let conn = db.lock();
        let bob = space_counts(&conn, "bob").unwrap();
        assert_eq!((bob[0].unread, bob[0].mentions), (2, 1));
        let alice = space_counts(&conn, "alice").unwrap();
        assert_eq!((alice[0].unread, alice[0].mentions), (2, 0));
        let items = items(&conn, "bob", Cursor::default(), &Prefs::default()).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items[0].mention && !items[1].mention);
        drop(conn);

        db.append_personal(
            "bob",
            kind::MESSAGE,
            &Author {
                id: Some("bob".into()),
                name: "bob".into(),
            },
            "hi",
            &Addressed::room(),
        )
        .unwrap();
        let reply = db
            .append_personal(
                "bob",
                kind::AGENT,
                &Author::server("Metro"),
                "hello",
                &Addressed::room(),
            )
            .unwrap()
            .id;
        let conn = db.lock();
        assert_eq!(chat_counts(&conn, "bob").unwrap().unread, 1);
        assert_eq!(chat_counts(&conn, "alice").unwrap().unread, 0);
        let off = Prefs {
            spaces: false,
            ..Prefs::default()
        };
        let items = super::items(&conn, "bob", Cursor::default(), &off).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].event_id, reply);
        assert_eq!(items[0].context, "Chat");
        assert_eq!(items[0].place, Place::Chat { thread_id: None });
    }

    #[test]
    fn unreadable_prefs_read_as_defaults() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO notify_prefs VALUES ('a', 'not json', 0), ('b', '{\"mode\":\"mentions\"}', 0)",
            [],
        )
        .unwrap();
        assert_eq!(load_prefs(&conn, "a").unwrap(), Prefs::default());
        assert_eq!(load_prefs(&conn, "b").unwrap().mode, Mode::Mentions);
        assert_eq!(load_prefs(&conn, "c").unwrap(), Prefs::default());
    }
}
