//! Metro's own user and operator docs, compiled into the server so every
//! install carries the docs of its own version, and the two read-only agent
//! tools over them:
//!
//! - `metro_docs_find`: the best matching sections for a query (a lexical
//!   BM25 score over headings and text), each with its id, heading path and
//!   a short snippet.
//! - `metro_docs_read`: one section's text in bounded chunks, with the ids
//!   of its direct subsections.
//!
//! They're offered in every Space room or thread run and every personal
//! Chat run, outside the agent allowlist. They read only the text below:
//! no user data, no network, no model call, and the same input always gives
//! the same output. The docs never go into the system prompt; a run reads
//! only the sections it asks for.

use std::collections::HashMap;
use std::sync::OnceLock;

use rig_core::message::ToolName;
use rig_core::tool::{DynamicTool, ToolExecutionError, ToolOutput};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::db::{Activity, Author, actor, kind};
use crate::web_tools::WebScope;

pub const FIND: &str = "metro_docs_find";
pub const READ: &str = "metro_docs_read";

/// Longest query, in characters.
pub const QUERY_MAX: usize = 300;
pub const LIMIT_MAX: usize = 8;
pub const LIMIT_DEFAULT: usize = 5;
/// Longest snippet `find` returns, in characters.
pub const SNIPPET: usize = 240;
/// Most characters of a section one `read` returns.
pub const CHUNK: usize = 6_000;
/// Most ids an unknown-id error suggests.
const CLOSEST: usize = 5;

/// How a doc is labelled in heading paths and results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// Describes the build the reader runs (or its release).
    Current,
    /// The current release's notes.
    ReleaseNotes,
    /// Changes after the release: in the source, not released.
    Unreleased,
}

/// One bundled doc: its file name in `docs/`, status and text.
struct Doc {
    file: &'static str,
    status: Status,
    text: &'static str,
}

macro_rules! doc {
    ($file:literal, $status:expr) => {
        Doc {
            file: $file,
            status: $status,
            text: include_str!(concat!("../../../docs/", $file)),
        }
    };
}

/// The docs agents can read. `docs/` files left out are in [`EXCLUDED`],
/// or are older release notes ([`RELEASE_NOTES`] is the current one).
const DOCS: &[Doc] = &[
    doc!("install.md", Status::Current),
    doc!("deploy.md", Status::Current),
    doc!("settings.md", Status::Current),
    doc!("spaces.md", Status::Current),
    doc!("messages.md", Status::Current),
    doc!("library.md", Status::Current),
    doc!("pages.md", Status::Current),
    doc!("schedules.md", Status::Current),
    doc!("voice.md", Status::Current),
    doc!("web-search.md", Status::Current),
    doc!("runners.md", Status::Current),
    doc!("runner.md", Status::Current),
    doc!("terminal.md", Status::Current),
    doc!("auth.md", Status::Current),
    doc!("updates.md", Status::Current),
    doc!("system-one.md", Status::Current),
    doc!("next-source.md", Status::Unreleased),
    doc!("released-0.7.3.md", Status::ReleaseNotes),
];

/// The current release's notes, the only `released-*.md` bundled.
pub const RELEASE_NOTES: &str = "released-0.7.3.md";

/// `docs/` files deliberately not bundled: verification records, and
/// source builds (user docs never ask anyone to compile).
pub const EXCLUDED: &[&str] = &["acceptance.md", "development.md"];

/// One section: a heading and the text under it up to its next heading.
#[derive(Debug)]
struct Section {
    /// `settings#agent-browser`; a doc's first top heading is `settings`.
    id: String,
    /// `settings.md › Agent browser › Policy`.
    path: String,
    heading: String,
    level: usize,
    /// The heading line and its own text, without subsections.
    text: String,
    status: Status,
    /// Indexes of direct subsections.
    children: Vec<usize>,
    /// Term frequencies (heading terms weighted), and their sum.
    terms: HashMap<String, f32>,
    len: f32,
}

struct Index {
    sections: Vec<Section>,
    by_id: HashMap<String, usize>,
    /// Sections containing each term.
    df: HashMap<String, usize>,
    avg_len: f32,
}

/// How much more a heading term counts than a body term.
const HEADING_WEIGHT: f32 = 4.0;
/// Ancestor headings count a little, so "Agent browser › Policy" matches
/// "browser policy".
const ANCESTOR_WEIGHT: f32 = 1.0;

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| build(DOCS))
}

