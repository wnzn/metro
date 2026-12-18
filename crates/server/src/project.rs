//! Project instructions and project skills (0.7.7): what a Space's or a
//! personal Chat's runner folder says about itself.
//!
//! - **Instructions**: the folder's root `AGENTS.md` (or `CLAUDE.md` when
//!   that is absent), read by the runner (`project.context`, `project_v1`)
//!   and given to every Space room/thread and personal Chat run in that
//!   folder as the prompt's "Project instructions" segment
//!   ([`crate::prompt`]). Never Pages or DMs.
//! - **Project skills**: `<folder>/.agents/skills/<name>/SKILL.md`, listed
//!   with the runner's own skills for `skill_read` (`source: "project"`) and
//!   invocable as `/<name>` like them ([`SkillRef`]).
//!
//! Both are on by default. The Space owner turns them off per Space, the
//! Chat owner for their Chat (`project_instructions`, `project_skills` on
//! the capabilities PATCH), kept by name like the MCP and skill toggles in
//! [`crate::runner_caps`]; members read. Anyone who can write to the
//! folder (members through Files, agents through `workspace.write` or
//! `workspace.shell`) can change what later runs are told.
//!
//! **Fetching.** Only from the scope's own assigned runner, and only when it
//! said `project_v1` and `folders_v1` and is online: never another runner
//! or folder. Each fetch waits at most [`FETCH_BOUND`]; a run that can't get
//! the context proceeds with a one-line note saying why ([`Unavailable`]).
//! Results stay in memory for [`CACHE_TTL`] per scope, bound to the
//! assignment (runner, generation and fence), shared by runs, the
//! capabilities view and the composer's skill list. Project text is never
//! stored, written into a message, indexed or used as a recipient.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use metro_runner_ext::project::{self as wire, Context, Instructions};
use metro_runner_ext::skills::{Skill, valid_skill_name};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, db, member_of};
use crate::auth::Human;
use crate::db::now_ms;
use crate::jobs::JobError;

/// The longest a run start, a view or a message waits for a runner's
/// project context (or an invoked skill's SKILL.md).
pub const FETCH_BOUND: Duration = Duration::from_secs(10);
/// How long a fetched context is reused for the same assignment.
pub const CACHE_TTL: Duration = Duration::from_secs(30);
/// How long a failed fetch (timeout, error) is remembered, so every call
/// doesn't wait again.
const FAILURE_TTL: Duration = Duration::from_secs(10);
/// Most scopes kept in memory before old entries are dropped.
const MAX_ENTRIES: usize = 4096;
/// Slash commands Metro owns: a skill by that name is reachable only as
/// `/skill <name>`.
pub const BUILT_IN_COMMANDS: [&str; 3] = ["compact", "clear", "skill"];
/// Most turned-off project entries one Space or Chat keeps.
const MAX_TOGGLES: i64 = 512;

pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "-- The owner's project switches (0.7.7): missing = on. `instructions`
         -- has the empty name; `project_skill` is kept by name. A Space's
         -- rows go with the Space; a Chat's are its owner's.
         CREATE TABLE IF NOT EXISTS project_toggles (
             owner_kind TEXT NOT NULL CHECK (owner_kind IN ('space', 'chat')),
             owner_id   TEXT NOT NULL,
             kind       TEXT NOT NULL CHECK (kind IN ('instructions', 'project_skill')),
             name       TEXT NOT NULL,
             enabled    INTEGER NOT NULL CHECK (enabled IN (0, 1)),
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (owner_kind, owner_id, kind, name)
         );",
    )
}

/// In the Space deletion's transaction.
pub(crate) fn space_deleted(tx: &Connection, sid: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM project_toggles WHERE owner_kind = 'space' AND owner_id = ?1",
        [sid],
    )?;
    Ok(())
}

// ---- why there is no project context ----

/// Why a run, view or list has no project context: a fixed code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    NoRunner,
    RunnerOffline,
    /// Older than 0.7.7 (no `project_v1`), or without `folders_v1`, or it
    /// hasn't claimed since it was attached.
    RunnerUnsupported,
    Timeout,
    Error,
}

