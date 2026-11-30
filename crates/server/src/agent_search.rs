//! Semantic search for agents, always as the person who started the run:
//!
//! - `space_search`, a Space agent tool over **that Space only**: its
//!   library files through the person's own library index, and its rooms'
//!   and threads' messages through the person's own message index.
//! - The files part of Metro in Chat's `spaces_search`
//!   ([`crate::meta`]): the person's personal library and the Spaces the
//!   Metro in Chat grant allows.
//!
//! Both reuse the people-facing engines ([`crate::search`],
//! [`crate::library_search`]) with the person's own connections, so
//! retrieval, System One reranking, bounds and their access checks are
//! the same. Nobody else's index is ever read, and files are never indexed
//! here. Every call rechecks the grant before it searches and again before
//! it returns, and every result is checked again on its own right before
//! it is returned. Results carry a `ref` (`metro:file/<id>`,
//! `metro:room/<space_id>/<room_id>`, as [`crate::refs`]) an agent can tag in its reply; images, audio and
//! video come back as references with a locator, never content.

use rig_core::message::ToolName;
use rig_core::tool::{DynamicTool, ToolExecutionError, ToolOutput};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::Human;
use crate::db::{Activity, Addressed, Author, Db, Room, actor, kind, rfc3339_utc};
use crate::search::clip;
use crate::space_agents::SpaceAgent;

/// The Space agent tool, and its allowlist entry.
pub const SPACE_SEARCH: &str = "space_search";
/// Longest query, in characters.
pub const QUERY_MAX: usize = 500;
pub const LIMIT_MAX: usize = 10;
pub const LIMIT_DEFAULT: usize = 5;
/// Longest excerpt returned, in characters.
const EXCERPT: usize = 400;

// ---- Shared ----

/// Which corpora a call searches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kinds {
    pub files: bool,
    pub messages: bool,
}

impl Kinds {
    /// `kinds` as the model sent it: absent means both; otherwise a
    /// nonempty list of `files` and `messages`.
    pub fn parse(kinds: Option<&[String]>) -> Result<Kinds, String> {
        let Some(list) = kinds else {
            return Ok(Kinds {
                files: true,
                messages: true,
            });
        };
        let mut k = Kinds {
            files: false,
            messages: false,
        };
        for item in list {
            match item.as_str() {
                "files" => k.files = true,
                "messages" => k.messages = true,
                _ => return Err("kinds holds only \"files\" and \"messages\"".to_owned()),
            }
        }
        if !(k.files || k.messages) {
            return Err("kinds must not be empty".to_owned());
        }
        Ok(k)
    }
}

/// The trimmed query and the limit, or why they are refused.
pub fn check(query: &str, limit: Option<usize>) -> Result<(String, usize), String> {
    let q = query.trim();
    if q.is_empty() || q.chars().count() > QUERY_MAX {
        return Err(format!("query must be 1..={QUERY_MAX} characters"));
    }
    let limit = limit.unwrap_or(LIMIT_DEFAULT);
    if !(1..=LIMIT_MAX).contains(&limit) {
        return Err(format!("limit must be 1..={LIMIT_MAX}"));
    }
    Ok((q.to_owned(), limit))
}

/// The tag form of a library file ([`crate::refs`]): `metro:file/<id>`.
pub fn asset_ref(id: &str) -> String {
    format!("metro:file/{id}")
}

/// The tag form of a room or thread ([`crate::refs`]):
/// `metro:room/<space_id>/<room_id>`.
pub fn room_ref(space: &str, room: &str) -> String {
    format!("metro:room/{space}/{room}")
}

/// One corpus's results, and a short note when it couldn't be searched
/// (fully).
#[derive(Debug, Default)]
pub struct Section {
    pub items: Vec<Value>,
    pub note: Option<String>,
    /// System One ranked every returned result.
    pub reranked: bool,
}

/// A note from an engine (`notice`), bounded.
fn notice(text: Option<String>) -> Option<String> {
    text.map(|t| clip(&t, 300, "…"))
}

/// A synchronous scope check run on the database for each file result,
/// with the file's Space (`None`: the personal library).
pub type Scope =
    std::sync::Arc<dyn Fn(&Connection, Option<&str>) -> anyhow::Result<bool> + Send + Sync>;