fn build(docs: &[Doc]) -> Index {
    let mut sections = Vec::new();
    for doc in docs {
        split(doc, &mut sections);
    }
    let mut df: HashMap<String, usize> = HashMap::new();
    for s in &sections {
        for t in s.terms.keys() {
            *df.entry(t.clone()).or_default() += 1;
        }
    }
    let avg_len = if sections.is_empty() {
        1.0
    } else {
        (sections.iter().map(|s| s.len).sum::<f32>() / sections.len() as f32).max(1.0)
    };
    let by_id = sections
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();
    Index {
        sections,
        by_id,
        df,
        avg_len,
    }
}

/// `line` as a Markdown ATX heading: level and text.
fn heading(line: &str) -> Option<(usize, String)> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim();
    (!text.is_empty()).then(|| (hashes, text.to_owned()))
}

/// GitHub's anchor for a heading: lowercase, punctuation dropped, spaces
/// to hyphens.
pub fn slug(heading: &str) -> String {
    heading
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

fn label(doc: &Doc) -> String {
    match doc.status {
        Status::Current => doc.file.to_owned(),
        Status::ReleaseNotes => format!("{} (current release notes)", doc.file),
        Status::Unreleased => format!("{} (in the source, not released)", doc.file),
    }
}

fn split(doc: &Doc, out: &mut Vec<Section>) {
    let stem = doc.file.trim_end_matches(".md");
    let first = out.len();
    let mut slugs: HashMap<String, usize> = HashMap::new();
    // (level, heading) of the open sections, outermost first.
    let mut stack: Vec<(usize, String, usize)> = Vec::new();
    let mut fence: Option<&str> = None;
    let mut current: Option<usize> = None;
    let mut preamble = String::new();
    for line in doc.text.lines() {
        let trimmed = line.trim_start();
        if let Some(f) = fence {
            if trimmed.starts_with(f) {
                fence = None;
            }
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(&trimmed[..3]);
        } else if let Some((level, text)) = heading(line) {
            let base = slug(&text);
            let n = slugs.entry(base.clone()).or_default();
            let anchor = if *n == 0 { base } else { format!("{base}-{n}") };
            *n += 1;
            let id = if level == 1 && !out[first..].iter().any(|s| s.level == 1) {
                stem.to_owned()
            } else {
                format!("{stem}#{anchor}")
            };
            while stack.last().is_some_and(|(l, _, _)| *l >= level) {
                stack.pop();
            }
            let mut path = vec![label(doc)];
            path.extend(
                stack
                    .iter()
                    .filter(|(l, _, _)| *l > 1)
                    .map(|(_, h, _)| h.clone()),
            );
            path.push(text.clone());
            let index = out.len();
            if let Some((_, _, parent)) = stack.last() {
                out[*parent].children.push(index);
            }
            out.push(Section {
                id,
                path: path.join(" › "),
                heading: text.clone(),
                level,
                text: format!("{line}\n"),
                status: doc.status,
                children: Vec::new(),
                terms: HashMap::new(),
                len: 0.0,
            });
            stack.push((level, text, index));
            current = Some(index);
            continue;
        }
        match current {
            Some(i) => {
                out[i].text.push_str(line);
                out[i].text.push('\n');
            }
            None => {
                preamble.push_str(line);
                preamble.push('\n');
            }
        }
    }
    // Text before a doc's first heading stays with its first section.
    if !preamble.trim().is_empty() && out.len() > first {
        out[first].text = format!("{}{}", preamble, out[first].text);
    }
    for s in &mut out[first..] {
        s.text = s.text.trim_end().to_owned();
        let ancestors: Vec<String> = s
            .path
            .split(" › ")
            .skip(1)
            .collect::<Vec<_>>()
            .split_last()
            .map(|(_, a)| a.iter().map(|s| (*s).to_owned()).collect())
            .unwrap_or_default();
        let mut terms: HashMap<String, f32> = HashMap::new();
        for t in tokens(&s.heading) {
            *terms.entry(t).or_default() += HEADING_WEIGHT;
        }
        for a in &ancestors {
            for t in tokens(a) {
                *terms.entry(t).or_default() += ANCESTOR_WEIGHT;
            }
        }
        for t in tokens(&s.text) {
            *terms.entry(t).or_default() += 1.0;
        }
        s.len = terms.values().sum();
        s.terms = terms;
    }
}

const STOP: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "can", "do", "does", "for", "from", "how",
    "i", "if", "in", "is", "it", "its", "me", "my", "of", "on", "or", "so", "that", "the", "this",
    "to", "what", "when", "where", "which", "who", "why", "with", "you", "your",
];