impl Unavailable {
    pub fn code(self) -> &'static str {
        match self {
            Unavailable::NoRunner => "no_runner",
            Unavailable::RunnerOffline => "runner_offline",
            Unavailable::RunnerUnsupported => "runner_unsupported",
            Unavailable::Timeout => "timeout",
            Unavailable::Error => "error",
        }
    }

    /// For the prompt's one-line note.
    pub fn text(self) -> &'static str {
        match self {
            Unavailable::NoRunner => "this conversation has no runner",
            Unavailable::RunnerOffline => "its runner is offline",
            Unavailable::RunnerUnsupported => {
                "its runner can't read project files (it needs Metro 0.7.7 or later)"
            }
            Unavailable::Timeout => "its runner didn't answer in time",
            Unavailable::Error => "its runner couldn't read the folder",
        }
    }
}

pub type Fetched = Result<Arc<Context>, Unavailable>;

// ---- the cache ----

/// The assignment a context was read under.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Fingerprint {
    key: String,
    generation: u64,
    fence: u64,
}

#[derive(Clone)]
struct Entry {
    at: Instant,
    fingerprint: Fingerprint,
    value: Fetched,
}

impl Entry {
    fn fresh(&self, now: Instant) -> bool {
        let ttl = if self.value.is_ok() {
            CACHE_TTL
        } else {
            FAILURE_TTL
        };
        now.duration_since(self.at) < ttl
    }
}

/// Each scope's last project context (memory only).
#[derive(Default)]
pub struct Cache {
    entries: Mutex<HashMap<String, Entry>>,
    /// One fetch per scope at a time.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl Cache {
    fn get(&self, scope: &str, fp: &Fingerprint) -> Option<Fetched> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .get(scope)
            .filter(|e| e.fingerprint == *fp && e.fresh(Instant::now()))
            .map(|e| e.value.clone())
    }

    fn put(&self, scope: &str, fingerprint: Fingerprint, value: Fetched) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if entries.len() >= MAX_ENTRIES {
            let now = Instant::now();
            entries.retain(|_, e| e.fresh(now));
        }
        entries.insert(
            scope.to_owned(),
            Entry {
                at: Instant::now(),
                fingerprint,
                value,
            },
        );
    }

    fn lock_for(&self, scope: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        if locks.len() >= MAX_ENTRIES {
            locks.retain(|_, l| Arc::strong_count(l) > 1);
        }
        locks.entry(scope.to_owned()).or_default().clone()
    }

    /// Forget `scope`'s context (tests; an owner's change needs no reset:
    /// toggles apply on top of the cached context).
    #[cfg(test)]
    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

/// The scope's runner and whether it can be asked: `Err` says why not.
fn target_in(
    conn: &Connection,
    scope: &str,
) -> rusqlite::Result<Result<(Fingerprint, bool), Unavailable>> {
    let Some((key, _)) = crate::scope::assignment_in(conn, scope)? else {
        return Ok(Err(Unavailable::NoRunner));
    };
    let Some(version) = crate::scope::queue_version_in(conn, scope)? else {
        return Ok(Err(Unavailable::NoRunner));
    };
    // A dedicated token's host row counts only for its generation.
    let generation = key
        .starts_with("space:")
        .then_some(version.generation as i64);
    let host = crate::runner_caps::host_in(conn, &key, generation)?;
    let supported = host.is_some_and(|h| h.features.project_v1 && h.features.folders_v1);
    if crate::scope::folder_state_in(conn, scope)? == crate::scope::FolderState::Stale {
        return Ok(Err(Unavailable::Error));
    }
    Ok(Ok((
        Fingerprint {
            key,
            generation: version.generation,
            fence: version.drop_before,
        },
        supported,
    )))
}