/// Library search as `who` over `sources`, each result checked again
/// (readable now, same Space, and `scope` allows it). `whose` names the
/// person in notes ("the person who asked", "the user").
pub async fn files(
    state: &AppState,
    who: &Human,
    whose: &str,
    query: &str,
    sources: &[crate::library_search::Source],
    limit: usize,
    scope: Scope,
) -> Section {
    use crate::library_search::LibrarySearchError as E;
    let found =
        match crate::library_search::search_as(state, who, query, sources, limit, scope.clone())
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let note = match e {
                    E::NoMediaModel => format!(
                        "Files weren't searched: {whose} hasn't chosen a media embedding model in \
                     Settings."
                    ),
                    E::Busy => "File search is busy; try again shortly.".to_owned(),
                    E::Upstream(m) | E::Unusable(m) => {
                        format!("Files weren't searched: {}", clip(&m, 200, "…"))
                    }
                    E::Internal(m) => {
                        tracing::error!(error = %m, "agent file search");
                        "Files couldn't be searched.".to_owned()
                    }
                    other => format!("Files weren't searched: {}", other.message()),
                };
                return Section {
                    note: Some(note),
                    ..Section::default()
                };
            }
        };
    let reranked = found.ranking == crate::library_search::Ranking::Classifier;
    let note = notice(found.notice);
    let user = who.id.clone();
    let checked = state
        .db
        .call(move |db| checked_files(db, &user, &found.results, &scope))
        .await;
    match checked {
        Ok(items) => Section {
            reranked: reranked && !items.is_empty(),
            items,
            note,
        },
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "checking agent file results");
            Section {
                note: Some("Files couldn't be searched.".to_owned()),
                ..Section::default()
            }
        }
    }
}

/// The file results `user` may still read now, in the same library they
/// were found in, and that `scope` allows; as the model sees them.
pub(crate) fn checked_files(
    db: &Db,
    user: &str,
    results: &[crate::library_search::SearchResult],
    scope: &Scope,
) -> anyhow::Result<Vec<Value>> {
    let conn = db.lock();
    let mut items = Vec::new();
    for r in results {
        let Some(asset) = crate::library::visible_in(&conn, user, &r.asset_id)? else {
            continue;
        };
        if asset.space_id != r.space_id || !scope(&conn, asset.space_id.as_deref())? {
            continue;
        }
        items.push(file_item(r));
    }
    Ok(items)
}

/// A file result as the model sees it: a reference, a locator, and an
/// excerpt for documents only.
pub fn file_item(r: &crate::library_search::SearchResult) -> Value {
    let mut v = json!({
        "kind": "file", "ref": asset_ref(&r.asset_id), "asset_id": r.asset_id,
        "name": r.name, "mime_type": r.mime_type, "file_kind": r.kind.as_str(),
        "space_id": r.space_id, "locator": r.locator,
        "score": r.score, "score_kind": r.score_kind,
    });
    if let Some(e) = &r.excerpt {
        v["excerpt"] = json!(clip(e, EXCERPT, "…"));
    }
    v
}

/// Keep only live results, checking both corpora against the same DB snapshot.
/// A missing, unrelated or deleted message cannot authorize an old excerpt.
pub(crate) fn live_item(
    conn: &Connection,
    user: &str,
    item: &Value,
    scope: &Scope,
) -> anyhow::Result<bool> {
    let space = item["space_id"].as_str();
    if !scope(conn, space)? {
        return Ok(false);
    }
    match item["kind"].as_str() {
        Some("file") => {
            let Some(id) = item["asset_id"].as_str() else {
                return Ok(false);
            };
            Ok(crate::library::visible_in(conn, user, id)?
                .is_some_and(|a| a.space_id.as_deref() == space))
        }
        Some("message") => {
            let (Some(sid), Some(rid), Some(eid)) =
                (space, item["room_id"].as_str(), item["event_id"].as_i64())
            else {
                return Ok(false);
            };
            Ok(Db::room_member_in(conn, sid, rid, user)?
                && live_message(conn, sid, rid, eid)?.is_some())
        }
        _ => Ok(false),
    }
}

