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
        // Chat scopes arrive with their table; until then nothing serves one.
        Kind::Chat => Ok(None),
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
        Kind::Chat => Ok(None),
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
         WHERE a.runner_id = ?1 ORDER BY s.id",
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
}