/// The scope's project context: cached, or fetched from its own runner
/// within [`FETCH_BOUND`]. An offline or older runner answers at once.
pub async fn context(state: &AppState, scope: &str) -> Fetched {
    let started = Instant::now();
    let s = scope.to_owned();
    let target = match state
        .db
        .call(move |db| Ok(target_in(&db.lock(), &s)?))
        .await
    {
        Ok(t) => t,
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "reading a scope's runner for project context");
            return Err(Unavailable::Error);
        }
    };
    let (fp, supported) = target?;
    if !crate::updates::last_seen(state, &fp.key).is_some_and(|(_, online)| online) {
        return Err(Unavailable::RunnerOffline);
    }
    if !supported {
        return Err(Unavailable::RunnerUnsupported);
    }
    if let Some(v) = state.project.get(scope, &fp) {
        return v;
    }
    let lock = state.project.lock_for(scope);
    let Ok(_guard) = tokio::time::timeout(FETCH_BOUND, lock.lock_owned()).await else {
        return Err(Unavailable::Timeout);
    };
    // Someone else may have fetched it while this waited.
    if let Some(v) = state.project.get(scope, &fp) {
        return v;
    }
    let left = FETCH_BOUND.saturating_sub(started.elapsed());
    // Bound to the assignment it was read under: a change since fails it.
    let job = crate::tools::queue_job(
        state,
        scope,
        wire::CONTEXT_JOB,
        json!({}),
        Some(fp.fence as i64),
        None,
    );
    let value = match tokio::time::timeout(left, job).await {
        Err(_) | Ok(Err(JobError::NotClaimed | JobError::TimedOut)) => Err(Unavailable::Timeout),
        Ok(Err(_)) => Err(Unavailable::Error),
        Ok(Ok(o)) if !o.ok => Err(Unavailable::Error),
        Ok(Ok(o)) => Context::parse(o.output.as_bytes())
            .map(Arc::new)
            .map_err(|e| {
                tracing::warn!(error = %e, "a runner's project context was refused");
                Unavailable::Error
            }),
    };
    state.project.put(scope, fp, value.clone());
    value
}

/// What the cache holds for `scope` now, without asking a runner (the
/// context breakdown never calls out). Only an entry read under the
/// scope's current assignment counts: a changed runner, token or folder
/// (each moves the fence) is a miss, as it is for runs.
pub async fn cached(state: &AppState, scope: &str) -> Option<Fetched> {
    let s = scope.to_owned();
    let target = state
        .db
        .call(move |db| Ok(target_in(&db.lock(), &s)?))
        .await
        .inspect_err(|e| {
            tracing::error!(error = %format!("{e:#}"), "reading a scope's runner for the breakdown");
        })
        .ok()?;
    let (fp, _) = target.ok()?;
    state.project.get(scope, &fp)
}

/// Whether a runner job reads project files (`project_v1` only).
pub fn is_project_job(tool: &str, arguments: &Value) -> bool {
    tool == wire::CONTEXT_JOB
        || (tool == "skill.read"
            && arguments.get("source").and_then(Value::as_str) == Some(wire::SOURCE_PROJECT))
}

// ---- the owner's switches ----

/// What the owner turned off.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Toggles {
    pub instructions_off: bool,
    pub off_skills: BTreeSet<String>,
}

impl Toggles {
    /// Nothing on: what a run gets when the switches can't be read.
    fn closed() -> Self {
        Toggles {
            instructions_off: true,
            off_skills: BTreeSet::new(),
        }
    }
}

/// Whose switches apply to `scope`: a Space's, or the Chat owner's.
fn owner_in(conn: &Connection, scope: &str) -> rusqlite::Result<Option<(&'static str, String)>> {
    if crate::scope::Scope::is_chat_id(scope) {
        return conn
            .query_row(
                "SELECT user_id FROM chat_scopes WHERE scope_id = ?1",
                [scope],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|u| u.map(|u| ("chat", u)));
    }
    Ok(Some(("space", scope.to_owned())))
}

pub(crate) fn toggles_in(conn: &Connection, scope: &str) -> rusqlite::Result<Toggles> {
    let Some((kind, id)) = owner_in(conn, scope)? else {
        return Ok(Toggles::default());
    };
    toggles_of(conn, kind, &id)
}