pub(crate) fn live_message(
    conn: &Connection,
    space: &str,
    room: &str,
    event: i64,
) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT created_at FROM space_events
         WHERE space_id = ?1 AND room_id = ?2 AND id = ?3 AND kind IN ('message', 'agent')",
        params![space, room, event],
        |row| row.get(0),
    )
    .optional()
}

/// `a` and `b` taking turns, so cutting from the end drops from both.
pub fn interleave(a: Vec<Value>, b: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return out,
            (x, y) => out.extend(x.into_iter().chain(y)),
        }
    }
}

// ---- space_search (Space agents) ----

const DESCRIPTION: &str = "Search this Space's files (only ones the asker indexed) and messages by \
meaning, as the person who asked. Media come back as references.";

pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "maxLength": QUERY_MAX},
            "kinds": {"type": "array", "items": {"enum": ["files", "messages"]}},
            "limit": {"type": "integer", "minimum": 1, "maximum": LIMIT_MAX}
        },
        "required": ["query"],
        "additionalProperties": false
    })
}

/// `space_search` as the model sees it: name, description, schema.
pub fn definitions() -> Vec<(&'static str, String, Value)> {
    vec![(SPACE_SEARCH, DESCRIPTION.to_owned(), parameters())]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    query: String,
    kinds: Option<Vec<String>>,
    limit: Option<usize>,
}

/// What one run's `space_search` is bound to.
#[derive(Clone)]
struct Ctx {
    state: AppState,
    space: String,
    room: String,
    user: String,
    name: String,
    agent: String,
    turn: Activity,
}

const REVOKED: &str = "this run no longer has permission to use this tool";
const INVALID: &str = "invalid arguments; use the tool schema";

fn space_search_allowed(
    conn: &Connection,
    space: &str,
    room: &str,
    user: &str,
    agent: &str,
) -> anyhow::Result<bool> {
    Ok(Db::room_member_in(conn, space, room, user)?
        && crate::space_agents::get_in(conn, space, agent)?.is_some_and(|a| a.allows(SPACE_SEARCH)))
}

impl Ctx {
    /// The live grant: the person is a member now, the room exists, and
    /// the agent still allows the tool.
    fn allowed_in(&self, conn: &Connection) -> anyhow::Result<bool> {
        space_search_allowed(conn, &self.space, &self.room, &self.user, &self.agent)
    }

