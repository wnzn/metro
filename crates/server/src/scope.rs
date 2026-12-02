//! Scopes: what a runner serves.
//!
//! A runner serves *scopes*. A scope is a Space (`s-<16 hex>`) or, since
//! 0.7.5, a person's personal Chat (`c-<16 hex>`). Both ids fit the runner's
//! Space-id slug, so the job queue, claims, results, heartbeats, task reports
//! and fences all work on scope ids unchanged.
//!
//! This module is the one place that reads "who serves this scope, at which
//! revision and fence". Nothing else formats or parses a scope key. A Chat
//! scope id is random and opaque; it never contains or derives from a user id.
//!
//! Not every scope is a Space: code that needs a Space (membership, rooms,
//! the Space row) must not treat a `c-` id as one.

use rusqlite::{Connection, OptionalExtension, params};

use crate::jobs::RunnerVersion;

/// Prefix of a Space id.
pub const SPACE_PREFIX: &str = "s-";
/// Prefix of a Chat scope id.
pub const CHAT_PREFIX: &str = "c-";

/// Longest scope id the runner accepts (`valid_space_id`).
const MAX_ID_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope<'a> {
    Space(&'a str),
    Chat(&'a str),
}

impl<'a> Scope<'a> {
    /// Classify `id`. `None` for anything that isn't a well-formed scope id:
    /// lowercase ASCII letters, digits, `-` and `_`, starting with a letter
    /// or digit, at most 64 bytes, and a known prefix.
    pub fn parse(id: &'a str) -> Option<Scope<'a>> {
        let b = id.as_bytes();
        let slug = !b.is_empty()
            && b.len() <= MAX_ID_LEN
            && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'));
        if !slug {
            return None;
        }
        if id.starts_with(SPACE_PREFIX) {
            Some(Scope::Space(id))
        } else if id.starts_with(CHAT_PREFIX) {
            Some(Scope::Chat(id))
        } else {
            None
        }
    }

    /// Whether `id` names a Chat scope (only the prefix is read).
    pub fn is_chat_id(id: &str) -> bool {
        id.starts_with(CHAT_PREFIX)
    }

    pub fn id(&self) -> &'a str {
        match self {
            Scope::Space(id) | Scope::Chat(id) => id,
        }
    }

    pub fn is_chat(&self) -> bool {
        matches!(self, Scope::Chat(_))
    }
}

enum Kind<'a> {
    Space(&'a str),
    Chat,
}

/// Lookups take any id the database may hold: only the Chat prefix is
/// special, everything else is read as a Space id as before.
fn kind_of(id: &str) -> Kind<'_> {
    if id.starts_with(CHAT_PREFIX) {
        Kind::Chat
    } else {
        Kind::Space(id)
    }
}

/// The scope's runner generation and fence.
///
/// `generation` goes up whenever who serves the scope changes (and on a token
/// rotation); `drop_before` is the fence, which does not move on a rotation.
pub(crate) fn queue_version_in(
    conn: &Connection,
    scope_id: &str,
) -> rusqlite::Result<Option<RunnerVersion>> {
    match kind_of(scope_id) {
        Kind::Space(sid) => conn
            .query_row(
                "SELECT runner_generation, runner_drop_before FROM spaces WHERE id = ?1",
                [sid],
                |r| {
                    Ok(RunnerVersion {
                        generation: r.get::<_, i64>(0)? as u64,
                        drop_before: r.get::<_, i64>(1)? as u64,
                    })
                },
            )
            .optional(),
        Kind::Chat => conn
            .query_row(
                "SELECT runner_generation, runner_drop_before FROM chat_scopes WHERE scope_id = ?1",
                [scope_id],
                |r| {
                    Ok(RunnerVersion {
                        generation: r.get::<_, i64>(0)? as u64,
                        drop_before: r.get::<_, i64>(1)? as u64,
                    })
                },
            )
            .optional(),
    }
}