fn toggles_of(conn: &Connection, owner_kind: &str, owner_id: &str) -> rusqlite::Result<Toggles> {
    let mut stmt = conn.prepare_cached(
        "SELECT kind, name FROM project_toggles
         WHERE owner_kind = ?1 AND owner_id = ?2 AND enabled = 0",
    )?;
    let rows = stmt.query_map(params![owner_kind, owner_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut t = Toggles::default();
    for row in rows {
        let (kind, name) = row?;
        if kind == "instructions" {
            t.instructions_off = true;
        } else {
            t.off_skills.insert(name);
        }
    }
    Ok(t)
}

/// A PATCH's project part: `project_instructions` and `project_skills`.
#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct Changes {
    #[serde(default)]
    pub project_instructions: Option<bool>,
    #[serde(default)]
    pub project_skills: BTreeMap<String, bool>,
}

impl Changes {
    pub fn check(&self) -> ApiResult<()> {
        if self.project_skills.len() > 64 {
            return Err(ApiError::bad_request("at most 64 changes of each kind"));
        }
        if let Some(n) = self.project_skills.keys().find(|n| !valid_skill_name(n)) {
            return Err(ApiError::bad_request(format!(
                "{:?} is not a skill name",
                metro_runner_ext::clip(n, 64)
            )));
        }
        Ok(())
    }
}

/// Apply `changes` for a Space (`"space"`, its id) or a Chat (`"chat"`, its
/// owner's id) in the caller's writing transaction. `false`: too many
/// turned-off entries (the caller drops the transaction).
pub(crate) fn apply_in(
    tx: &Connection,
    owner_kind: &str,
    owner_id: &str,
    changes: &Changes,
) -> rusqlite::Result<bool> {
    let now = now_ms();
    let set = |kind: &str, name: &str, on: bool| -> rusqlite::Result<()> {
        if on {
            tx.execute(
                "DELETE FROM project_toggles
                 WHERE owner_kind = ?1 AND owner_id = ?2 AND kind = ?3 AND name = ?4",
                params![owner_kind, owner_id, kind, name],
            )?;
        } else {
            tx.execute(
                "INSERT INTO project_toggles (owner_kind, owner_id, kind, name, enabled, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5)
                 ON CONFLICT (owner_kind, owner_id, kind, name)
                 DO UPDATE SET enabled = 0, updated_at = ?5",
                params![owner_kind, owner_id, kind, name, now],
            )?;
        }
        Ok(())
    };
    if let Some(on) = changes.project_instructions {
        set("instructions", "", on)?;
    }
    for (name, on) in &changes.project_skills {
        set("project_skill", name, *on)?;
    }
    let n: i64 = tx.query_row(
        "SELECT COUNT(*) FROM project_toggles WHERE owner_kind = ?1 AND owner_id = ?2",
        params![owner_kind, owner_id],
        |r| r.get(0),
    )?;
    Ok(n <= MAX_TOGGLES)
}

// ---- what a run gets ----

/// The project context one run gets, after the owner's switches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Project {
    /// The instructions, when present and switched on.
    pub instructions: Option<Instructions>,
    /// Enabled project skills.
    pub skills: Vec<Skill>,
    /// Why there is no context at all.
    pub unavailable: Option<Unavailable>,
}

/// `fetched` with `toggles` applied.
pub fn combine(fetched: &Fetched, toggles: &Toggles) -> Project {
    match fetched {
        Err(u) => Project {
            unavailable: Some(*u),
            ..Default::default()
        },
        Ok(c) => Project {
            instructions: c.instructions.clone().filter(|_| !toggles.instructions_off),
            skills: c
                .skills
                .iter()
                .filter(|s| !toggles.off_skills.contains(&s.name))
                .cloned()
                .collect(),
            unavailable: None,
        },
    }
}