    async fn allowed(&self) -> bool {
        let me = self.clone();
        match self
            .state
            .db
            .call(move |db| me.allowed_in(&db.lock()))
            .await
        {
            Ok(ok) => ok,
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "checking space_search");
                false
            }
        }
    }

    fn scope(&self) -> Scope {
        // A queued device job can retain this check; do not capture the
        // AppState that owns its relay.
        let (space, room, user, agent) = (
            self.space.clone(),
            self.room.clone(),
            self.user.clone(),
            self.agent.clone(),
        );
        std::sync::Arc::new(move |conn, sid| {
            Ok(sid == Some(space.as_str())
                && space_search_allowed(conn, &space, &room, &user, &agent)?)
        })
    }

    async fn note(&self, event_kind: &str, author: &str, text: &str) {
        self.state
            .append_with(
                &self.space,
                &self.room,
                event_kind,
                &Author::server(author),
                text,
                Some(&self.turn),
            )
            .await;
    }

    async fn refuse(&self, why: &str) -> ToolExecutionError {
        self.note(
            kind::ERROR,
            actor::SYSTEM,
            &format!("{SPACE_SEARCH} refused: {why}"),
        )
        .await;
        ToolExecutionError::other(why.to_owned())
    }

    async fn call(&self, args: Value) -> Result<ToolOutput, ToolExecutionError> {
        if !self.allowed().await {
            return Err(self.refuse(REVOKED).await);
        }
        let a: Args = match serde_json::from_value(args) {
            Ok(a) => a,
            Err(_) => return Err(self.refuse(INVALID).await),
        };
        let checked = check(&a.query, a.limit)
            .and_then(|(q, n)| Ok((q, n, Kinds::parse(a.kinds.as_deref())?)));
        let (query, limit, kinds) = match checked {
            Ok(c) => c,
            Err(why) => return Err(self.refuse(&why).await),
        };
        // The room sees what is searched, as with web search.
        let mut call = format!("{SPACE_SEARCH} \"{query}\"");
        if !(kinds.files && kinds.messages) {
            call.push_str(if kinds.files {
                " kinds: files"
            } else {
                " kinds: messages"
            });
        }
        if limit != LIMIT_DEFAULT {
            call.push_str(&format!(" limit: {limit}"));
        }
        self.note(kind::TOOL_CALL, actor::AGENT, &call).await;

        let who = Human {
            id: self.user.clone(),
            name: self.name.clone(),
        };
        let whose = "the person who asked";
        let (messages, files) = tokio::join!(
            async {
                if kinds.messages {
                    Some(self.messages(&who, whose, &query, limit).await)
                } else {
                    None
                }
            },
            async {
                if !kinds.files {
                    return None;
                }
                let sources = [crate::library_search::Source::Space(self.space.clone())];
                Some(
                    files(
                        &self.state,
                        &who,
                        whose,
                        &query,
                        &sources,
                        limit,
                        self.scope(),
                    )
                    .await,
                )
            }
        );
        let me = self.clone();
        match self
            .state
            .db
            .call(move |db| me.finish(&db.lock(), files, messages))
            .await
        {
            Ok(Some(text)) => Ok(ToolOutput::text(text)),
            Ok(None) => Err(self.refuse(REVOKED).await),
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "finishing space_search");
                Err(self.refuse("couldn't check search results").await)
            }
        }
    }

    fn finish(
        &self,
        conn: &Connection,
        files: Option<Section>,
        messages: Option<Section>,
    ) -> anyhow::Result<Option<String>> {
        if !self.allowed_in(conn)? {
            return Ok(None);
        }
        let scope = self.scope();
        let check = |mut section: Section| -> anyhow::Result<Section> {
            let mut live = Vec::new();
            for item in section.items {
                if live_item(conn, &self.user, &item, &scope)? {
                    live.push(item);
                }
            }
            section.reranked &= !live.is_empty();
            section.items = live;
            Ok(section)
        };
        let mut value = json!({"space_id": self.space});
        let mut notes = Vec::new();
        let mut counts = Vec::new();
        let (mut file_items, mut message_items) = (Vec::new(), Vec::new());
        if let Some(s) = files.map(check).transpose()? {
            counts.push(plural(s.items.len(), "file"));
            value["files_reranked"] = json!(s.reranked);
            notes.extend(s.note);
            file_items = s.items;
        }
        if let Some(s) = messages.map(check).transpose()? {
            counts.push(plural(s.items.len(), "message"));
            value["messages_reranked"] = json!(s.reranked);
            notes.extend(s.note);
            message_items = s.items;
        }
        if !notes.is_empty() {
            value["notes"] = json!(notes);
        }
        value["items"] = Value::Array(interleave(file_items, message_items));
        Db::append_event_in(
            conn,
            &self.space,
            &self.room,
            kind::TOOL_RESULT,
            &Author::server(actor::AGENT),
            &format!("{SPACE_SEARCH}: {}", counts.join(", ")),
            &Addressed::room(),
            Some(&self.turn),
        )?;
        Ok(Some(bounded(
            value,
            self.state.config.limits.max_tool_output_to_model,
        )))
    }

    /// This Space's messages through the person's own message index, each
    /// result checked again in this Space.
    async fn messages(&self, who: &Human, whose: &str, query: &str, limit: usize) -> Section {
        use crate::search::SearchError as E;
        let sources = [crate::search::Source::Space(self.space.clone())];
        let found = match crate::search::search_as(
            &self.state,
            who,
            query,
            &sources,
            limit,
            self.scope(),
        )
        .await
        {
            Ok(r) => r,
            Err(e) => {
                let note = match e {
                    E::NoEmbeddingModel => format!(
                        "Messages weren't searched: {whose} hasn't chosen an embeddings model in \
                         Settings."
                    ),
                    E::Busy => "Message search is busy; try again shortly.".to_owned(),
                    E::Upstream(m) => {
                        format!("Messages weren't searched: {}", clip(&m, 200, "…"))
                    }
                    other => {
                        tracing::error!(error = ?other, "agent message search");
                        "Messages couldn't be searched.".to_owned()
                    }
                };
                return Section {
                    note: Some(note),
                    ..Section::default()
                };
            }
        };
        let reranked = found.ranking == crate::search::Ranking::Classifier;
        let note = notice(found.notice);
        let me = self.clone();
        let checked = self
            .state
            .db
            .call(move |db| {
                let conn = db.lock();
                if !me.allowed_in(&conn)? {
                    return Ok(Vec::new());
                }
                let mut items = Vec::new();
                for r in found.results {
                    let (Some(sid), Some(rid)) = (&r.space_id, &r.room_id) else {
                        continue;
                    };
                    if *sid != me.space {
                        continue;
                    }
                    if let Some(v) = message_item(&conn, &me.space, rid, &r)? {
                        items.push(v);
                    }
                }
                Ok(items)
            })
            .await;
        match checked {
            Ok(items) => Section {
                reranked: reranked && !items.is_empty(),
                items,
                note,
            },
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "checking agent message results");
                Section {
                    note: Some("Messages couldn't be searched.".to_owned()),
                    ..Section::default()
                }
            }
        }
    }
}