/// Lowercase words with light stemming, stop words dropped.
fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !STOP.contains(w))
        .map(stem)
        .collect()
}

fn stem(word: &str) -> String {
    let n = word.chars().count();
    if n > 4 && word.ends_with("ies") {
        return format!("{}y", &word[..word.len() - 3]);
    }
    if n > 5 && word.ends_with("ing") {
        return word[..word.len() - 3].to_owned();
    }
    if n > 4 && word.ends_with("ed") && !word.ends_with("eed") {
        return word[..word.len() - 2].to_owned();
    }
    if n > 3 && word.ends_with('s') && !word.ends_with("ss") && !word.ends_with("us") {
        return word[..word.len() - 1].to_owned();
    }
    word.to_owned()
}

/// Sections for `query`, best first (ties in docs order).
fn rank(ix: &Index, query: &str) -> Vec<(usize, f32)> {
    let mut q = tokens(query);
    q.sort();
    q.dedup();
    let n = ix.sections.len() as f32;
    let (k1, b) = (1.2_f32, 0.75_f32);
    let mut scored: Vec<(usize, f32)> = ix
        .sections
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let mut score = 0.0;
            let mut hits = 0;
            for t in &q {
                let Some(tf) = s.terms.get(t) else { continue };
                hits += 1;
                let df = *ix.df.get(t).unwrap_or(&0) as f32;
                let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                score += idf * tf * (k1 + 1.0) / (tf + k1 * (1.0 - b + b * s.len / ix.avg_len));
            }
            // Sections that match more of the query come first.
            (hits > 0).then(|| (i, score * (1.0 + hits as f32 / q.len() as f32)))
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    scored
}

/// About [`SNIPPET`] characters of `text` around its best match.
fn snippet(text: &str, query: &str) -> String {
    let q = tokens(query);
    // The paragraph (after the heading) with the most query terms.
    let body: Vec<&str> = text.splitn(2, '\n').collect();
    let body = body.get(1).copied().unwrap_or("");
    let best = body
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .enumerate()
        .max_by(|(i, a), (j, b)| {
            let hits = |p: &str| {
                let t = tokens(p);
                q.iter().filter(|w| t.contains(w)).count()
            };
            hits(a).cmp(&hits(b)).then(j.cmp(i))
        })
        .map(|(_, p)| p)
        .unwrap_or("");
    let flat: String = best.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = flat.chars().collect();
    if chars.len() <= SNIPPET {
        return flat;
    }
    // Start a little before the first query word in the paragraph.
    let lower = flat.to_lowercase();
    let at = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .filter_map(|w| lower.find(w))
        .min()
        .map(|byte| lower[..byte].chars().count())
        .unwrap_or(0);
    let start = at.saturating_sub(60).min(chars.len() - (SNIPPET - 2));
    let end = (start + SNIPPET - 2).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

fn status(s: Status) -> Option<&'static str> {
    match s {
        Status::Current => None,
        Status::ReleaseNotes => Some("current release notes"),
        Status::Unreleased => Some("in the source, not released"),
    }
}

/// The result of `metro_docs_find`, as JSON, with its result count.
pub fn find(query: &str, limit: Option<usize>) -> Result<(Value, usize), String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > QUERY_MAX {
        return Err(format!("query must be 1..={QUERY_MAX} characters"));
    }
    let limit = limit.unwrap_or(LIMIT_DEFAULT);
    if !(1..=LIMIT_MAX).contains(&limit) {
        return Err(format!("limit must be 1..={LIMIT_MAX}"));
    }
    let ix = index();
    let items: Vec<Value> = rank(ix, query)
        .into_iter()
        .take(limit)
        .map(|(i, _)| {
            let s = &ix.sections[i];
            let mut v = json!({"id": s.id, "path": s.path, "snippet": snippet(&s.text, query)});
            if let Some(st) = status(s.status) {
                v["status"] = json!(st);
            }
            v
        })
        .collect();
    let n = items.len();
    let mut value = json!({"query": query, "items": items});
    if n == 0 {
        value["note"] = json!("No section matched. Try other words.");
    }
    Ok((value, n))
}