/// The runner key serving the scope (`runner:<id>`, or `space:<sid>` for a
/// dedicated token) and its fence, or `None` without a runner.
pub(crate) fn assignment_in(
    conn: &Connection,
    scope_id: &str,
) -> rusqlite::Result<Option<(String, i64)>> {
    match kind_of(scope_id) {
        Kind::Space(sid) => Ok(conn
            .query_row(
                "SELECT CASE WHEN a.runner_id IS NOT NULL THEN 'runner:' || a.runner_id
                             WHEN s.runner_token_hash IS NOT NULL THEN 'space:' || s.id END,
                        s.runner_drop_before
                 FROM spaces s LEFT JOIN space_runners a ON a.space_id = s.id WHERE s.id = ?1",
                [sid],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
            .and_then(|(key, fence)| key.map(|k| (k, fence)))),
        Kind::Chat => Ok(conn
            .query_row(
                "SELECT runner_id, runner_drop_before FROM chat_scopes WHERE scope_id = ?1",
                [scope_id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
            .and_then(|(runner, fence)| runner.map(|id| (format!("runner:{id}"), fence)))),
    }
}

/// One scope a registered runner serves right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Served {
    pub scope_id: String,
    pub generation: u64,
    pub fence: i64,
}

/// Every scope the registered runner `runner_id` serves, ordered by id.
pub(crate) fn served_by_runner_in(
    conn: &Connection,
    runner_id: &str,
) -> rusqlite::Result<Vec<Served>> {
    let mut stmt = conn.prepare_cached(
        "SELECT s.id, s.runner_generation, s.runner_drop_before
         FROM space_runners a JOIN spaces s ON s.id = a.space_id
         WHERE a.runner_id = ?1
         UNION ALL
         SELECT scope_id, runner_generation, runner_drop_before
         FROM chat_scopes WHERE runner_id = ?1
         ORDER BY 1",
    )?;
    stmt.query_map(params![runner_id], |r| {
        Ok(Served {
            scope_id: r.get(0)?,
            generation: r.get::<_, i64>(1)? as u64,
            fence: r.get(2)?,
        })
    })?
    .collect()
}

// ---- Chat scopes ----

/// A person's Chat as a scope: one row per person, created at their first
/// attach and kept after a detach (`runner_id` null), so its generation only
/// goes up and a late job or report for an old attachment can never match a
/// new one. The scope id is random and opaque.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatScope {
    pub user_id: String,
    pub scope_id: String,
    pub runner_id: Option<String>,
    pub generation: i64,
}

fn row_chat(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChatScope> {
    Ok(ChatScope {
        user_id: r.get(0)?,
        scope_id: r.get(1)?,
        runner_id: r.get(2)?,
        generation: r.get(3)?,
    })
}

const CHAT_COLUMNS: &str = "user_id, scope_id, runner_id, runner_generation";

pub(crate) fn chat_scope_of_user_in(
    conn: &Connection,
    user_id: &str,
) -> rusqlite::Result<Option<ChatScope>> {
    conn.query_row(
        &format!("SELECT {CHAT_COLUMNS} FROM chat_scopes WHERE user_id = ?1"),
        [user_id],
        row_chat,
    )
    .optional()
}

/// The person's Chat scope, created now if they never had one.
pub(crate) fn ensure_chat_scope_in(tx: &Connection, user_id: &str) -> rusqlite::Result<ChatScope> {
    if let Some(c) = chat_scope_of_user_in(tx, user_id)? {
        return Ok(c);
    }
    let scope_id = format!("{CHAT_PREFIX}{}", crate::db::short_id());
    tx.execute(
        "INSERT INTO chat_scopes (user_id, scope_id) VALUES (?1, ?2)",
        params![user_id, scope_id],
    )?;
    Ok(ChatScope {
        user_id: user_id.to_owned(),
        scope_id,
        runner_id: None,
        generation: 0,
    })
}

/// Whose Chat the scope is.
pub(crate) fn chat_owner_in(conn: &Connection, scope_id: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT user_id FROM chat_scopes WHERE scope_id = ?1",
        [scope_id],
        |r| r.get(0),
    )
    .optional()
}

/// The owner of the Chat conversation `conversation` of scope `scope_id`
/// (`main`, or one of their Chat threads), when it exists.
pub(crate) fn chat_conversation_in(
    conn: &Connection,
    scope_id: &str,
    conversation: &str,
) -> rusqlite::Result<Option<String>> {
    let Some(owner) = chat_owner_in(conn, scope_id)? else {
        return Ok(None);
    };
    if conversation == crate::tasks::CHAT_MAIN {
        return Ok(Some(owner));
    }
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM chat_threads WHERE id = ?1 AND user_id = ?2)",
        params![conversation, owner],
        |r| r.get::<_, bool>(0),
    )
    .map(|exists| exists.then_some(owner))
}