/// The scope's project context for a run (or a check), switches applied.
pub async fn for_run(state: &AppState, scope: &str) -> Project {
    let fetched = context(state, scope).await;
    let s = scope.to_owned();
    let toggles = state
        .db
        .call(move |db| Ok(toggles_in(&db.lock(), &s)?))
        .await
        .unwrap_or_else(|e| {
            tracing::error!(error = %format!("{e:#}"), "reading project switches");
            Toggles::closed()
        });
    combine(&fetched, &toggles)
}

// ---- invoked skills ----

/// Where a skill lives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The runner's own skills folder.
    #[default]
    Runner,
    /// `.agents/skills` in the assigned folder.
    Project,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Runner => wire::SOURCE_RUNNER,
            Source::Project => wire::SOURCE_PROJECT,
        }
    }
}

/// A skill a person invoked with a message (`/name`, `/skill name`): kept on
/// the message as its name and source, never its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillRef {
    pub name: String,
    #[serde(default)]
    pub source: Source,
}

impl SkillRef {
    pub fn check(&self) -> ApiResult<()> {
        if !valid_skill_name(&self.name) {
            return Err(ApiError::bad_request("skill.name must be a skill name"));
        }
        Ok(())
    }
}

/// The 409 a message gets when its skill can't be used now.
pub fn unavailable_error() -> ApiError {
    ApiError::conflict("that skill isn't available here now").with_code("skill_unavailable")
}

/// Why an invoked skill couldn't be loaded for its run: Metro's own fixed
/// texts, shown in the conversation. Never the runner's output, which
/// stays in the server log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillFailure {
    /// Not in the runner's report or the folder's list now, or switched off.
    TurnedOff,
    NoRunner,
    RunnerOffline,
    RunnerUnsupported,
    /// The runner took too long (to claim, answer or list the folder).
    Timeout,
    /// The runner's queue was full.
    Busy,
    /// The conversation's runner or its folder changed meanwhile.
    RunnerChanged,
    /// The folder couldn't be listed.
    FolderUnreadable,
    /// The runner answered `skill.read` with a failure.
    Unreadable,
    /// Metro couldn't read its own records.
    Internal,
}

impl SkillFailure {
    pub fn text(self) -> &'static str {
        match self {
            SkillFailure::TurnedOff => "it was turned off or is no longer there",
            SkillFailure::NoRunner => "this conversation has no runner",
            SkillFailure::RunnerOffline => "the runner is offline",
            SkillFailure::RunnerUnsupported => "the runner can't read project files",
            SkillFailure::Timeout => "the runner didn't answer in time",
            SkillFailure::Busy => "the runner is busy",
            SkillFailure::RunnerChanged => "this conversation's runner changed",
            SkillFailure::FolderUnreadable => "the runner couldn't read the folder",
            SkillFailure::Unreadable => "the runner couldn't read it",
            SkillFailure::Internal => "Metro couldn't read this conversation's skills",
        }
    }

    fn of(u: Unavailable) -> Self {
        match u {
            Unavailable::NoRunner => SkillFailure::NoRunner,
            Unavailable::RunnerOffline => SkillFailure::RunnerOffline,
            Unavailable::RunnerUnsupported => SkillFailure::RunnerUnsupported,
            Unavailable::Timeout => SkillFailure::Timeout,
            Unavailable::Error => SkillFailure::FolderUnreadable,
        }
    }
}

/// Whether `skill` is enabled for `scope` right now (its runner's report and
/// the owner's switches; a project skill from its folder).
pub async fn enabled(state: &AppState, scope: &str, skill: &SkillRef) -> Result<(), SkillFailure> {
    match skill.source {
        Source::Runner => {
            let s = scope.to_owned();
            let caps = state
                .db
                .call(move |db| crate::runner_caps::run_caps_in(&db.lock(), &s))
                .await
                .map_err(|e| {
                    tracing::error!(error = %format!("{e:#}"), "reading runner skills");
                    SkillFailure::Internal
                })?;
            if caps.skills.iter().any(|s| s.name == skill.name) {
                Ok(())
            } else {
                Err(SkillFailure::TurnedOff)
            }
        }
        Source::Project => {
            let p = for_run(state, scope).await;
            if p.skills.iter().any(|s| s.name == skill.name) {
                return Ok(());
            }
            Err(p
                .unavailable
                .map_or(SkillFailure::TurnedOff, SkillFailure::of))
        }
    }
}

