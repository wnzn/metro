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
/// Longest section id `read` takes, in characters.
pub const ID_MAX: usize = 200;
/// Most ids an unknown-id error suggests.
const CLOSEST: usize = 5;

/// How a doc is labelled in heading paths and results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// Describes the build the reader runs (or its release).
    Current,
    /// The newest release notes, which may still be a draft.
    ReleaseNotes { draft: bool },
    /// Changes after the release: in the source, not released.
    Unreleased,
}

/// One bundled doc: its file name in `docs/`, status and text.
struct Doc {
    file: &'static str,
    status: Status,
    text: &'static str,
}

// The bundled docs, listed by `build.rs`: every `docs/*.md` except
// `EXCLUDED` and older release notes. It defines `DOCS`, `EXCLUDED` and
// `RELEASE_NOTES` (the newest `released-<version>.md`, chosen at build time).
include!(concat!(env!("OUT_DIR"), "/metro_docs_list.rs"));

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
    /// The heading's and text's terms in order, for proximity.
    seq: Vec<String>,
    /// The terms of the doc's file name (`web-search` → web, search).
    doc_terms: Vec<String>,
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
/// Extra weight of bold words, on top of their body count.
const BOLD_WEIGHT: f32 = 1.0;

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

/// Leading spaces of `line`, if at most three (CommonMark's block indent).
fn indent(line: &str) -> Option<&str> {
    let n = line.len() - line.trim_start_matches(' ').len();
    (n <= 3).then(|| &line[n..])
}

/// `line` as a Markdown ATX heading: level and text.
fn heading(line: &str) -> Option<(usize, String)> {
    let line = indent(line)?;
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

/// `line` as a code fence: its character, length and what follows it.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let line = indent(line)?;
    let c = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let n = line.chars().take_while(|x| *x == c).count();
    (n >= 3).then(|| (c, n, &line[n..]))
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
    match status_label(doc.status) {
        Some(label) => format!("{} ({label})", doc.file),
        None => doc.file.to_owned(),
    }
}

/// An open section while splitting.
struct Open {
    level: usize,
    heading: String,
    index: usize,
    /// The doc's title (its first top heading), left out of paths.
    title: bool,
}

fn split(doc: &Doc, out: &mut Vec<Section>) {
    let stem = doc.file.trim_end_matches(".md");
    let first = out.len();
    let mut slugs: HashMap<String, usize> = HashMap::new();
    let mut stack: Vec<Open> = Vec::new();
    // The open code fence: its character and length.
    let mut open_fence: Option<(char, usize)> = None;
    let mut current: Option<usize> = None;
    let mut preamble = String::new();
    for line in doc.text.lines() {
        if let Some((c, n)) = open_fence {
            // Only a fence of the same character, at least as long, with
            // nothing after it, closes the block.
            if fence(line)
                .is_some_and(|(fc, fnum, rest)| fc == c && fnum >= n && rest.trim().is_empty())
            {
                open_fence = None;
            }
        } else if let Some((c, n, _)) = fence(line) {
            open_fence = Some((c, n));
        } else if let Some((level, text)) = heading(line) {
            let base = slug(&text);
            let n = slugs.entry(base.clone()).or_default();
            let anchor = if *n == 0 { base } else { format!("{base}-{n}") };
            *n += 1;
            let title = level == 1 && !out[first..].iter().any(|s| s.level == 1);
            let id = if title {
                stem.to_owned()
            } else {
                format!("{stem}#{anchor}")
            };
            while stack.last().is_some_and(|o| o.level >= level) {
                stack.pop();
            }
            let mut path = vec![label(doc)];
            path.extend(stack.iter().filter(|o| !o.title).map(|o| o.heading.clone()));
            path.push(text.clone());
            let index = out.len();
            if let Some(parent) = stack.last() {
                out[parent.index].children.push(index);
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
                seq: Vec::new(),
                doc_terms: tokens(stem),
            });
            stack.push(Open {
                level,
                heading: text,
                index,
                title,
            });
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
        // Bold lead-ins ("**Deleting** is permanent…") work as small headings.
        for bold in s.text.split("**").skip(1).step_by(2) {
            for t in tokens(bold) {
                *terms.entry(t).or_default() += BOLD_WEIGHT;
            }
        }
        s.len = terms.values().sum();
        s.terms = terms;
        s.seq = tokens(&s.text);
    }
}