/// A Chat conversation's name and whether it is a thread, for task views.
pub(crate) fn chat_conversation_name_in(
    conn: &Connection,
    scope_id: &str,
    conversation: &str,
) -> rusqlite::Result<(Option<String>, bool)> {
    if conversation == crate::tasks::CHAT_MAIN {
        return Ok((Some("Chat".to_owned()), false));
    }
    let Some(owner) = chat_owner_in(conn, scope_id)? else {
        return Ok((None, true));
    };
    let title: Option<String> = conn
        .query_row(
            "SELECT title FROM chat_threads WHERE id = ?1 AND user_id = ?2",
            params![conversation, owner],
            |r| r.get(0),
        )
        .optional()?;
    Ok((title, true))
}

/// How many Chats the runner serves.
pub(crate) fn chats_attached_in(conn: &Connection, runner_id: &str) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM chat_scopes WHERE runner_id = ?1",
        [runner_id],
        |r| r.get(0),
    )
}

// ---- folders ----

pub(crate) fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS scope_folders (
             scope_id   TEXT PRIMARY KEY NOT NULL,
             runner_key TEXT NOT NULL,
             folder     TEXT NOT NULL,
             set_by     TEXT NOT NULL,
             set_at     INTEGER NOT NULL,
             imported   INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS scope_folders_runner ON scope_folders (runner_key);
         -- A folder is a path on one runner's host: it never outlives who
         -- serves the scope. Triggers, so no path to remove or replace an
         -- assignment can forget it.
         CREATE TRIGGER IF NOT EXISTS scope_folders_detached
         AFTER DELETE ON space_runners BEGIN
             DELETE FROM scope_folders WHERE scope_id = OLD.space_id;
         END;
         CREATE TRIGGER IF NOT EXISTS scope_folders_attached
         AFTER INSERT ON space_runners BEGIN
             DELETE FROM scope_folders WHERE scope_id = NEW.space_id;
         END;
         CREATE TRIGGER IF NOT EXISTS scope_folders_replaced
         AFTER UPDATE OF runner_id ON space_runners WHEN OLD.runner_id <> NEW.runner_id BEGIN
             DELETE FROM scope_folders WHERE scope_id = OLD.space_id;
         END;
         CREATE TRIGGER IF NOT EXISTS scope_folders_token_revoked
         AFTER UPDATE OF runner_token_hash ON spaces
         WHEN OLD.runner_token_hash IS NOT NULL AND NEW.runner_token_hash IS NULL BEGIN
             DELETE FROM scope_folders WHERE scope_id = OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS scope_folders_space_deleted
         AFTER DELETE ON spaces BEGIN
             DELETE FROM scope_folders WHERE scope_id = OLD.id;
         END;
         CREATE TABLE IF NOT EXISTS chat_scopes (
             user_id            TEXT PRIMARY KEY NOT NULL,
             scope_id           TEXT NOT NULL UNIQUE,
             runner_id          TEXT REFERENCES runners (id),
             attached_at        INTEGER,
             runner_generation  INTEGER NOT NULL DEFAULT 0,
             runner_drop_before INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS chat_scopes_runner ON chat_scopes (runner_id);
         -- What a Chat's agent may use of its runner, per person: a tool
         -- switch (missing = on) and MCP servers and skills by name.
         CREATE TABLE IF NOT EXISTS chat_runner_tools (
             user_id    TEXT NOT NULL,
             tool       TEXT NOT NULL,
             enabled    INTEGER NOT NULL CHECK (enabled IN (0, 1)),
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (user_id, tool)
         );
         CREATE TABLE IF NOT EXISTS chat_capability_toggles (
             user_id    TEXT NOT NULL,
             kind       TEXT NOT NULL CHECK (kind IN ('mcp', 'skill')),
             name       TEXT NOT NULL,
             enabled    INTEGER NOT NULL CHECK (enabled IN (0, 1)),
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (user_id, kind, name)
         );
         CREATE TRIGGER IF NOT EXISTS scope_folders_chat_moved
         AFTER UPDATE OF runner_id ON chat_scopes BEGIN
             DELETE FROM scope_folders WHERE scope_id = OLD.scope_id;
         END;
         CREATE TRIGGER IF NOT EXISTS scope_folders_chat_deleted
         AFTER DELETE ON chat_scopes BEGIN
             DELETE FROM scope_folders WHERE scope_id = OLD.scope_id;
         END;",
    )
}