/// The invoked skill's SKILL.md, read through `skill.read` on the scope's
/// own runner within [`FETCH_BOUND`], after checking it is still enabled
/// and the runner is there. `max`: the most bytes kept.
pub async fn load_skill(
    state: &AppState,
    scope: &str,
    skill: &SkillRef,
    max: usize,
) -> Result<String, SkillFailure> {
    // No runner, or an offline one: said at once, not after a wait.
    let s = scope.to_owned();
    let key = match state
        .db
        .call(move |db| Ok(crate::scope::assignment_in(&db.lock(), &s)?))
        .await
    {
        Ok(Some((key, _))) => key,
        Ok(None) => return Err(SkillFailure::NoRunner),
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "reading a scope's runner for a skill");
            return Err(SkillFailure::Internal);
        }
    };
    if !crate::updates::last_seen(state, &key).is_some_and(|(_, online)| online) {
        return Err(SkillFailure::RunnerOffline);
    }
    enabled(state, scope, skill).await?;
    let args = match skill.source {
        Source::Runner => json!({"name": skill.name}),
        Source::Project => json!({"name": skill.name, "source": wire::SOURCE_PROJECT}),
    };
    let job = crate::tools::queue_job(state, scope, "skill.read", args, None, None);
    match tokio::time::timeout(FETCH_BOUND, job).await {
        Err(_) => Err(SkillFailure::Timeout),
        Ok(Err(e)) => Err(match e {
            crate::jobs::JobError::QueueFull => SkillFailure::Busy,
            crate::jobs::JobError::NotClaimed | crate::jobs::JobError::TimedOut => {
                SkillFailure::Timeout
            }
            crate::jobs::JobError::CredentialChanged => SkillFailure::RunnerChanged,
        }),
        Ok(Ok(o)) if !o.ok => {
            // The runner's own words (which can carry OS error text) stay
            // in the server log; the conversation gets the fixed reason.
            tracing::warn!(
                skill = %skill.name,
                source = skill.source.as_str(),
                output = %metro_runner_ext::clip(&o.output, 300),
                "a runner couldn't read an invoked skill"
            );
            Err(SkillFailure::Unreadable)
        }
        Ok(Ok(o)) => Ok(crate::tools::truncate(&o.output, max)),
    }
}

// ---- views ----

/// The command the composer shows for a skill, if it has one: a built-in's
/// name, or a project skill a runner skill shares its name with, has none
/// (only `/skill [project:]name`).
pub fn command_for(name: &str, source: Source, runner_names: &BTreeSet<&str>) -> Option<String> {
    if BUILT_IN_COMMANDS.contains(&name) {
        return None;
    }
    if source == Source::Project && runner_names.contains(name) {
        return None;
    }
    Some(name.to_owned())
}

/// The composer's list: enabled skills of both kinds.
pub(crate) fn listing(runner: &[Skill], project: &Project) -> Value {
    let names: BTreeSet<&str> = runner.iter().map(|s| s.name.as_str()).collect();
    let entry = |s: &Skill, source: Source| {
        json!({
            "name": s.name,
            "description": s.description,
            "source": source,
            "command": command_for(&s.name, source, &names),
        })
    };
    let skills: Vec<Value> = runner
        .iter()
        .map(|s| entry(s, Source::Runner))
        .chain(project.skills.iter().map(|s| entry(s, Source::Project)))
        .collect();
    json!({
        "skills": skills,
        "project": {
            "available": project.unavailable.is_none(),
            "reason": project.unavailable.map(Unavailable::code),
        },
    })
}