const STOP: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "can", "do", "does", "for", "from", "how",
    "i", "if", "in", "is", "it", "its", "me", "my", "of", "on", "or", "so", "that", "the", "this",
    "to", "what", "when", "where", "which", "who", "why", "with", "you", "your",
];

/// A lowercase word worth indexing: not a stop word, and not a lone letter.
fn keep(word: &str) -> bool {
    !STOP.contains(&word) && (word.chars().count() > 1 || word.chars().all(|c| c.is_ascii_digit()))
}

/// Lowercase words with light stemming, stop words dropped. Docs and
/// queries go through the same steps, so word forms meet.
fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .filter(|w| keep(w))
        .map(|w| stem(&w))
        .collect()
}

fn has_vowel(s: &str) -> bool {
    s.chars().any(|c| "aeiouy".contains(c))
}

/// A light English stemmer (lowercase ASCII words; others unchanged), so
/// "delete", "deleted", "deleting" and "deletion" meet, as do "share",
/// "shared", "sharing", and "configure" and "configuration".
fn stem(word: &str) -> String {
    let mut w = word.to_owned();
    if !w.is_ascii() || w.len() < 3 {
        return w;
    }
    // Plurals.
    if w.len() > 4 && w.ends_with("ies") {
        w.truncate(w.len() - 3);
        w.push('y');
    } else if w.ends_with("sses") {
        w.truncate(w.len() - 2);
    } else if w.len() > 3
        && w.ends_with('s')
        && !w.ends_with("ss")
        && !w.ends_with("us")
        && !w.ends_with("is")
    {
        w.pop();
    }
    // One derivational or inflectional suffix, keeping a vowel in the stem.
    let mut stripped = false;
    for (suffix, min) in [
        ("ation", 8),
        ("ing", 5),
        ("ied", 4),
        ("ed", 4),
        ("ion", 7),
        ("al", 7),
    ] {
        if w.len() < min || !w.ends_with(suffix) {
            continue;
        }
        let stem = &w[..w.len() - suffix.len()];
        if (suffix == "ion" && !(stem.ends_with('t') || stem.ends_with('s')))
            || (suffix == "ed" && stem.ends_with('e'))
            || !has_vowel(stem)
        {
            continue;
        }
        w = if suffix == "ied" {
            format!("{stem}y")
        } else {
            stem.to_owned()
        };
        stripped = true;
        break;
    }
    // "running" → "run", "stopped" → "stop"; not "install" or "add".
    if stripped && w.len() >= 4 {
        let b = w.as_bytes();
        let (x, y) = (b[b.len() - 2], b[b.len() - 1]);
        if x == y && !b"aeiouylsz".contains(&y) {
            w.pop();
        }
    }
    // "delete" and "delet(ed)" meet.
    if w.len() >= 3 && w.ends_with('e') && !w.ends_with("ee") {
        w.pop();
    }
    w
}

/// Words people use for what the docs call something else. Each group's
/// words stand in for each other in a query, at [`SYNONYM_WEIGHT`].
const SYNONYMS: &[&[&str]] = &[
    &["connect", "attach", "pair"],
    &["enable", "activate"],
    &["allow", "permission", "permit"],
    &["delete", "remove"],
    &["see", "access", "view"],
    &["file", "library", "document"],
];
const SYNONYM_WEIGHT: f32 = 0.6;

/// Two-word phrases rewritten to one word before a query is tokenized;
/// they match whole consecutive words only ("return online" stays).
const PHRASES: &[(&str, &str, &str)] = &[
    ("turn", "on", "enable"),
    ("switch", "on", "enable"),
    ("turn", "off", "disable"),
    ("switch", "off", "disable"),
];

/// `query`'s lowercase words, with [`PHRASES`] rewritten.
fn rewrite_phrases(query: &str) -> String {
    let words: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut out: Vec<&str> = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let phrase = words
            .get(i + 1)
            .and_then(|next| PHRASES.iter().find(|(a, b, _)| *a == words[i] && b == next));
        match phrase {
            Some((_, _, word)) => {
                out.push(word);
                i += 2;
            }
            None => {
                out.push(&words[i]);
                i += 1;
            }
        }
    }
    out.join(" ")
}