/// What the scope's folder choice is right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FolderState {
    /// No row: the default folder.
    None,
    /// The folder chosen for the scope's current runner.
    Chosen(String),
    /// A row for another runner, or with no runner at all: a path chosen on
    /// a host that no longer serves the scope. The triggers delete such rows,
    /// so this is only a defence, but it is never read as "no folder": a job
    /// would then run in the default folder instead of the one that was
    /// chosen. It fails, visibly, until the owner chooses (or clears) again.
    Stale,
}

/// What jobs, claims and listings say about a stale row.
pub const STALE_FOLDER: &str = "The folder choice is stale; choose it again.";

pub(crate) fn folder_state_in(conn: &Connection, scope_id: &str) -> rusqlite::Result<FolderState> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT runner_key, folder FROM scope_folders WHERE scope_id = ?1",
            [scope_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((row_key, folder)) = row else {
        return Ok(FolderState::None);
    };
    Ok(match assignment_in(conn, scope_id)? {
        Some((key, _)) if key == row_key => FolderState::Chosen(folder),
        _ => FolderState::Stale,
    })
}

/// The folders chosen for the other scopes of runner `key`, as `(scope, folder)`.
pub(crate) fn others_in(
    conn: &Connection,
    key: &str,
    scope_id: &str,
) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT scope_id, folder FROM scope_folders
         WHERE runner_key = ?1 AND scope_id <> ?2 ORDER BY scope_id",
    )?;
    stmt.query_map(params![key, scope_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

/// Whether the scope has a folder choice, stale or not: a runner that can't
/// serve folders must not get its jobs either way.
pub(crate) fn has_folder_in(conn: &Connection, scope_id: &str) -> rusqlite::Result<bool> {
    Ok(folder_state_in(conn, scope_id)? != FolderState::None)
}

/// Record `folder` for the scope on runner `key`.
pub(crate) fn set_folder_in(
    tx: &Connection,
    scope_id: &str,
    key: &str,
    folder: &str,
    by: &str,
    imported: bool,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO scope_folders (scope_id, runner_key, folder, set_by, set_at, imported)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (scope_id) DO UPDATE SET runner_key = excluded.runner_key,
             folder = excluded.folder, set_by = excluded.set_by, set_at = excluded.set_at,
             imported = excluded.imported",
        params![scope_id, key, folder, by, crate::db::now_ms(), imported],
    )?;
    Ok(())
}

/// Remove the scope's folder; whether there was one.
pub(crate) fn clear_folder_in(tx: &Connection, scope_id: &str) -> rusqlite::Result<bool> {
    Ok(tx.execute("DELETE FROM scope_folders WHERE scope_id = ?1", [scope_id])? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scope_ids() {
        assert_eq!(
            Scope::parse("s-0123456789abcdef"),
            Some(Scope::Space("s-0123456789abcdef"))
        );
        assert_eq!(
            Scope::parse("c-0123456789abcdef"),
            Some(Scope::Chat("c-0123456789abcdef"))
        );
        for bad in [
            "",
            "x-1",
            "s",
            "S-1",
            "s-../b",
            "s-a b",
            "c-é",
            "-s-1",
            &format!("s-{}", "a".repeat(63)),
        ] {
            assert_eq!(Scope::parse(bad), None, "{bad:?}");
        }
        assert!(Scope::parse(&format!("s-{}", "a".repeat(62))).is_some());
    }

    #[test]
    fn a_chat_scope_is_not_a_space() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let conn = db.lock();
        assert!(
            queue_version_in(&conn, "c-0123456789abcdef")
                .unwrap()
                .is_none()
        );
        assert!(
            assignment_in(&conn, "c-0123456789abcdef")
                .unwrap()
                .is_none()
        );
    }

    fn folder_of(db: &crate::db::Db, sid: &str) -> Option<String> {
        match folder_state_in(&db.lock(), sid).unwrap() {
            FolderState::Chosen(f) => Some(f),
            FolderState::None => None,
            FolderState::Stale => panic!("stale"),
        }
    }

    #[test]
    fn a_folder_never_outlives_who_serves_the_space() {
        use crate::runners::Visibility;
        let db = crate::db::Db::open_in_memory().unwrap();
        let sid = db.create_space("alice", "A", 10).unwrap().id;
        let mine = db
            .create_runner("alice", "laptop", Visibility::Personal, b"h1", 5)
            .unwrap();
        let other = db
            .create_runner("alice", "other", Visibility::Personal, b"h2", 5)
            .unwrap();
        let set = |key: &str| {
            set_folder_in(&db.lock(), &sid, key, "/p/a", "alice", false).unwrap();
        };
        // A row with no runner behind it is stale, never "no folder"; a
        // new attachment starts clean.
        set(&format!("runner:{}", mine.id));
        assert_eq!(
            folder_state_in(&db.lock(), &sid).unwrap(),
            FolderState::Stale
        );
        db.attach_runner(&sid, &mine.id, "alice").unwrap();
        assert_eq!(
            folder_state_in(&db.lock(), &sid).unwrap(),
            FolderState::None
        );
        // Attached: the choice for that runner is read; a row for another
        // runner is stale; the same runner reattached unchanged keeps it.
        set(&format!("runner:{}", other.id));
        assert_eq!(
            folder_state_in(&db.lock(), &sid).unwrap(),
            FolderState::Stale
        );
        assert!(has_folder_in(&db.lock(), &sid).unwrap());
        set(&format!("runner:{}", mine.id));
        assert_eq!(folder_of(&db, &sid).as_deref(), Some("/p/a"));
        db.attach_runner(&sid, &mine.id, "alice").unwrap();
        assert_eq!(folder_of(&db, &sid).as_deref(), Some("/p/a"));
        // A token rotation keeps it; replacing the runner deletes it.
        db.rotate_runner_token(&mine.id, b"h3").unwrap();
        assert_eq!(folder_of(&db, &sid).as_deref(), Some("/p/a"));
        db.attach_runner(&sid, &other.id, "alice").unwrap();
        assert_eq!(folder_of(&db, &sid), None);
        let rows = |db: &crate::db::Db| -> i64 {
            db.lock()
                .query_row("SELECT COUNT(*) FROM scope_folders", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(rows(&db), 0, "the row itself is gone, not just hidden");
        // Detach, and deleting the runner, delete it.
        set(&format!("runner:{}", other.id));
        db.detach_runner(&sid).unwrap();
        assert_eq!(rows(&db), 0);
        db.attach_runner(&sid, &other.id, "alice").unwrap();
        set(&format!("runner:{}", other.id));
        db.delete_runner(&other.id).unwrap();
        assert_eq!(rows(&db), 0);
    }

    #[test]
    fn a_dedicated_tokens_folder_survives_rotation_but_not_revocation_or_deletion() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let sid = db.create_space("alice", "A", 10).unwrap().id;
        let key = format!("space:{sid}");
        db.set_runner_token(&sid, b"t1").unwrap();
        set_folder_in(&db.lock(), &sid, &key, "/p/a", "alice", false).unwrap();
        db.set_runner_token(&sid, b"t2").unwrap();
        assert_eq!(folder_of(&db, &sid).as_deref(), Some("/p/a"));
        db.clear_runner_token(&sid).unwrap();
        assert_eq!(folder_of(&db, &sid), None);
        // A new token on a new host starts on the default folder.
        db.set_runner_token(&sid, b"t3").unwrap();
        assert_eq!(folder_of(&db, &sid), None);
        set_folder_in(&db.lock(), &sid, &key, "/p/b", "alice", false).unwrap();
        assert!(matches!(
            db.delete_space(&sid, "alice", "A").unwrap(),
            crate::spaces::Deleted::Done { .. }
        ));
        let left: i64 = db
            .lock()
            .query_row("SELECT COUNT(*) FROM scope_folders", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn the_other_folders_are_those_of_the_same_runner_only() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let c = db.lock();
        set_folder_in(&c, "s-a", "runner:r1", "/a", "u", false).unwrap();
        set_folder_in(&c, "s-b", "runner:r1", "/b", "u", false).unwrap();
        set_folder_in(&c, "s-c", "runner:r2", "/c", "u", false).unwrap();
        assert_eq!(
            others_in(&c, "runner:r1", "s-a").unwrap(),
            vec![("s-b".to_owned(), "/b".to_owned())]
        );
        assert!(others_in(&c, "space:s-z", "s-z").unwrap().is_empty());
    }
}