/// The capabilities view's `project` part.
pub(crate) fn view(fetched: &Fetched, toggles: &Toggles) -> Value {
    let (instructions, skills, skipped) = match fetched {
        Ok(c) => (
            c.instructions
                .as_ref()
                .map(|i| json!({"file": i.file, "bytes": i.bytes, "truncated": i.truncated})),
            c.skills
                .iter()
                .map(|s| {
                    json!({
                        "name": s.name,
                        "description": s.description,
                        "enabled": !toggles.off_skills.contains(&s.name),
                    })
                })
                .collect::<Vec<_>>(),
            c.skipped
                .iter()
                .map(|s| json!({"name": s.name, "reason": s.reason}))
                .collect::<Vec<_>>(),
        ),
        Err(_) => (None, Vec::new(), Vec::new()),
    };
    json!({
        "instructions_enabled": !toggles.instructions_off,
        "available": fetched.is_ok(),
        "reason": fetched.as_ref().err().map(|u| u.code()),
        "instructions": instructions,
        "skills": skills,
        "skipped": skipped,
    })
}

/// The `project` part for `scope`, fetching within the bound.
pub(crate) async fn view_for(state: &AppState, scope: &str) -> ApiResult<Value> {
    let fetched = context(state, scope).await;
    let s = scope.to_owned();
    let toggles = db(state, move |db| Ok(toggles_in(&db.lock(), &s)?)).await?;
    Ok(view(&fetched, &toggles))
}

// ---- HTTP ----

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/spaces/{sid}/skills", get(space_skills))
        .route("/v1/chat/skills", get(chat_skills))
}

async fn runner_skills(state: &AppState, scope: &str) -> ApiResult<Vec<Skill>> {
    let s = scope.to_owned();
    Ok(db(state, move |db| {
        crate::runner_caps::run_caps_in(&db.lock(), &s)
    })
    .await?
    .skills)
}

/// `GET /v1/spaces/{sid}/skills` (members): the skills a message can invoke.
async fn space_skills(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
) -> ApiResult<Json<Value>> {
    let space = member_of(&state, &sid, &who).await?;
    let project = for_run(&state, &space.id).await;
    let runner = runner_skills(&state, &space.id).await?;
    // Still a member after the wait.
    member_of(&state, &space.id, &who).await?;
    Ok(Json(listing(&runner, &project)))
}