/// The query as groups of weighted terms: one group per query word, with
/// its synonyms. A section matches a group when it has any of its terms.
fn query_groups(query: &str) -> Vec<Vec<(String, f32)>> {
    let text = rewrite_phrases(query);
    let mut seen = Vec::new();
    let mut groups = Vec::new();
    for t in tokens(&text) {
        if seen.contains(&t) {
            continue;
        }
        seen.push(t.clone());
        let mut group = vec![(t.clone(), 1.0)];
        for syn in SYNONYMS {
            if syn.iter().any(|w| stem(w) == t) {
                for w in syn.iter().map(|w| stem(w)).filter(|w| *w != t) {
                    if !group.iter().any(|(g, _)| *g == w) {
                        group.push((w, SYNONYM_WEIGHT));
                    }
                }
            }
        }
        groups.push(group);
    }
    groups
}

/// Sections for `query`, best first (ties in docs order).
fn rank(ix: &Index, query: &str) -> Vec<(usize, f32)> {
    let groups = query_groups(query);
    let n = ix.sections.len() as f32;
    let (k1, b) = (2.0_f32, 0.5_f32);
    let mut scored: Vec<(usize, f32)> = ix
        .sections
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let mut score = 0.0;
            let mut hits = 0;
            for group in &groups {
                let best = group
                    .iter()
                    .filter_map(|(t, weight)| {
                        let tf = *s.terms.get(t)?;
                        let df = *ix.df.get(t).unwrap_or(&0) as f32;
                        let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                        Some(
                            weight * idf * tf * (k1 + 1.0)
                                / (tf + k1 * (1.0 - b + b * s.len / ix.avg_len)),
                        )
                    })
                    .fold(None, |m: Option<f32>, x| Some(m.map_or(x, |m| m.max(x))));
                if let Some(best) = best {
                    hits += 1;
                    score += best;
                }
            }
            if hits == 0 {
                return None;
            }
            // Sections that match more of the query come first, and those
            // where query words stand close together ("delete the Space").
            let near = 1.0 + PROXIMITY * near(&s.seq, &groups);
            // A doc named after a query word is about it (spaces.md, runners.md).
            let topic = groups
                .iter()
                .filter(|g| g.iter().any(|(t, _)| s.doc_terms.contains(t)))
                .count();
            let near = near * (1.0 + DOC_TOPIC * topic as f32 / groups.len() as f32);
            Some((i, score * near * (1.0 + hits as f32 / groups.len() as f32)))
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    scored
}

/// How much query words close together count; see [`near`].
const PROXIMITY: f32 = 0.5;
/// How much a doc named after query words counts; see [`rank`].
const DOC_TOPIC: f32 = 0.5;
/// How close, in terms, words count as together.
const WINDOW: usize = 3;

/// 0..=1: how often terms of different query groups stand within
/// [`WINDOW`] terms of each other in `seq` (three times or more is 1).
fn near(seq: &[String], groups: &[Vec<(String, f32)>]) -> f32 {
    if groups.len() < 2 {
        return 0.0;
    }
    let group_of = |t: &String| groups.iter().position(|g| g.iter().any(|(w, _)| w == t));
    let mut last: Vec<Option<usize>> = vec![None; groups.len()];
    let mut count = 0;
    for (pos, t) in seq.iter().enumerate() {
        let Some(g) = group_of(t) else { continue };
        if last
            .iter()
            .enumerate()
            .any(|(other, at)| other != g && at.is_some_and(|at| pos - at <= WINDOW))
        {
            count += 1;
        }
        last[g] = Some(pos);
    }
    (count.min(3) as f32) / 3.0
}

/// The words of `chars`: start and end, as indexes into `chars`.
fn word_spans(chars: &[char]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (i, c) in chars.iter().enumerate() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                spans.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        spans.push((s, chars.len()));
    }
    spans
}