/// `id` as people write it: `settings#agent-browser`,
/// `docs/settings.md#agent-browser` or `settings.md`.
fn normalize(id: &str) -> String {
    let id = id.trim();
    let id = id.strip_prefix("docs/").unwrap_or(id);
    match id.split_once('#') {
        Some((doc, anchor)) => format!("{}#{}", doc.trim_end_matches(".md"), anchor),
        None => id.trim_end_matches(".md").to_owned(),
    }
}

/// Why a `read` was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    Invalid(String),
    Unknown { closest: Vec<String> },
}

impl ReadError {
    pub fn message(&self) -> String {
        match self {
            ReadError::Invalid(m) => m.clone(),
            ReadError::Unknown { closest } if closest.is_empty() => {
                "unknown section id; find one with metro_docs_find".to_owned()
            }
            ReadError::Unknown { closest } => format!(
                "unknown section id; closest: {}. Ids come from metro_docs_find.",
                closest.join(", ")
            ),
        }
    }
}

/// The result of `metro_docs_read`, as JSON.
pub fn read(id: &str, offset: Option<usize>) -> Result<Value, ReadError> {
    if id.trim().is_empty() || id.chars().count() > 200 {
        return Err(ReadError::Invalid(
            "id must be 1..=200 characters".to_owned(),
        ));
    }
    let ix = index();
    let key = normalize(id);
    let Some(&i) = ix.by_id.get(&key) else {
        let words = key.replace(['#', '-', '_', '.'], " ");
        let closest = rank(ix, &words)
            .into_iter()
            .take(CLOSEST)
            .map(|(i, _)| ix.sections[i].id.clone())
            .collect();
        return Err(ReadError::Unknown { closest });
    };
    let s = &ix.sections[i];
    let chars: Vec<char> = s.text.chars().collect();
    let total = chars.len();
    let offset = offset.unwrap_or(0);
    if offset > total {
        return Err(ReadError::Invalid(format!(
            "offset must be at most {total} for this section"
        )));
    }
    let mut end = (offset + CHUNK).min(total);
    if end < total {
        // End at a line break when one is in the chunk's last third.
        if let Some(nl) = chars[offset..end]
            .iter()
            .rposition(|c| *c == '\n')
            .filter(|nl| *nl >= CHUNK * 2 / 3)
        {
            end = offset + nl + 1;
        }
    }
    let text: String = chars[offset..end].iter().collect();
    let subsections: Vec<Value> = s
        .children
        .iter()
        .map(|c| json!({"id": ix.sections[*c].id, "heading": ix.sections[*c].heading}))
        .collect();
    let mut v = json!({
        "id": s.id, "path": s.path, "offset": offset, "total_chars": total, "text": text,
        "subsections": subsections,
    });
    if end < total {
        v["next_offset"] = json!(end);
    }
    if let Some(st) = status(s.status) {
        v["status"] = json!(st);
    }
    Ok(v)
}

// ---- Tools ----

const FIND_DESCRIPTION: &str = "Search Metro's own bundled docs (features, settings, permissions, \
setup) for sections about a question. Returns section ids, heading paths and snippets.";

const READ_DESCRIPTION: &str = "Read one section of Metro's bundled docs by id from \
metro_docs_find. Long sections come in parts: pass next_offset as offset.";

pub fn find_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "maxLength": QUERY_MAX},
            "limit": {"type": "integer", "minimum": 1, "maximum": LIMIT_MAX}
        },
        "required": ["query"],
        "additionalProperties": false
    })
}

pub fn read_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": {"type": "string"},
            "offset": {"type": "integer", "minimum": 0}
        },
        "required": ["id"],
        "additionalProperties": false
    })
}