/// A message result of `space`, if it is still a person's message or an
/// agent reply in that Space's room or thread.
fn message_item(
    conn: &Connection,
    space: &str,
    room_id: &str,
    r: &crate::search::SearchResult,
) -> anyhow::Result<Option<Value>> {
    let sent = live_message(conn, space, room_id, r.event_id)?;
    let (Some(sent), Some(room)) = (sent, Db::room_in(conn, space, room_id)?) else {
        return Ok(None);
    };
    Ok(Some(json!({
        "kind": "message", "ref": room_ref(space, room_id), "space_id": space, "room_id": room_id,
        "room_name": room_name(&room), "event_id": r.event_id, "author": r.actor,
        "excerpt": clip(&r.text, EXCERPT, "…"),
        "sent_at": crate::db::event_time(sent).and_then(rfc3339_utc), "score": r.score,
    })))
}

fn room_name(room: &Room) -> String {
    if room.is_reply_thread() {
        "Thread".to_owned()
    } else {
        format!("#{}", room.name)
    }
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// `value` as delimited, untrusted data that fits `max` bytes: its
/// `items` lose their last entries first (`truncated: true`).
pub fn bounded(mut value: Value, max: usize) -> String {
    let mut text = untrusted(&value);
    while text.len() > max
        && value["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    {
        if let Some(items) = value["items"].as_array_mut() {
            items.pop();
        }
        value["truncated"] = json!(true);
        text = untrusted(&value);
    }
    if text.len() > max {
        crate::tools::truncate(&text, max)
    } else {
        text
    }
}

/// `value` (JSON) in a `<search-data id=…>` block; angle brackets are
/// escaped so no delimiter can be forged inside it.
fn untrusted(value: &Value) -> String {
    let id = uuid::Uuid::new_v4().simple();
    let body = value
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    format!("<search-data id=\"{id}\">\n{body}\n</search-data id=\"{id}\">")
}

/// `space_search` for a room run, when the agent allows it and a person
/// started the run.
pub fn tool(
    state: &AppState,
    space: &str,
    room: &Room,
    initiator: &Author,
    turn: &Activity,
    agent: &SpaceAgent,
) -> Option<DynamicTool> {
    let user = initiator.id.clone()?;
    if !agent.allows(SPACE_SEARCH) {
        return None;
    }
    let ctx = Ctx {
        state: state.clone(),
        space: space.to_owned(),
        room: room.id.clone(),
        user,
        name: initiator.name.clone(),
        agent: agent.id.clone(),
        turn: turn.clone(),
    };
    Some(DynamicTool::new(
        ToolName::new(SPACE_SEARCH).expect("tool name is nonempty"),
        DESCRIPTION,
        parameters(),
        move |args| {
            let ctx = ctx.clone();
            Box::pin(async move { ctx.call(args).await })
        },
    ))
}

#[cfg(test)]
mod tests;
