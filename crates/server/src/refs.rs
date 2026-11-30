//! Tagged items: `#` references to a library file, a Page, a room or
//! thread, or (in personal Chat) a Space, inside a message.
//!
//! - **Scope.** A message in a Space may tag only that Space's items. A
//!   personal Chat message may tag the person's own files and Pages, and
//!   Spaces and their items under the Metro in Chat grant
//!   ([`crate::meta::grant`]). DMs tag nothing.
//! - **People's refs** are sent as `refs` (`kind`, `id` and the UTF-8 byte
//!   range of the label in the submitted text). Each range holds exactly
//!   `#` and the item's current name as a standalone token, and the item is
//!   in scope and readable by the sender now; anything else is refused,
//!   never retargeted. Stored in the message's metadata over the trimmed
//!   text. Never recipients.
//! - **Agents' refs** are Markdown links `[label](metro:<kind>/<id>)` in a
//!   reply. Before the reply is stored each is checked against the run
//!   initiator's access and the destination's scope; an invalid one becomes
//!   its label as plain text ([`sanitize_reply_in`]). Links in code stay.
//! - Refs are data: they name an item, never grant access to it. Opening one
//!   goes through the item's own access-checked route. The model sees a
//!   person's refs as name, kind and id in Metro's context part of the turn.
//!
//! Ids: a file's asset id, a Page id, a Space id, and `<space_id>/<room_id>`
//! for a room or thread.

use std::collections::HashSet;

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, db};
use crate::auth::Human;
use crate::meta::grant::{Denied, Grant};

/// Most refs one message may carry.
pub const MAX: usize = 16;
/// Most items one suggestion lookup returns.
pub const SUGGEST_MAX: usize = 12;
/// Longest agent link label kept, in characters.
const LABEL_MAX: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    Page,
    Room,
    Space,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::File => "file",
            Kind::Page => "page",
            Kind::Room => "room",
            Kind::Space => "space",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "file" => Kind::File,
            "page" => Kind::Page,
            "room" => Kind::Room,
            "space" => Kind::Space,
            _ => return None,
        })
    }
}

/// One tagged item in a person's message: a half-open UTF-8 byte range of
/// the text (in a POST, of the submitted text; stored, of the trimmed text).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ref {
    pub kind: Kind,
    pub id: String,
    pub start: usize,
    pub end: usize,
}

/// Where a message goes, which decides what it may tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// A room or thread of this Space.
    Space(String),
    /// The person's own Chat (main or a thread).
    Chat,
}

/// An item as a person may see it in a scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Item {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    /// The Space it belongs to; `None` for personal files and Pages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_name: Option<String>,
    /// A file's media type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// Why a message's refs were refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Malformed: the text is the reason.
    Invalid(&'static str),
    /// Not in scope or not readable now, or the label isn't its name.
    Stale,
}

impl Refused {
    pub fn message(&self) -> &'static str {
        match self {
            Refused::Invalid(why) => why,
            Refused::Stale => {
                "an item you tagged isn't available here any more or was renamed; tag it again"
            }
        }
    }

    pub fn error(&self) -> ApiError {
        match self {
            Refused::Invalid(_) => ApiError::bad_request(self.message()),
            Refused::Stale => ApiError::conflict(self.message()),
        }
    }
}

// ---- Lookup ----

fn member(conn: &Connection, user: &str, space: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM space_members WHERE space_id = ?1 AND user_id = ?2)",
        params![space, user],
        |r| r.get(0),
    )
}

fn space_name(conn: &Connection, space: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT name FROM spaces WHERE id = ?1", [space], |r| {
        r.get(0)
    })
    .optional()
}

/// Whether `user` may tag items of `space` in `scope` now.
fn space_allowed(
    conn: &Connection,
    user: &str,
    scope: &Scope,
    space: &str,
) -> anyhow::Result<bool> {
    Ok(match scope {
        Scope::Space(s) => s == space && member(conn, user, space)?,
        Scope::Chat => Grant::new(user).check(conn, space)?.is_ok(),
    })
}