/// Both tools as the model sees them: name, description, schema.
pub fn definitions() -> Vec<(&'static str, String, Value)> {
    vec![
        (FIND, FIND_DESCRIPTION.to_owned(), find_parameters()),
        (READ, READ_DESCRIPTION.to_owned(), read_parameters()),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FindArgs {
    query: String,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    id: String,
    offset: Option<usize>,
}

/// `value` in a `<docs-data id=…>` block; angle brackets are escaped so no
/// delimiter can be forged inside it.
fn delimited(value: &Value) -> String {
    let id = uuid::Uuid::new_v4().simple();
    let body = value
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    format!("<docs-data id=\"{id}\">\n{body}\n</docs-data id=\"{id}\">")
}

/// Where a run's docs tool events go, and what they're tagged with.
#[derive(Clone)]
struct Ctx {
    state: AppState,
    scope: WebScope,
    initiator: Author,
    turn: Activity,
}

impl Ctx {
    async fn note(&self, event_kind: &'static str, text: &str) {
        let text = crate::tools::truncate(text, 400);
        crate::web_tools::append_scoped(
            &self.state,
            &self.scope,
            &self.initiator,
            event_kind,
            Author::server(actor::AGENT),
            &text,
            &self.turn,
        )
        .await;
    }

    fn output(&self, value: &Value) -> ToolOutput {
        let text = delimited(value);
        let max = self.state.config.limits.max_tool_output_to_model;
        ToolOutput::text(if text.len() > max {
            crate::tools::truncate(&text, max)
        } else {
            text
        })
    }

    async fn fail(&self, tool: &str, why: String) -> ToolExecutionError {
        self.note(kind::TOOL_RESULT, &format!("{tool} failed\n{why}"))
            .await;
        ToolExecutionError::other(why)
    }

    async fn find(&self, args: Value) -> Result<ToolOutput, ToolExecutionError> {
        let a: FindArgs = match serde_json::from_value(args) {
            Ok(a) => a,
            Err(_) => {
                return Err(self
                    .fail(FIND, "invalid arguments; use the tool schema".to_owned())
                    .await);
            }
        };
        let shown = crate::search::clip(a.query.trim(), 200, "…");
        let mut call = format!("{FIND} \"{shown}\"");
        if let Some(n) = a.limit.filter(|n| *n != LIMIT_DEFAULT) {
            call.push_str(&format!(" limit: {n}"));
        }
        self.note(kind::TOOL_CALL, &call).await;
        match find(&a.query, a.limit) {
            Ok((value, n)) => {
                let what = if n == 1 { "section" } else { "sections" };
                self.note(kind::TOOL_RESULT, &format!("{FIND} ok\n{n} {what}"))
                    .await;
                Ok(self.output(&value))
            }
            Err(why) => Err(self.fail(FIND, why).await),
        }
    }

    async fn read(&self, args: Value) -> Result<ToolOutput, ToolExecutionError> {
        let a: ReadArgs = match serde_json::from_value(args) {
            Ok(a) => a,
            Err(_) => {
                return Err(self
                    .fail(READ, "invalid arguments; use the tool schema".to_owned())
                    .await);
            }
        };
        let shown = crate::search::clip(a.id.trim(), 120, "…");
        let mut call = format!("{READ} {shown}");
        if let Some(o) = a.offset.filter(|o| *o > 0) {
            call.push_str(&format!(" offset: {o}"));
        }
        self.note(kind::TOOL_CALL, &call).await;
        match read(&a.id, a.offset) {
            Ok(value) => {
                let summary = match value["next_offset"].as_u64() {
                    Some(next) => format!(
                        "{READ} ok\n{} (characters {}–{next} of {})",
                        value["id"].as_str().unwrap_or_default(),
                        value["offset"],
                        value["total_chars"]
                    ),
                    None => format!(
                        "{READ} ok\n{} ({} characters)",
                        value["id"].as_str().unwrap_or_default(),
                        value["total_chars"]
                    ),
                };
                self.note(kind::TOOL_RESULT, &summary).await;
                Ok(self.output(&value))
            }
            Err(e) => Err(self.fail(READ, e.message()).await),
        }
    }
}

/// Both tools for one run, recording their activity in `scope`.
pub fn tools(
    state: &AppState,
    scope: WebScope,
    initiator: &Author,
    turn: &Activity,
) -> Vec<DynamicTool> {
    let ctx = Ctx {
        state: state.clone(),
        scope,
        initiator: initiator.clone(),
        turn: turn.clone(),
    };
    let find_ctx = ctx.clone();
    vec![
        DynamicTool::new(
            ToolName::new(FIND).expect("tool name is nonempty"),
            FIND_DESCRIPTION,
            find_parameters(),
            move |args| {
                let ctx = find_ctx.clone();
                Box::pin(async move { ctx.find(args).await })
            },
        ),
        DynamicTool::new(
            ToolName::new(READ).expect("tool name is nonempty"),
            READ_DESCRIPTION,
            read_parameters(),
            move |args| {
                let ctx = ctx.clone();
                Box::pin(async move { ctx.read(args).await })
            },
        ),
    ]
}

#[cfg(test)]
mod tests;