/// `GET /v1/chat/skills` (the Chat's owner).
async fn chat_skills(State(state): State<AppState>, who: Human) -> ApiResult<Json<Value>> {
    let uid = who.id.clone();
    let scope = db(&state, move |db| {
        Ok(crate::scope::chat_scope_of_user_in(&db.lock(), &uid)?.map(|c| c.scope_id))
    })
    .await?;
    let Some(scope) = scope else {
        return Ok(Json(listing(
            &[],
            &Project {
                unavailable: Some(Unavailable::NoRunner),
                ..Default::default()
            },
        )));
    };
    let project = for_run(&state, &scope).await;
    let runner = runner_skills(&state, &scope).await?;
    Ok(Json(listing(&runner, &project)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Context {
        Context {
            instructions: Some(Instructions {
                file: "AGENTS.md".into(),
                text: "Use tabs.".into(),
                bytes: 9,
                truncated: false,
            }),
            skills: vec![
                Skill {
                    name: "review".into(),
                    description: "Review a change.".into(),
                },
                Skill {
                    name: "clear".into(),
                    description: "Clears.".into(),
                },
            ],
            skipped: vec![],
        }
    }

    #[test]
    fn switches_take_instructions_and_skills_away() {
        let fetched: Fetched = Ok(Arc::new(ctx()));
        let on = combine(&fetched, &Toggles::default());
        assert!(on.instructions.is_some() && on.skills.len() == 2);
        let off = combine(
            &fetched,
            &Toggles {
                instructions_off: true,
                off_skills: ["review".to_owned()].into(),
            },
        );
        assert!(off.instructions.is_none());
        assert_eq!(off.skills.len(), 1);
        let none = combine(&Err(Unavailable::RunnerOffline), &Toggles::default());
        assert_eq!(none.unavailable, Some(Unavailable::RunnerOffline));
        assert!(none.skills.is_empty() && none.instructions.is_none());
    }

    #[test]
    fn commands_avoid_built_ins_and_runner_skills_win_slash_names() {
        let runner = vec![Skill {
            name: "review".into(),
            description: "Runner review.".into(),
        }];
        let project = combine(&Ok(Arc::new(ctx())), &Toggles::default());
        let v = listing(&runner, &project);
        let skills = v["skills"].as_array().unwrap();
        assert_eq!(skills.len(), 3);
        assert_eq!(
            skills[0],
            json!({"name": "review", "description": "Runner review.", "source": "runner", "command": "review"})
        );
        assert_eq!(skills[1]["source"], "project");
        assert_eq!(
            skills[1]["command"],
            Value::Null,
            "the runner skill has /review"
        );
        assert_eq!(skills[2]["name"], "clear");
        assert_eq!(skills[2]["command"], Value::Null, "/clear is Metro's");
        assert_eq!(v["project"], json!({"available": true, "reason": null}));
    }

    #[test]
    fn the_view_shows_metadata_never_text() {
        let fetched: Fetched = Ok(Arc::new(ctx()));
        let v = view(
            &fetched,
            &Toggles {
                instructions_off: false,
                off_skills: ["review".to_owned()].into(),
            },
        );
        assert!(!v.to_string().contains("Use tabs"), "{v}");
        assert_eq!(
            v["instructions"],
            json!({"file": "AGENTS.md", "bytes": 9, "truncated": false})
        );
        assert_eq!(v["skills"][0]["enabled"], false);
        let v = view(&Err(Unavailable::Timeout), &Toggles::default());
        assert_eq!(v["available"], false);
        assert_eq!(v["reason"], "timeout");
    }

    #[test]
    fn skill_refs_default_to_the_runner() {
        let r: SkillRef = serde_json::from_value(json!({"name": "pdf"})).unwrap();
        assert_eq!(r.source, Source::Runner);
        let r: SkillRef =
            serde_json::from_value(json!({"name": "pdf", "source": "project"})).unwrap();
        assert_eq!(r.source, Source::Project);
        assert!(serde_json::from_value::<SkillRef>(json!({"name": "a", "source": "x"})).is_err());
        assert!(
            SkillRef {
                name: "../x".into(),
                source: Source::Runner
            }
            .check()
            .is_err()
        );
    }

    #[test]
    fn toggles_are_kept_by_name_and_go_with_the_space() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let sid = db.create_space("alice", "P", 2).unwrap().id;
        let conn = db.lock();
        let changes = Changes {
            project_instructions: Some(false),
            project_skills: [("review".to_owned(), false)].into(),
        };
        assert!(apply_in(&conn, "space", &sid, &changes).unwrap());
        let t = toggles_in(&conn, &sid).unwrap();
        assert!(t.instructions_off && t.off_skills.contains("review"));
        let back = Changes {
            project_instructions: Some(true),
            project_skills: BTreeMap::new(),
        };
        assert!(apply_in(&conn, "space", &sid, &back).unwrap());
        assert!(!toggles_in(&conn, &sid).unwrap().instructions_off);
        space_deleted(&conn, &sid).unwrap();
        assert_eq!(toggles_in(&conn, &sid).unwrap(), Toggles::default());
    }

    #[test]
    fn skill_failures_are_fixed_texts() {
        use SkillFailure::*;
        for (f, text) in [
            (TurnedOff, "it was turned off or is no longer there"),
            (NoRunner, "this conversation has no runner"),
            (RunnerOffline, "the runner is offline"),
            (RunnerUnsupported, "the runner can't read project files"),
            (Timeout, "the runner didn't answer in time"),
            (Busy, "the runner is busy"),
            (RunnerChanged, "this conversation's runner changed"),
            (FolderUnreadable, "the runner couldn't read the folder"),
            (Unreadable, "the runner couldn't read it"),
            (Internal, "Metro couldn't read this conversation's skills"),
        ] {
            assert_eq!(f.text(), text);
        }
        assert_eq!(SkillFailure::of(Unavailable::RunnerOffline), RunnerOffline);
        assert_eq!(SkillFailure::of(Unavailable::Error), FolderUnreadable);
    }
}