/// Item `kind`/`id` if `user` may tag it in `scope` now.
pub fn resolve_in(
    conn: &Connection,
    user: &str,
    scope: &Scope,
    kind: Kind,
    id: &str,
) -> anyhow::Result<Option<Item>> {
    let item = |name: String, space: Option<String>, mime: Option<String>| -> anyhow::Result<_> {
        let space_name = match &space {
            Some(s) => space_name(conn, s)?,
            None => None,
        };
        Ok(Some(Item {
            kind,
            id: id.to_owned(),
            name,
            space_id: space,
            space_name,
            mime_type: mime,
        }))
    };
    match kind {
        Kind::Space => {
            if *scope != Scope::Chat || crate::config::validate_id(id).is_err() {
                return Ok(None);
            }
            match Grant::new(user).check(conn, id)? {
                Ok(s) => item(s.name, None, None),
                Err(Denied::Off | Denied::NoSpace) => Ok(None),
            }
        }
        Kind::Room => {
            let Some((sid, rid)) = id.split_once('/') else {
                return Ok(None);
            };
            if crate::config::validate_id(sid).is_err()
                || crate::config::validate_id(rid).is_err()
                || !space_allowed(conn, user, scope, sid)?
            {
                return Ok(None);
            }
            let name: Option<String> = conn
                .query_row(
                    "SELECT name FROM space_rooms WHERE space_id = ?1 AND id = ?2",
                    params![sid, rid],
                    |r| r.get(0),
                )
                .optional()?;
            match name {
                Some(n) => item(n, Some(sid.to_owned()), None),
                None => Ok(None),
            }
        }
        Kind::File => {
            let row: Option<(String, String, Option<String>, String)> = conn
                .query_row(
                    "SELECT name, uploader_id, space_id, mime_type FROM library_assets WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((name, uploader, space, mime)) = row else {
                return Ok(None);
            };
            let ok = match &space {
                None => *scope == Scope::Chat && uploader == user,
                Some(s) => space_allowed(conn, user, scope, s)?,
            };
            if ok {
                item(name, space, Some(mime))
            } else {
                Ok(None)
            }
        }
        Kind::Page => {
            let row: Option<(String, Option<String>, Option<String>)> = conn
                .query_row(
                    "SELECT title, owner_id, space_id FROM pages WHERE id = ?1 AND deleted_at IS NULL",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((title, owner, space)) = row else {
                return Ok(None);
            };
            let ok = match &space {
                None => *scope == Scope::Chat && owner.as_deref() == Some(user),
                Some(s) => space_allowed(conn, user, scope, s)?,
            };
            if ok {
                item(title, space, None)
            } else {
                Ok(None)
            }
        }
    }
}

/// Up to [`SUGGEST_MAX`] items `user` may tag in `scope` now whose name
/// contains `query` (literal, case-insensitive for ASCII): Spaces, rooms
/// and threads (not reply threads), Pages, then files, newest first.
pub fn suggest_in(
    conn: &Connection,
    user: &str,
    scope: &Scope,
    query: &str,
) -> anyhow::Result<Vec<Item>> {
    let spaces: Vec<(String, String)> = match scope {
        Scope::Space(s) => match space_name(conn, s)? {
            Some(name) if member(conn, user, s)? => vec![(s.clone(), name)],
            _ => return Ok(Vec::new()),
        },
        Scope::Chat => match Grant::new(user).spaces(conn)? {
            Ok(all) => all.into_iter().map(|s| (s.id, s.name)).collect(),
            Err(_) => Vec::new(),
        },
    };
    let pattern = crate::quick_search::like_pattern(query);
    let names: std::collections::HashMap<&str, &str> = spaces
        .iter()
        .map(|(i, n)| (i.as_str(), n.as_str()))
        .collect();
    let allowed: HashSet<&str> = names.keys().copied().collect();
    let chat = *scope == Scope::Chat;
    // Each kind gets a share, so one long list never hides the others.
    let share = SUGGEST_MAX / if chat { 4 } else { 3 };
    // Read more than the share: rows of excluded Spaces are dropped after.
    let window = (SUGGEST_MAX * 4) as i64;
    let mut out = Vec::new();
    let in_space = |s: &Option<String>| s.as_deref().is_some_and(|s| allowed.contains(s));
    let push = |out: &mut Vec<Item>, kind, id: String, name, space: Option<String>, mime| {
        let space_name = space
            .as_deref()
            .and_then(|s| names.get(s))
            .map(|n| n.to_string());
        out.push(Item {
            kind,
            id,
            name,
            space_id: space,
            space_name,
            mime_type: mime,
        });
    };
    if chat {
        let mut n = 0;
        for (id, name) in &spaces {
            if n < share && like(name, query) {
                push(&mut out, Kind::Space, id.clone(), name.clone(), None, None);
                n += 1;
            }
        }
    }
    // Rooms and threads of the allowed Spaces.
    {
        let mut stmt = conn.prepare_cached(
            "SELECT r.space_id, r.id, r.name FROM space_rooms r
             JOIN space_members m ON m.space_id = r.space_id AND m.user_id = ?1
             WHERE r.anchor_event_id IS NULL AND r.name LIKE ?2 ESCAPE '\\'
             ORDER BY r.created_at DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![user, pattern, window], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut n = 0;
        for row in rows {
            let (sid, rid, name) = row?;
            if n < share && allowed.contains(sid.as_str()) {
                push(
                    &mut out,
                    Kind::Room,
                    format!("{sid}/{rid}"),
                    name,
                    Some(sid),
                    None,
                );
                n += 1;
            }
        }
    }
    // Pages: personal (Chat only) and the allowed Spaces'.
    {
        let mut stmt = conn.prepare_cached(
            "SELECT p.id, p.title, p.space_id FROM pages p
             WHERE p.deleted_at IS NULL AND p.title LIKE ?2 ESCAPE '\\' AND (
                 p.owner_id = ?1
                 OR EXISTS (SELECT 1 FROM space_members m
                            WHERE m.space_id = p.space_id AND m.user_id = ?1))
             ORDER BY p.updated_at DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![user, pattern, window], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        let mut n = 0;
        for row in rows {
            let (id, title, space) = row?;
            let ok = if space.is_none() {
                chat
            } else {
                in_space(&space)
            };
            if n < share && ok {
                push(&mut out, Kind::Page, id, title, space, None);
                n += 1;
            }
        }
    }
    // Files: personal (Chat only) and the allowed Spaces'.
    {
        let mut stmt = conn.prepare_cached(
            "SELECT a.id, a.name, a.space_id, a.mime_type FROM library_assets a
             WHERE a.name LIKE ?2 ESCAPE '\\' AND (
                 (a.space_id IS NULL AND a.uploader_id = ?1)
                 OR EXISTS (SELECT 1 FROM space_members m
                            WHERE m.space_id = a.space_id AND m.user_id = ?1))
             ORDER BY a.seq DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![user, pattern, window], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let left = SUGGEST_MAX.saturating_sub(out.len());
        let mut n = 0;
        for row in rows {
            let (id, name, space, mime) = row?;
            let ok = if space.is_none() {
                chat
            } else {
                in_space(&space)
            };
            if n < left && ok {
                push(&mut out, Kind::File, id, name, space, Some(mime));
                n += 1;
            }
        }
    }
    out.truncate(SUGGEST_MAX);
    Ok(out)
}

/// `query` in `name`, as SQL `LIKE` would match it (ASCII case-insensitive).
fn like(name: &str, query: &str) -> bool {
    name.to_ascii_lowercase()
        .contains(&query.to_ascii_lowercase())
}

// ---- People's refs ----

/// `refs` over `raw` (the submitted text), sorted and moved onto the
/// trimmed text. Checks shape only; [`check_in`] checks the items.
pub fn normalize(raw: &str, mut refs: Vec<Ref>) -> Result<Vec<Ref>, Refused> {
    const INVALID: Refused = Refused::Invalid("invalid tagged item");
    if refs.len() > MAX {
        return Err(Refused::Invalid("a message can tag at most 16 items"));
    }
    let offset = raw.len() - raw.trim_start().len();
    let end_max = offset + raw.trim().len();
    refs.sort_unstable_by_key(|r| r.start);
    let mut previous = offset;
    for r in &mut refs {
        if r.id.is_empty()
            || r.id.len() > 160
            || r.start < previous
            || r.end > end_max
            || r.end <= r.start + 1
        {
            return Err(INVALID);
        }
        let label = raw.get(r.start..r.end).ok_or(INVALID)?;
        if !label.starts_with('#')
            || label.contains(['\n', '\r'])
            || !crate::mentions::opens_token(raw[..r.start].chars().next_back())
            || !crate::mentions::closes_token(&raw[r.end..])
        {
            return Err(INVALID);
        }
        previous = r.end;
        r.start -= offset;
        r.end -= offset;
    }
    Ok(refs)
}

/// Each ref names an item `user` may tag in `scope` now, and its label (in
/// the trimmed `text`) is `#` and the item's current name.
pub fn check_in(
    conn: &Connection,
    user: &str,
    scope: &Scope,
    text: &str,
    refs: &[Ref],
) -> anyhow::Result<Result<(), Refused>> {
    for r in refs {
        let Some(item) = resolve_in(conn, user, scope, r.kind, &r.id)? else {
            return Ok(Err(Refused::Stale));
        };
        if text.get(r.start + 1..r.end) != Some(item.name.as_str()) {
            return Ok(Err(Refused::Stale));
        }
    }
    Ok(Ok(()))
}

/// [`normalize`] and [`check_in`] for a message POST: `None` when there
/// are none.
pub async fn checked(
    state: &AppState,
    user: &str,
    scope: Scope,
    raw: &str,
    text: &str,
    given: &[Ref],
) -> ApiResult<Option<Vec<Ref>>> {
    if given.is_empty() {
        return Ok(None);
    }
    let found = normalize(raw, given.to_vec()).map_err(|r| r.error())?;
    let (user, text, refs) = (user.to_owned(), text.to_owned(), found.clone());
    db(state, move |db| {
        check_in(&db.lock(), &user, &scope, &text, &refs)
    })
    .await?
    .map_err(|r| r.error())?;
    Ok(Some(found))
}

/// Whether `refs` overlap any of `ranges` (`(start, end)` byte ranges).
pub fn overlaps(refs: &[Ref], ranges: impl IntoIterator<Item = (usize, usize)>) -> bool {
    let ranges: Vec<_> = ranges.into_iter().collect();
    refs.iter()
        .any(|r| ranges.iter().any(|&(s, e)| r.start < e && s < r.end))
}

/// Ids of the Spaces among `refs`.
pub fn space_ids(refs: &[Ref]) -> impl Iterator<Item = String> + '_ {
    refs.iter()
        .filter(|r| r.kind == Kind::Space)
        .map(|r| r.id.clone())
}

/// A person's refs as the model sees them: name (as written), kind, id.
pub fn for_model(text: &str, refs: &[Ref]) -> Vec<Value> {
    refs.iter()
        .filter_map(|r| {
            let name = text.get(r.start + 1..r.end)?;
            Some(json!({ "name": name, "kind": r.kind, "id": r.id }))
        })
        .collect()
}

// ---- Agents' links ----

/// One `[label](metro:<kind>/<id>)` in `text`: its byte range, label, kind
/// and id. Labels hold no brackets or line breaks.
fn links(text: &str) -> Vec<(usize, usize, &str, &str, &str)> {
    const OPEN: &str = "](metro:";
    let code = crate::mentions::code_ranges(text, &[]);
    let in_code = |at: usize| code.iter().any(|&(s, e)| s <= at && at < e);
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find(OPEN) {
        let mid = from + found;
        from = mid + OPEN.len();
        let Some(start) = text[..mid].rfind(['[', ']', '\n']) else {
            continue;
        };
        if text.as_bytes()[start] != b'[' || in_code(start) {
            continue;
        }
        let label = &text[start + 1..mid];
        let rest = &text[mid + OPEN.len()..];
        let Some(close) = rest.find([')', ' ', '\n']) else {
            continue;
        };
        if rest.as_bytes()[close] != b')' {
            continue;
        }
        let Some((kind, id)) = rest[..close].split_once('/') else {
            continue;
        };
        let end = mid + OPEN.len() + close + 1;
        out.push((start, end, label, kind, id));
        from = end;
    }
    out
}

/// `text` (an agent's reply) with each `metro:` link checked for `user`
/// (the run's initiator; `None`: nobody, so none is valid) in `scope`: a
/// valid one stays, any other becomes its label as plain text.
pub fn sanitize_reply_in(
    conn: &Connection,
    user: Option<&str>,
    scope: &Scope,
    text: &str,
) -> anyhow::Result<String> {
    let found = links(text);
    if found.is_empty() {
        return Ok(text.to_owned());
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, label, kind, id) in found {
        let valid = match (user, Kind::parse(kind)) {
            (Some(user), Some(kind))
                if !label.trim().is_empty() && label.chars().count() <= LABEL_MAX =>
            {
                resolve_in(conn, user, scope, kind, id)?.is_some()
            }
            _ => false,
        };
        out.push_str(&text[cursor..start]);
        if valid {
            out.push_str(&text[start..end]);
        } else {
            out.push_str(label);
        }
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    Ok(out)
}

/// `text` with each room link (outside code) whose `<space_id>/<room_id>`
/// `keep` rejects made its plain label; everything else stays as it is.
/// `None` when nothing changed.
fn unlink_rooms(
    text: &str,
    mut keep: impl FnMut(&str) -> anyhow::Result<bool>,
) -> anyhow::Result<Option<String>> {
    if !text.contains("](metro:room/") {
        return Ok(None);
    }
    let mut out = String::with_capacity(text.len());
    let (mut cursor, mut changed) = (0, false);
    for (start, end, label, kind, id) in links(text) {
        if kind != Kind::Room.as_str() || keep(id)? {
            continue;
        }
        out.push_str(&text[cursor..start]);
        out.push_str(label);
        cursor = end;
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    out.push_str(&text[cursor..]);
    Ok(Some(out))
}

/// `text` (an agent's reply or a thread result) with its links to thread
/// `room_id` of `space_id`, exactly `[label](metro:room/<space>/<room>)`
/// outside code, made their plain label. `None` when it has none.
pub fn unlink_room(text: &str, space_id: &str, room_id: &str) -> Option<String> {
    let target = format!("{space_id}/{room_id}");
    unlink_rooms(text, |id| Ok(id != target)).ok().flatten()
}

/// An agent reply or thread result about to be written (`kind`), checked
/// once more in the writer's own lock or transaction: a room link stays
/// only while that room or thread exists, so one checked before a thread
/// was deleted isn't written after it. Other links and kinds are left as
/// they are. `None` when nothing changed.
pub fn live_room_links_in(
    conn: &Connection,
    kind: &str,
    text: &str,
) -> anyhow::Result<Option<String>> {
    if kind != crate::db::kind::AGENT && kind != crate::db::kind::THREAD {
        return Ok(None);
    }
    unlink_rooms(text, |id| {
        // Anything else was made plain text when the reply was checked.
        let Some((sid, rid)) = id.split_once('/') else {
            return Ok(true);
        };
        Ok(conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM space_rooms WHERE space_id = ?1 AND id = ?2)",
            params![sid, rid],
            |r| r.get(0),
        )?)
    })
}

/// [`sanitize_reply_in`] on the database; on a read failure every link
/// becomes plain text.
pub async fn sanitize_reply(
    state: &AppState,
    user: Option<&str>,
    scope: Scope,
    text: String,
) -> String {
    if !text.contains("](metro:") {
        return text;
    }
    let (user, fallback) = (user.map(str::to_owned), text.clone());
    let checked = state
        .db
        .call(move |db| sanitize_reply_in(&db.lock(), user.as_deref(), &scope, &text))
        .await;
    match checked {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "checking an agent reply's tagged items");
            let conn_free = |t: &str| {
                let mut out = String::new();
                let mut cursor = 0;
                for (s, e, label, _, _) in links(t) {
                    out.push_str(&t[cursor..s]);
                    out.push_str(label);
                    cursor = e;
                }
                out.push_str(&t[cursor..]);
                out
            };
            conn_free(&fallback)
        }
    }
}

// ---- HTTP ----

pub fn router() -> Router<AppState> {
    Router::new().route("/v1/refs", get(suggest))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuggestQuery {
    #[serde(default)]
    q: String,
    /// The destination Space; absent: the caller's personal Chat.
    space_id: Option<String>,
}

/// `GET /v1/refs?q=&space_id=`: items the caller may tag there now.
async fn suggest(
    State(state): State<AppState>,
    who: Human,
    query: Result<Query<SuggestQuery>, axum::extract::rejection::QueryRejection>,
) -> ApiResult<Json<Value>> {
    let Query(query) = query?;
    if query.q.chars().count() > crate::quick_search::MAX_QUERY_CHARS {
        return Err(ApiError::bad_request("q is too long"));
    }
    let scope = match query.space_id {
        Some(s) if crate::config::validate_id(&s).is_ok() => Scope::Space(s),
        Some(_) => return Err(ApiError::not_found("no such Space")),
        None => Scope::Chat,
    };
    if let Scope::Space(s) = &scope {
        crate::api::member_of(&state, s, &who).await?;
    }
    let (user, q) = (who.id.clone(), query.q.trim().to_owned());
    let items = db(&state, move |db| suggest_in(&db.lock(), &user, &scope, &q)).await?;
    Ok(Json(json!({ "items": items })))
}

#[cfg(test)]
mod tests;