/// About [`SNIPPET`] characters of `text` around its best match.
fn snippet(text: &str, query: &str) -> String {
    let q: Vec<String> = query_groups(query)
        .into_iter()
        .flatten()
        .map(|(t, _)| t)
        .collect();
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
    // Start a little before the first query word, found word by word on
    // the same characters, so positions never drift.
    let at = word_spans(&chars)
        .into_iter()
        .find(|(s, e)| {
            let w: String = chars[*s..*e].iter().collect::<String>().to_lowercase();
            keep(&w) && q.contains(&stem(&w))
        })
        .map_or(0, |(s, _)| s);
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

fn status_label(s: Status) -> Option<&'static str> {
    match s {
        Status::Current => None,
        Status::ReleaseNotes { draft: false } => Some("current release notes"),
        Status::Unreleased | Status::ReleaseNotes { draft: true } => {
            Some("in the source, not released")
        }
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
            if let Some(st) = status_label(s.status) {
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
    if id.trim().is_empty() || id.chars().count() > ID_MAX {
        return Err(ReadError::Invalid(format!(
            "id must be 1..={ID_MAX} characters"
        )));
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
    if let Some(st) = status_label(s.status) {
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
            "id": {"type": "string", "maxLength": ID_MAX},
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

/// The error when even a result's smallest form doesn't fit.
const TOO_LARGE: &str = "this result doesn't fit this run's tool output limit";

/// `value` cut to fit `max` bytes once delimited ([`delimited`]): `find`
/// drops its last items (`truncated`), `read` ends its text early (with
/// `next_offset` to read on). Returns what is delivered and its text,
/// always valid JSON in a complete envelope; `None` when no part fits.
fn fit(mut value: Value, max: usize) -> Option<(Value, String)> {
    let text = delimited(&value);
    if text.len() <= max {
        return Some((value, text));
    }
    if value["items"].is_array() {
        while value["items"].as_array().is_some_and(|i| !i.is_empty()) {
            if let Some(items) = value["items"].as_array_mut() {
                items.pop();
            }
            value["truncated"] = json!(true);
            let text = delimited(&value);
            if text.len() <= max {
                return Some((value, text));
            }
        }
    } else if let Some(full) = value["text"].as_str().map(str::to_owned) {
        let offset = value["offset"].as_u64().unwrap_or(0) as usize;
        let chars: Vec<char> = full.chars().collect();
        // The most characters of the text that fit: sizes only grow with it.
        let attempt = |n: usize, value: &mut Value| {
            value["text"] = json!(chars[..n].iter().collect::<String>());
            value["next_offset"] = json!(offset + n);
            value["note"] =
                json!("Cut to fit this run's tool output limit; read on from next_offset.");
            delimited(value)
        };
        let (mut lo, mut hi) = (0, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if attempt(mid, &mut value).len() <= max {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        if lo > 0 {
            let text = attempt(lo, &mut value);
            return Some((value, text));
        }
    }
    None
}

/// The activity line for what `find` delivered.
fn find_summary(delivered: &Value) -> String {
    let n = delivered["items"].as_array().map_or(0, Vec::len);
    let what = if n == 1 { "section" } else { "sections" };
    let cut = if delivered["truncated"] == true {
        " (cut to fit the output limit)"
    } else {
        ""
    };
    format!("{FIND} ok\n{n} {what}{cut}")
}

/// The activity line for what `read` delivered: the characters the model
/// got, not the section's.
fn read_summary(delivered: &Value) -> String {
    let id = delivered["id"].as_str().unwrap_or_default();
    let total = delivered["total_chars"].as_u64().unwrap_or(0);
    let from = delivered["offset"].as_u64().unwrap_or(0);
    let to = delivered["next_offset"].as_u64().unwrap_or(total);
    let cut = if delivered["note"].is_string() {
        " (cut to fit the output limit)"
    } else {
        ""
    };
    if from == 0 && to == total {
        format!("{READ} ok\n{id} ({total} characters)")
    } else {
        format!("{READ} ok\n{id} (characters {from}–{to} of {total}){cut}")
    }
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

    /// Fit `value` to the run's limit, record what was delivered (or the
    /// failure) and hand the same to the model.
    async fn deliver(
        &self,
        tool: &str,
        value: Value,
        summary: fn(&Value) -> String,
    ) -> Result<ToolOutput, ToolExecutionError> {
        match fit(value, self.state.config.limits.max_tool_output_to_model) {
            Some((delivered, text)) => {
                self.note(kind::TOOL_RESULT, &summary(&delivered)).await;
                Ok(ToolOutput::text(text))
            }
            None => Err(self.fail(tool, TOO_LARGE.to_owned()).await),
        }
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
            Ok((value, _)) => self.deliver(FIND, value, find_summary).await,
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
            Ok(value) => self.deliver(READ, value, read_summary).await,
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
mod release_name;
#[cfg(test)]
mod tests;
