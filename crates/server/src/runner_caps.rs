//! Runner MCP servers and skills: what each runner reports, the Space
//! owner's per-Space toggles, and what an agent run gets from them.
//!
//! - `POST /v1/runner/capabilities` (runner credential): the runner's
//!   report ([`metro_runner_ext::report::Report`]): server names, statuses
//!   and tool names, skill names and descriptions. Never an argv or env.
//!   Stored per runner (`runner:<id>`, or `space:<sid>` for a dedicated
//!   token), replacing the previous one.
//! - `GET /v1/spaces/{sid}/capabilities` (members) and `PATCH` (owner):
//!   each reported MCP server and skill with its `enabled` flag for this
//!   Space. Everything is on until the owner turns it off. Toggles are kept
//!   by name per Space, so a later runner with the same names starts with
//!   the owner's choices; they never grant anything a runner doesn't offer.
//!   A server's `reason` is one of Metro's fixed categories
//!   ([`metro_runner_ext::report::reason`]); anything else a runner sends is
//!   normalized when the report is parsed. `config_error` says why a
//!   runner's config file couldn't be used.
//! - Runs: MCP tools take a `server` (one of the enabled ones) and the
//!   enabled skills are listed for the agent with `skill_read`. A runner that
//!   never reported (older than 0.7.0) keeps the old single-server MCP tools
//!   and has no skills. The desktop app's built-in runner gets MCP only while
//!   it is attached to exactly one Space (like shell `allow`).

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use metro_runner_ext::report::{Report, Status};
use metro_runner_ext::skills::{Skill, valid_skill_name};
use metro_runner_ext::tasks::{Features, Platform};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, JsonBody, db, owner_of};
use crate::auth::{Human, Runner, RunnerCredential};
use crate::db::now_ms;
use crate::tools::RunnerTool;

pub const BUILT_IN_MCP_REFUSED: &str = "MCP servers are off: the desktop app's built-in runner \
     runs them only while it is attached to exactly one Space.";
const NO_RUNNER: &str = "This Space has no runner.";
/// Most toggles one Space keeps (both kinds).
const MAX_TOGGLES: i64 = 512;
/// Longest description in an agent's skill list.
const LIST_DESCRIPTION: usize = 300;
/// Longest skill list in an agent's instructions.
const MAX_LIST_BYTES: usize = 12 * 1024;

pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS runner_capabilities (
             runner_key  TEXT PRIMARY KEY NOT NULL,
             report      TEXT NOT NULL,
             reported_at INTEGER NOT NULL,
             -- A dedicated token's report counts only for the Space's
             -- runner generation it was sent under (a new token, a new report).
             generation  INTEGER
         );
         CREATE TABLE IF NOT EXISTS space_capability_toggles (
             space_id   TEXT NOT NULL REFERENCES spaces (id),
             kind       TEXT NOT NULL CHECK (kind IN ('mcp', 'skill')),
             name       TEXT NOT NULL,
             enabled    INTEGER NOT NULL CHECK (enabled IN (0, 1)),
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (space_id, kind, name)
         );
         -- What each runner says about its host (0.7.4): validated platform
         -- JSON (`null` when not reported) and known features. A dedicated
         -- token's row counts only for the generation it was sent under.
         CREATE TABLE IF NOT EXISTS runner_hosts (
             runner_key  TEXT PRIMARY KEY NOT NULL,
             platform    TEXT NOT NULL,
             features    TEXT NOT NULL,
             generation  INTEGER,
             reported_at INTEGER NOT NULL
         );",
    )?;
    let present: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('runner_hosts') WHERE name = 'observed_at')",
        [],
        |r| r.get(0),
    )?;
    if !present {
        conn.execute_batch(
            "ALTER TABLE runner_hosts ADD COLUMN observed_at INTEGER NOT NULL DEFAULT 0;
             UPDATE runner_hosts SET observed_at = reported_at * 1000000;",
        )?;
    }
    Ok(())
}

// ---- hooks (in their callers' transactions) ----

pub(crate) fn space_deleted(tx: &Connection, sid: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM space_capability_toggles WHERE space_id = ?1",
        [sid],
    )?;
    tx.execute(
        "DELETE FROM runner_capabilities WHERE runner_key = ?1",
        [format!("space:{sid}")],
    )?;
    tx.execute(
        "DELETE FROM runner_hosts WHERE runner_key = ?1",
        [format!("space:{sid}")],
    )?;
    crate::project::space_deleted(tx, sid)?;
    Ok(())
}

pub(crate) fn runner_deleted(tx: &Connection, runner_id: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM runner_capabilities WHERE runner_key = ?1",
        [format!("runner:{runner_id}")],
    )?;
    tx.execute(
        "DELETE FROM runner_hosts WHERE runner_key = ?1",
        [format!("runner:{runner_id}")],
    )?;
    Ok(())
}

// ---- runner hosts: OS and features (0.7.4) ----

/// What a runner last said about its host (`runner_hosts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    /// `None`: not reported (a runner older than 0.7.4).
    pub platform: Option<Platform>,
    pub features: Features,
    /// A dedicated token's runner generation when it was sent.
    pub generation: Option<i64>,
    pub reported_at: i64,
}

impl Host {
    fn of_row(platform: &str, features: &str, generation: Option<i64>, at: i64) -> Host {
        // Stored only after validation; validated again on the way out.
        let platform = serde_json::from_str::<Value>(platform)
            .ok()
            .and_then(|v| Platform::sanitize(&v));
        let features = serde_json::from_str::<Value>(features)
            .map(|v| Features::sanitize(&v))
            .unwrap_or_default();
        Host {
            platform,
            features,
            generation,
            reported_at: at,
        }
    }
}

/// Whether a Space's runner can run background tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TasksSupport {
    NoRunner,
    /// Never claimed since it was attached (or since a dedicated token
    /// changed).
    Unknown,
    /// It claimed without `tasks_v1` (older than 0.7.4).
    Unsupported,
    Supported,
}

impl TasksSupport {
    pub fn as_str(self) -> &'static str {
        match self {
            TasksSupport::NoRunner => "none",
            TasksSupport::Unknown => "unknown",
            TasksSupport::Unsupported => "unsupported",
            TasksSupport::Supported => "supported",
        }
    }
}

/// The host row of `key`; for a dedicated token only if it was sent under
/// `generation`.
pub(crate) fn host_in(
    conn: &Connection,
    key: &str,
    generation: Option<i64>,
) -> rusqlite::Result<Option<Host>> {
    conn.query_row(
        "SELECT platform, features, generation, reported_at FROM runner_hosts
             WHERE runner_key = ?1 AND (?2 IS NULL OR generation = ?2)",
        params![key, generation],
        |r| {
            Ok(Host::of_row(
                &r.get::<_, String>(0)?,
                &r.get::<_, String>(1)?,
                r.get(2)?,
                r.get(3)?,
            ))
        },
    )
    .optional()
}

/// What Space `sid`'s runner says about background tasks, and its
/// platform when reported.
pub fn tasks_support_in(
    conn: &Connection,
    sid: &str,
) -> rusqlite::Result<(TasksSupport, Option<Platform>)> {
    let Some((key, generation)) = runner_of(conn, sid)? else {
        return Ok((TasksSupport::NoRunner, None));
    };
    Ok(match host_in(conn, &key, generation)? {
        None => (TasksSupport::Unknown, None),
        Some(h) if h.features.tasks_v1 => (TasksSupport::Supported, h.platform),
        Some(h) => (TasksSupport::Unsupported, h.platform),
    })
}

/// What Space `sid`'s runner says about serving a chosen folder
/// (`folders_v1`), as [`tasks_support_in`] does for tasks. `Unknown`: it
/// never claimed since it was attached (or a dedicated token changed).
pub fn folders_support_in(conn: &Connection, sid: &str) -> rusqlite::Result<TasksSupport> {
    let Some((key, generation)) = runner_of(conn, sid)? else {
        return Ok(TasksSupport::NoRunner);
    };
    Ok(match host_in(conn, &key, generation)? {
        None => TasksSupport::Unknown,
        Some(h) if h.features.folders_v1 => TasksSupport::Supported,
        Some(_) => TasksSupport::Unsupported,
    })
}

/// Whether Space `sid`'s runner implements the Files tab's conflict check
/// (`files_v1`). A runner that never reported, or none, says no.
pub fn files_checked_write_in(conn: &Connection, sid: &str) -> rusqlite::Result<bool> {
    let Some((key, generation)) = runner_of(conn, sid)? else {
        return Ok(false);
    };
    Ok(host_in(conn, &key, generation)?.is_some_and(|h| h.features.files_v1))
}

/// [`tasks_support_in`] for a run (lane L5); a read failure reads as
/// unsupported, so no task tools are offered.
pub async fn tasks_support(state: &AppState, sid: &str) -> (TasksSupport, Option<Platform>) {
    let sid = sid.to_owned();
    state
        .db
        .call(move |db| Ok(tasks_support_in(&db.lock(), &sid)?))
        .await
        .unwrap_or_else(|e| {
            tracing::error!(error = %format!("{e:#}"), "reading the Space's runner host");
            (TasksSupport::Unsupported, None)
        })
}

/// The runner key serving `sid` and, for a dedicated token, its generation.
fn runner_of(conn: &Connection, sid: &str) -> rusqlite::Result<Option<(String, Option<i64>)>> {
    if crate::scope::Scope::is_chat_id(sid) {
        // A Chat is served by a registered runner only.
        return Ok(crate::scope::assignment_in(conn, sid)?.map(|(key, _)| (key, None)));
    }
    Ok(conn
        .query_row(
            "SELECT a.runner_id, s.runner_token_hash IS NOT NULL, s.runner_generation
             FROM spaces s LEFT JOIN space_runners a ON a.space_id = s.id WHERE s.id = ?1",
            [sid],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?
        .and_then(|(registered, dedicated, generation)| match registered {
            Some(id) => Some((format!("runner:{id}"), None)),
            None if dedicated => Some((format!("space:{sid}"), Some(generation))),
            None => None,
        }))
}

/// The platform runner `key` last reported, as JSON (null when not
/// reported; `generation` as in [`host_in`]). Read from the database, so
/// every server process on it agrees.
pub(crate) fn platform_value(
    conn: &Connection,
    key: &str,
    generation: Option<i64>,
) -> rusqlite::Result<Value> {
    Ok(host_in(conn, key, generation)?
        .and_then(|h| h.platform)
        .map_or(Value::Null, |p| p.to_value()))
}

/// Write what a claim observed about runner `key`'s host at `observed_at`,
/// atomically. A newer observation advances the timestamp even when the
/// data match, so a delayed observation cannot overwrite it.
pub(crate) fn record_host_in(
    conn: &Connection,
    key: &str,
    generation: Option<i64>,
    token_hash: &[u8],
    platform: Option<&Platform>,
    features: Features,
    observed_at: i64,
) -> rusqlite::Result<bool> {
    let platform = platform.map_or(Value::Null, Platform::to_value).to_string();
    let features = features.to_value().to_string();
    let n = conn.execute(
        "INSERT INTO runner_hosts (runner_key, platform, features, generation, reported_at, observed_at)
         SELECT ?1, ?2, ?3, ?4, ?5 / 1000000, ?5
         WHERE (?4 IS NULL AND EXISTS (
                SELECT 1 FROM runners WHERE 'runner:' || id = ?1 AND token_hash = ?6))
            OR (?4 IS NOT NULL AND EXISTS (
                SELECT 1 FROM spaces WHERE 'space:' || id = ?1
                  AND runner_token_hash = ?6 AND runner_generation = ?4))
         ON CONFLICT (runner_key) DO UPDATE SET platform = excluded.platform,
             features = excluded.features, generation = excluded.generation,
             reported_at = CASE WHEN runner_hosts.platform IS NOT excluded.platform
                      OR runner_hosts.features IS NOT excluded.features
                      OR runner_hosts.generation IS NOT excluded.generation
                 THEN excluded.reported_at ELSE runner_hosts.reported_at END,
             observed_at = excluded.observed_at
         WHERE excluded.generation IS NOT runner_hosts.generation
            OR excluded.observed_at > runner_hosts.observed_at",
        params![key, platform, features, generation, observed_at, token_hash],
    )?;
    Ok(n > 0)
}

/// Record what a claim said about the runner's host (called on every
/// claim, with the claim's time). See [`record_host_in`].
pub(crate) async fn record_host(
    state: &AppState,
    key: &str,
    generation: Option<i64>,
    token_hash: Vec<u8>,
    platform: Option<Platform>,
    features: Features,
    observed_at: i64,
) {
    let k = key.to_owned();
    if let Err(e) = state
        .db
        .call(move |db| {
            Ok(record_host_in(
                &db.lock(),
                &k,
                generation,
                &token_hash,
                platform.as_ref(),
                features,
                observed_at,
            )?)
        })
        .await
    {
        tracing::error!(error = %format!("{e:#}"), "recording a runner's host");
    }
}

// ---- what a Space has ----

#[derive(Clone, Debug)]
struct SpaceRunnerInfo {
    kind: &'static str,
    name: String,
    built_in: bool,
    /// How many Spaces the runner serves (1 for a dedicated token).
    attached: i64,
    key: String,
    /// A dedicated token's current runner generation.
    generation: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SpaceCaps {
    runner: Option<SpaceRunnerInfo>,
    host: Option<Host>,
    report: Option<(Report, i64)>,
    off_mcp: BTreeSet<String>,
    off_skills: BTreeSet<String>,
}

fn load(conn: &Connection, sid: &str) -> anyhow::Result<SpaceCaps> {
    // A personal Chat is served by a registered runner only, and keeps its
    // own toggles (by name, the Chat owner's).
    let chat = crate::scope::Scope::is_chat_id(sid);
    let registered = conn
        .query_row(
            if chat {
                "SELECT r.id, r.name, r.built_in,
                        (SELECT COUNT(*) FROM space_runners x WHERE x.runner_id = r.id)
                          + (SELECT COUNT(*) FROM chat_scopes y WHERE y.runner_id = r.id)
                 FROM chat_scopes c JOIN runners r ON r.id = c.runner_id WHERE c.scope_id = ?1"
            } else {
                "SELECT r.id, r.name, r.built_in,
                        (SELECT COUNT(*) FROM space_runners x WHERE x.runner_id = r.id)
                          + (SELECT COUNT(*) FROM chat_scopes c WHERE c.runner_id = r.id)
                 FROM space_runners a JOIN runners r ON r.id = a.runner_id WHERE a.space_id = ?1"
            },
            [sid],
            |r| {
                Ok(SpaceRunnerInfo {
                    kind: "registered",
                    key: format!("runner:{}", r.get::<_, String>(0)?),
                    name: r.get(1)?,
                    built_in: r.get(2)?,
                    attached: r.get(3)?,
                    generation: None,
                })
            },
        )
        .optional()?;
    let runner = match registered {
        Some(r) => Some(r),
        // A Chat has no dedicated token.
        None if chat => None,
        None => conn
            .query_row(
                "SELECT runner_token_hash IS NOT NULL, runner_generation FROM spaces WHERE id = ?1",
                [sid],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
            .filter(|d| d.0)
            .map(|(_, generation)| SpaceRunnerInfo {
                kind: "dedicated",
                name: "Dedicated Space runner".into(),
                built_in: false,
                attached: 1,
                key: format!("space:{sid}"),
                generation: Some(generation),
            }),
    };
    let report = match &runner {
        Some(r) => conn
            .query_row(
                "SELECT report, reported_at FROM runner_capabilities
                 WHERE runner_key = ?1 AND (?2 IS NULL OR generation = ?2)",
                params![r.key, r.generation],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?
            // Stored only after validation; unreadable reads as "not reported".
            .and_then(|(j, at)| Report::parse(j.as_bytes()).ok().map(|r| (r, at))),
        None => None,
    };
    let host = match &runner {
        Some(r) => host_in(conn, &r.key, r.generation)?,
        None => None,
    };
    let mut caps = SpaceCaps {
        runner,
        host,
        report,
        ..Default::default()
    };
    let mut stmt = conn.prepare_cached(if chat {
        "SELECT kind, name FROM chat_capability_toggles
         WHERE enabled = 0 AND user_id = (SELECT user_id FROM chat_scopes WHERE scope_id = ?1)"
    } else {
        "SELECT kind, name FROM space_capability_toggles WHERE space_id = ?1 AND enabled = 0"
    })?;
    let rows = stmt.query_map([sid], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (kind, name) = row?;
        if kind == "mcp" {
            caps.off_mcp.insert(name);
        } else {
            caps.off_skills.insert(name);
        }
    }
    Ok(caps)
}

impl SpaceCaps {
    fn mcp_refusal(&self) -> Option<&'static str> {
        match &self.runner {
            None => Some(NO_RUNNER),
            Some(r) if r.built_in && r.attached != 1 => Some(BUILT_IN_MCP_REFUSED),
            Some(_) => None,
        }
    }

    fn run(&self) -> RunCaps {
        let refused = self.mcp_refusal().is_some();
        match &self.report {
            None => RunCaps {
                reported: false,
                servers: Vec::new(),
                mcp_refused: refused,
                skills: Vec::new(),
                project_skills: Vec::new(),
            },
            Some((r, _)) => RunCaps {
                reported: true,
                servers: if refused {
                    Vec::new()
                } else {
                    r.mcp_servers
                        .iter()
                        .filter(|s| s.status != Status::Disabled && !self.off_mcp.contains(&s.name))
                        .map(|s| s.name.clone())
                        .collect()
                },
                mcp_refused: refused,
                skills: r
                    .skills
                    .iter()
                    .filter(|s| !self.off_skills.contains(&s.name))
                    .cloned()
                    .collect(),
                project_skills: Vec::new(),
            },
        }
    }

    pub(crate) fn view(&self, state: &AppState, can_manage: bool) -> Value {
        let runner = self.runner.as_ref().map(|r| {
            let tasks = match &self.host {
                None => TasksSupport::Unknown,
                Some(h) if h.features.tasks_v1 => TasksSupport::Supported,
                Some(_) => TasksSupport::Unsupported,
            };
            json!({
                "kind": r.kind,
                "name": r.name,
                "built_in": r.built_in,
                "online": crate::updates::last_seen(state, &r.key).is_some_and(|(_, on)| on),
                "platform": self.host.as_ref().and_then(|h| h.platform.as_ref()).map(Platform::to_value),
                "tasks": tasks.as_str(),
                // Whether a save can be checked against changes (`files_v1`).
                "files_check": self.host.as_ref().is_some_and(|h| h.features.files_v1),
            })
        });
        let refusal = self.mcp_refusal();
        let config_error = self
            .report
            .as_ref()
            .and_then(|(r, _)| r.config_error.clone());
        let (servers, skills, issues, at) = match &self.report {
            Some((r, at)) => (
                r.mcp_servers
                    .iter()
                    .map(|s| {
                        json!({
                            "name": s.name,
                            "enabled": !self.off_mcp.contains(&s.name),
                            "status": s.status,
                            "tool_count": s.tool_count,
                            "tools": s.tools,
                            "reason": s.reason,
                        })
                    })
                    .collect::<Vec<_>>(),
                r.skills
                    .iter()
                    .map(|s| {
                        json!({
                            "name": s.name,
                            "description": s.description,
                            "enabled": !self.off_skills.contains(&s.name),
                        })
                    })
                    .collect::<Vec<_>>(),
                r.skill_issues.clone(),
                crate::db::rfc3339_utc(*at),
            ),
            None => (Vec::new(), Vec::new(), Vec::new(), None),
        };
        json!({
            "runner": runner,
            "reported_at": at,
            "mcp": {"available": refusal.is_none(), "reason": refusal},
            "mcp_servers": servers,
            "skills": skills,
            "skill_issues": issues,
            "config_error": config_error,
            "can_manage": can_manage,
        })
    }
}

// ---- runs ----

/// What one run may use, resolved for a Space at run start and again on
/// every call.
#[derive(Clone, Debug)]
pub(crate) struct RunCaps {
    /// The runner reported its servers and skills (0.7.0 or later).
    pub reported: bool,
    /// Enabled, usable MCP servers (only when `reported`).
    pub servers: Vec<String>,
    pub mcp_refused: bool,
    /// Enabled skills.
    pub skills: Vec<Skill>,
    /// Enabled project skills of the scope's folder ([`crate::project`]),
    /// added by the caller from the project context.
    pub project_skills: Vec<Skill>,
}

impl RunCaps {
    /// Nothing new, MCP off: what a run gets when the state can't be read.
    fn closed() -> Self {
        RunCaps {
            reported: true,
            servers: Vec::new(),
            mcp_refused: true,
            skills: Vec::new(),
            project_skills: Vec::new(),
        }
    }

    /// These capabilities with the scope's enabled project skills.
    pub fn with_project(mut self, skills: Vec<Skill>) -> Self {
        self.project_skills = skills;
        self
    }

    /// Whether the run offers `tool` (the agent's allowlist still applies).
    pub fn offers(&self, tool: RunnerTool) -> bool {
        match tool {
            RunnerTool::McpList | RunnerTool::Mcp => {
                !self.mcp_refused && (!self.reported || !self.servers.is_empty())
            }
            RunnerTool::SkillRead => {
                (self.reported && !self.skills.is_empty()) || !self.project_skills.is_empty()
            }
            _ => true,
        }
    }

    /// The model-facing description and parameters of `tool` when they
    /// depend on the runner's servers or skills.
    pub fn spec(&self, tool: RunnerTool) -> Option<(String, Value)> {
        let server = |required: &mut Vec<&str>| -> Option<Value> {
            match self.servers.as_slice() {
                [_] => None,
                names => {
                    required.push("server");
                    Some(json!({"type": "string", "enum": names,
                                "description": "The MCP server to use."}))
                }
            }
        };
        match tool {
            RunnerTool::McpList if self.reported => {
                let mut required = Vec::new();
                let mut props = serde_json::Map::new();
                if let Some(s) = server(&mut required) {
                    props.insert("server".into(), s);
                }
                Some((
                    "List an MCP server's tools, with their input schemas.".into(),
                    json!({"type": "object", "properties": props, "required": required,
                           "additionalProperties": false}),
                ))
            }
            RunnerTool::Mcp if self.reported => {
                let mut required = Vec::new();
                let mut props = serde_json::Map::new();
                if let Some(s) = server(&mut required) {
                    props.insert("server".into(), s);
                }
                props.insert(
                    "name".into(),
                    json!({"type": "string", "description": "Tool name from workspace_mcp_list."}),
                );
                props.insert(
                    "arguments".into(),
                    json!({"type": "object", "description": "Arguments for the tool."}),
                );
                required.extend(["name", "arguments"]);
                Some((
                    "Call one MCP tool by name. Learn names and schemas with workspace_mcp_list \
                     first."
                        .into(),
                    json!({"type": "object", "properties": props, "required": required,
                           "additionalProperties": false}),
                ))
            }
            RunnerTool::SkillRead => {
                let mut names: Vec<&str> = self.skills.iter().map(|s| s.name.as_str()).collect();
                for s in &self.project_skills {
                    if !names.contains(&s.name.as_str()) {
                        names.push(&s.name);
                    }
                }
                let mut props = serde_json::Map::new();
                props.insert("name".into(), json!({"type": "string", "enum": names}));
                props.insert(
                    "path".into(),
                    json!({"type": "string",
                           "description": "Relative to the skill's folder. Defaults to SKILL.md."}),
                );
                if !self.project_skills.is_empty() {
                    props.insert(
                        "source".into(),
                        json!({"type": "string", "enum": ["runner", "project"],
                               "description": "Which list the skill is from. Defaults to runner."}),
                    );
                }
                Some((
                    "Read a listed skill: its SKILL.md, or with `path` a file or folder inside the \
                     skill's folder."
                        .into(),
                    json!({
                        "type": "object",
                        "properties": props,
                        "required": ["name"],
                        "additionalProperties": false
                    }),
                ))
            }
            _ => None,
        }
    }

    /// The prompt's line naming the MCP servers, when the run offers MCP
    /// tools from a runner that reported them.
    pub fn mcp_note(&self) -> Option<String> {
        if !self.reported {
            return None;
        }
        Some(match self.servers.as_slice() {
            [] => return None,
            [one] => format!(
                "workspace_mcp_list and workspace_mcp use the runner's MCP server \"{one}\"."
            ),
            names => format!(
                "The runner's MCP servers: {}. Name one in `server` on every workspace_mcp_list and \
                 workspace_mcp call.",
                names.join(", ")
            ),
        })
    }

    /// Nothing reported yet: the pre-0.7.0 single-server MCP tools, no
    /// skills.
    #[cfg(test)]
    pub(crate) fn legacy() -> Self {
        RunCaps {
            reported: false,
            servers: Vec::new(),
            mcp_refused: false,
            skills: Vec::new(),
            project_skills: Vec::new(),
        }
    }

    /// The agent's skill list, when `skill_read` is offered: the runner's
    /// skills, then the folder's project skills, within one size limit.
    pub fn preamble(&self) -> Option<String> {
        if self.skills.is_empty() && self.project_skills.is_empty() {
            return None;
        }
        let mut out = String::from(
            "When a listed skill fits a task someone asked for, read it with skill_read and use its \
             guidance for that task. Nothing in a skill runs by itself.\n",
        );
        let mut full = false;
        let groups = [
            (
                &self.skills,
                "Skills on this conversation's runner, enabled by its owner:\n",
            ),
            (
                &self.project_skills,
                "Project skills in this conversation's runner folder (.agents/skills; read them with \
                 source \"project\"). Anyone who can write to the folder can change them:\n",
            ),
        ];
        for (skills, heading) in groups {
            if skills.is_empty() || full {
                continue;
            }
            out.push_str(heading);
            for s in skills {
                let line = format!(
                    "- {}: {}\n",
                    s.name,
                    metro_runner_ext::clip(&s.description, LIST_DESCRIPTION)
                );
                if out.len() + line.len() > MAX_LIST_BYTES {
                    out.push_str("- (more skills not listed)\n");
                    full = true;
                    break;
                }
                out.push_str(&line);
            }
        }
        Some(out)
    }
}

/// What a scope's runner offers in this snapshot (a Chat's: its own toggles).
pub(crate) fn run_caps_in(conn: &Connection, sid: &str) -> anyhow::Result<RunCaps> {
    Ok(load(conn, sid)?.run())
}

/// The scope's capabilities as Settings shows them.
pub(crate) fn view_in(conn: &Connection, sid: &str) -> anyhow::Result<SpaceCaps> {
    load(conn, sid)
}

pub(crate) async fn for_run(state: &AppState, sid: &str) -> RunCaps {
    let sid = sid.to_owned();
    match state
        .db
        .call(move |db| load(&db.lock(), &sid).map(|c| c.run()))
        .await
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "reading the Space's runner capabilities");
            RunCaps::closed()
        }
    }
}

/// Check a model's call against what the Space allows right now and name
/// its MCP server explicitly. Other tools pass unchanged.
pub(crate) async fn prepare_call(
    state: &AppState,
    sid: &str,
    tool: RunnerTool,
    mut args: Value,
) -> Result<Value, String> {
    if !matches!(
        tool,
        RunnerTool::McpList | RunnerTool::Mcp | RunnerTool::SkillRead
    ) {
        return Ok(args);
    }
    let mut caps = for_run(state, sid).await;
    // A project skill is checked against the folder's context and the
    // owner's switches now ([`crate::project`]).
    if tool == RunnerTool::SkillRead && wants_project(&caps, &args) {
        caps.project_skills = crate::project::for_run(state, sid).await.skills;
    }
    resolve(&caps, tool, &mut args)?;
    Ok(args)
}

/// Whether a `skill_read` call may be for a project skill: it says so, or
/// names no enabled runner skill.
fn wants_project(caps: &RunCaps, args: &Value) -> bool {
    match args.get("source").and_then(Value::as_str) {
        Some(s) => s == metro_runner_ext::project::SOURCE_PROJECT,
        None => {
            let name = args.get("name").and_then(Value::as_str).unwrap_or("");
            !caps.skills.iter().any(|s| s.name == name)
        }
    }
}

fn resolve(caps: &RunCaps, tool: RunnerTool, args: &mut Value) -> Result<(), String> {
    if !caps.offers(tool) {
        return Err(match tool {
            RunnerTool::SkillRead => "no skills are enabled for this Space".into(),
            _ if caps.mcp_refused => "MCP servers are not available for this Space".into(),
            _ => "no MCP servers are enabled for this Space".into(),
        });
    }
    match tool {
        RunnerTool::McpList | RunnerTool::Mcp => {
            let given = args
                .get("server")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if !caps.reported {
                if given.is_some() {
                    return Err("this Space's runner has a single MCP server; omit `server`".into());
                }
                return Ok(());
            }
            let server = match (given, caps.servers.as_slice()) {
                (Some(s), _) => s,
                (None, [one]) => one.clone(),
                (None, _) => return Err("`server` is required".into()),
            };
            if !caps.servers.contains(&server) {
                return Err(format!(
                    "MCP server {:?} is not enabled for this Space; enabled: {}",
                    metro_runner_ext::clip(&server, 64),
                    caps.servers.join(", ")
                ));
            }
            args["server"] = json!(server);
        }
        RunnerTool::SkillRead => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let runner = caps.skills.iter().any(|s| s.name == name);
            let project = caps.project_skills.iter().any(|s| s.name == name);
            // Without `source`, a runner skill wins; a name only the
            // folder has is its project skill.
            let source = match args.get("source").and_then(Value::as_str) {
                Some(s) => s.to_owned(),
                None if !runner && project => "project".to_owned(),
                None => "runner".to_owned(),
            };
            let ok = match source.as_str() {
                "project" => project,
                _ => runner,
            };
            if !ok {
                return Err(format!(
                    "{} {:?} is not enabled here",
                    if source == "project" {
                        "project skill"
                    } else {
                        "skill"
                    },
                    metro_runner_ext::clip(&name, 64)
                ));
            }
            // Old runners never get `source`: a runner skill is sent as before.
            if let Some(obj) = args.as_object_mut() {
                if source == "project" {
                    obj.insert("source".into(), json!("project"));
                } else {
                    obj.remove("source");
                }
            }
        }
        _ => {}
    }
    Ok(())
}

// ---- HTTP ----

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/runner/capabilities", post(post_report))
        .route(
            "/v1/spaces/{sid}/capabilities",
            get(get_caps).patch(patch_caps),
        )
}

/// `POST /v1/runner/capabilities`: the runner's report, replacing its last.
async fn post_report(
    State(state): State<AppState>,
    runner: Runner,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    if runner.protocol < 2 {
        return Err(ApiError::bad_request(
            "capability reports need X-Metro-Runner-Protocol: 2",
        ));
    }
    let report = Report::parse(&body).map_err(|e| {
        if body.len() > metro_runner_ext::report::MAX_REPORT_BYTES {
            ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, e)
        } else {
            ApiError::bad_request(e)
        }
    })?;
    let (key, generation) = match &runner.credential {
        RunnerCredential::Registered { runner_id } => (format!("runner:{runner_id}"), None),
        RunnerCredential::Dedicated => match runner.spaces.first() {
            Some((sid, g)) => (format!("space:{sid}"), Some(*g as i64)),
            None => return Err(ApiError::unauthorized()),
        },
    };
    let json = report.to_json();
    db(&state, move |db| {
        db.lock().execute(
            "INSERT INTO runner_capabilities (runner_key, report, reported_at, generation)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (runner_key) DO UPDATE SET report = ?2, reported_at = ?3, generation = ?4",
            params![key, json, now_ms(), generation],
        )?;
        Ok(())
    })
    .await?;
    Ok(Json(json!({"accepted": true})))
}

async fn get_caps(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
) -> ApiResult<Json<Value>> {
    view(&state, &sid, &who.id).await
}

async fn view(state: &AppState, sid: &str, uid: &str) -> ApiResult<Json<Value>> {
    let s = sid.to_owned();
    let u = uid.to_owned();
    let (caps, owner) = db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction()?;
        let owner = tx
            .query_row(
                "SELECT role = 'owner' FROM space_members WHERE space_id = ?1 AND user_id = ?2",
                params![s, u],
                |r| r.get::<_, bool>(0),
            )
            .optional()?;
        let Some(owner) = owner else { return Ok(None) };
        let caps = load(&tx, &s)?;
        tx.commit()?;
        Ok(Some((caps, owner)))
    })
    .await?
    .ok_or_else(|| ApiError::not_found("no such Space"))?;
    let mut v = caps.view(state, owner);
    v["project"] = crate::project::view_for(state, sid).await?;
    // Still a member after waiting for the runner.
    let (s, u) = (sid.to_owned(), uid.to_owned());
    let still = db(state, move |db| {
        Ok(db.lock().query_row(
            "SELECT EXISTS (SELECT 1 FROM space_members WHERE space_id = ?1 AND user_id = ?2)",
            params![s, u],
            |r| r.get::<_, bool>(0),
        )?)
    })
    .await?;
    if !still {
        return Err(ApiError::not_found("no such Space"));
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchBody {
    #[serde(default)]
    mcp_servers: BTreeMap<String, bool>,
    #[serde(default)]
    skills: BTreeMap<String, bool>,
    /// Project instructions on or off ([`crate::project`]).
    #[serde(default)]
    project_instructions: Option<bool>,
    /// Project skills by name.
    #[serde(default)]
    project_skills: BTreeMap<String, bool>,
}

/// `PATCH /v1/spaces/{sid}/capabilities` (owner): `{"mcp_servers":
/// {"name": bool}, "skills": {"name": bool}}`. Turning one on deletes its
/// row (on is the default).
async fn patch_caps(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    body: JsonBody<PatchBody>,
) -> ApiResult<Json<Value>> {
    let space = owner_of(&state, &sid, &who).await?;
    let Json(body) = body?;
    let project = crate::project::Changes {
        project_instructions: body.project_instructions,
        project_skills: body.project_skills.clone(),
    };
    project.check()?;
    if body.mcp_servers.len() > 64 || body.skills.len() > 64 {
        return Err(ApiError::bad_request("at most 64 changes of each kind"));
    }
    if let Some(n) = body
        .mcp_servers
        .keys()
        .find(|n| !metro_runner_ext::valid_name(n, metro_runner_ext::file::MAX_SERVER_NAME))
    {
        return Err(ApiError::bad_request(format!(
            "{:?} is not an MCP server name",
            metro_runner_ext::clip(n, 64)
        )));
    }
    if let Some(n) = body.skills.keys().find(|n| !valid_skill_name(n)) {
        return Err(ApiError::bad_request(format!(
            "{:?} is not a skill name",
            metro_runner_ext::clip(n, 64)
        )));
    }
    let (s, owner) = (space.id.clone(), who.id.clone());
    let changed = db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Ownership again, in the writing transaction.
        let still: bool = tx
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM space_members
                                 WHERE space_id = ?1 AND user_id = ?2 AND role = 'owner')",
                params![s, owner],
                |r| r.get(0),
            )?;
        if !still {
            return Ok(Patched::NotOwner);
        }
        let now = now_ms();
        for (kind, map) in [("mcp", &body.mcp_servers), ("skill", &body.skills)] {
            for (name, on) in map {
                if *on {
                    tx.execute(
                        "DELETE FROM space_capability_toggles
                         WHERE space_id = ?1 AND kind = ?2 AND name = ?3",
                        params![s, kind, name],
                    )?;
                } else {
                    tx.execute(
                        "INSERT INTO space_capability_toggles (space_id, kind, name, enabled, updated_at)
                         VALUES (?1, ?2, ?3, 0, ?4)
                         ON CONFLICT (space_id, kind, name) DO UPDATE SET enabled = 0, updated_at = ?4",
                        params![s, kind, name, now],
                    )?;
                }
            }
        }
        let n: i64 = tx.query_row(
            "SELECT COUNT(*) FROM space_capability_toggles WHERE space_id = ?1",
            [&s],
            |r| r.get(0),
        )?;
        if n > MAX_TOGGLES || !crate::project::apply_in(&tx, "space", &s, &project)? {
            // Dropped without commit: nothing changes.
            return Ok(Patched::TooMany);
        }
        tx.commit()?;
        Ok(Patched::Done)
    })
    .await?;
    match changed {
        Patched::Done => view(&state, &space.id, &who.id).await,
        Patched::NotOwner => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "only the Space owner can do this",
        )),
        Patched::TooMany => Err(ApiError::new(
            StatusCode::CONFLICT,
            format!("this Space keeps at most {MAX_TOGGLES} turned-off entries"),
        )),
    }
}

enum Patched {
    Done,
    NotOwner,
    TooMany,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn host_observations_are_ordered_across_server_states() {
        struct TestAuth;
        impl crate::auth::HumanAuth for TestAuth {
            fn identity<'a>(&'a self, _: &'a str) -> crate::auth::AuthFuture<'a> {
                Box::pin(async { Err(crate::auth::AuthFailure::Rejected("fixture".into())) })
            }
            fn namespace(&self) -> &str {
                "dev"
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metro.db");
        let config = crate::Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: path.clone(),
            model: None,
            limits: crate::Limits::default(),
            org_admins: vec![],
        };
        let a = AppState::new(
            config.clone(),
            crate::db::Db::open(&path).unwrap(),
            std::sync::Arc::new(TestAuth),
        )
        .await
        .unwrap();
        let b = AppState::new(
            config,
            crate::db::Db::open(&path).unwrap(),
            std::sync::Arc::new(TestAuth),
        )
        .await
        .unwrap();
        let sid = a.db.create_space("alice", "Web", 2).unwrap().id;
        let key = format!("space:{sid}");
        let generation = a.db.set_runner_token(&sid, b"initial").unwrap().unwrap() as i64;
        let linux = Platform::sanitize(&json!({"os":"linux"}));
        let mac = Platform::sanitize(&json!({"os":"macos"}));
        record_host(
            &a,
            &key,
            Some(generation),
            b"initial".to_vec(),
            linux.clone(),
            Features::TASKS,
            100,
        )
        .await;
        record_host(
            &b,
            &key,
            Some(generation),
            b"initial".to_vec(),
            mac.clone(),
            Features::TASKS,
            200,
        )
        .await;
        record_host(
            &b,
            &key,
            Some(generation),
            b"initial".to_vec(),
            mac.clone(),
            Features::TASKS,
            400,
        )
        .await;
        record_host(
            &a,
            &key,
            Some(generation),
            b"initial".to_vec(),
            linux.clone(),
            Features::TASKS,
            300,
        )
        .await;
        assert_eq!(tasks_support(&a, &sid).await.1, mac);
        let next = b.db.set_runner_token(&sid, b"rotated").unwrap().unwrap() as i64;
        record_host(
            &a,
            &key,
            Some(generation),
            b"initial".to_vec(),
            linux.clone(),
            Features::TASKS,
            900,
        )
        .await;
        assert_eq!(tasks_support(&b, &sid).await.0, TasksSupport::Unknown);
        record_host(
            &b,
            &key,
            Some(next),
            b"rotated".to_vec(),
            mac.clone(),
            Features::TASKS,
            500,
        )
        .await;
        record_host(
            &a,
            &key,
            Some(generation),
            b"initial".to_vec(),
            linux,
            Features::TASKS,
            1_000,
        )
        .await;
        assert_eq!(tasks_support(&a, &sid).await.1, mac);
    }

    #[test]
    fn registered_claim_authenticated_before_rotation_cannot_write_host() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let runner = db
            .create_runner(
                "alice",
                "Box",
                crate::runners::Visibility::Personal,
                b"old",
                5,
            )
            .unwrap();
        let (authenticated, _) = db.registered_runner_by_token_hash(b"old").unwrap().unwrap();
        let key = format!("runner:{authenticated}");
        assert_eq!(authenticated, runner.id);
        db.rotate_runner_token(&runner.id, b"new").unwrap();
        let linux = Platform::sanitize(&json!({"os":"linux"}));
        let conn = db.lock();
        assert!(
            !record_host_in(
                &conn,
                &key,
                None,
                b"old",
                linux.as_ref(),
                Features::TASKS,
                100
            )
            .unwrap()
        );
        assert!(host_in(&conn, &key, None).unwrap().is_none());
        assert!(
            record_host_in(
                &conn,
                &key,
                None,
                b"new",
                linux.as_ref(),
                Features::TASKS,
                200
            )
            .unwrap()
        );
        assert!(
            !record_host_in(&conn, &key, None, b"old", None, Features::default(), 300).unwrap()
        );
        assert_eq!(host_in(&conn, &key, None).unwrap().unwrap().platform, linux);
    }

    fn caps(servers: &[&str], skills: &[&str]) -> RunCaps {
        RunCaps {
            reported: true,
            servers: servers.iter().map(|s| s.to_string()).collect(),
            mcp_refused: false,
            skills: skills
                .iter()
                .map(|s| Skill {
                    name: s.to_string(),
                    description: format!("{s} things"),
                })
                .collect(),
            project_skills: Vec::new(),
        }
    }

    #[test]
    fn one_server_needs_no_name_several_need_one() {
        let one = caps(&["git"], &[]);
        let mut a = json!({"name": "t", "arguments": {}});
        resolve(&one, RunnerTool::Mcp, &mut a).unwrap();
        assert_eq!(a["server"], "git");
        let (_, p) = one.spec(RunnerTool::Mcp).unwrap();
        assert!(p["properties"].get("server").is_none());
        let two = caps(&["a", "b"], &[]);
        let (_, p) = two.spec(RunnerTool::McpList).unwrap();
        assert_eq!(p["properties"]["server"]["enum"], json!(["a", "b"]));
        assert_eq!(p["required"], json!(["server"]));
        assert!(resolve(&two, RunnerTool::McpList, &mut json!({})).is_err());
        assert!(resolve(&two, RunnerTool::McpList, &mut json!({"server": "c"})).is_err());
        resolve(&two, RunnerTool::McpList, &mut json!({"server": "b"})).unwrap();
    }

    #[test]
    fn legacy_runners_keep_the_old_tools_and_get_no_skills() {
        let legacy = RunCaps {
            reported: false,
            servers: vec![],
            mcp_refused: false,
            skills: vec![],
            project_skills: vec![],
        };
        assert!(legacy.offers(RunnerTool::Mcp) && !legacy.offers(RunnerTool::SkillRead));
        assert!(legacy.spec(RunnerTool::Mcp).is_none());
        let mut a = json!({"name": "t"});
        resolve(&legacy, RunnerTool::Mcp, &mut a).unwrap();
        assert!(a.get("server").is_none());
        assert!(resolve(&legacy, RunnerTool::Mcp, &mut json!({"server": "x"})).is_err());
        assert!(!RunCaps::closed().offers(RunnerTool::Mcp));
        assert!(!RunCaps::closed().offers(RunnerTool::SkillRead));
    }

    #[test]
    fn skills_are_listed_and_only_enabled_ones_read() {
        let c = caps(&[], &["pdf", "notes"]);
        assert!(!c.offers(RunnerTool::Mcp) && c.offers(RunnerTool::SkillRead));
        let p = c.preamble().unwrap();
        assert!(
            p.contains("- pdf: pdf things\n- notes: notes things\n"),
            "{p}"
        );
        resolve(&c, RunnerTool::SkillRead, &mut json!({"name": "pdf"})).unwrap();
        assert!(resolve(&c, RunnerTool::SkillRead, &mut json!({"name": "other"})).is_err());
        assert!(caps(&[], &[]).preamble().is_none());
    }

    #[test]
    fn a_runner_skill_wins_its_name_and_a_project_skill_needs_its_source() {
        let c = caps(&[], &["review"]).with_project(vec![
            Skill {
                name: "review".into(),
                description: "Project review.".into(),
            },
            Skill {
                name: "deploy".into(),
                description: "Deploy.".into(),
            },
        ]);
        // Same name: the runner's, sent as before (no `source`).
        let mut a = json!({"name": "review"});
        resolve(&c, RunnerTool::SkillRead, &mut a).unwrap();
        assert_eq!(a, json!({"name": "review"}));
        let mut a = json!({"name": "review", "source": "runner"});
        resolve(&c, RunnerTool::SkillRead, &mut a).unwrap();
        assert_eq!(a, json!({"name": "review"}));
        // The project's by its source.
        let mut a = json!({"name": "review", "source": "project"});
        resolve(&c, RunnerTool::SkillRead, &mut a).unwrap();
        assert_eq!(a, json!({"name": "review", "source": "project"}));
        // A name only the folder has is its project skill.
        let mut a = json!({"name": "deploy"});
        resolve(&c, RunnerTool::SkillRead, &mut a).unwrap();
        assert_eq!(a["source"], "project");
        assert!(
            resolve(
                &c,
                RunnerTool::SkillRead,
                &mut json!({"name": "deploy", "source": "runner"})
            )
            .is_err()
        );
        assert!(
            resolve(
                &c,
                RunnerTool::SkillRead,
                &mut json!({"name": "other", "source": "project"})
            )
            .is_err()
        );
        // Turned off (not in the list): refused.
        let off = caps(&[], &["review"]);
        assert!(resolve(&off, RunnerTool::SkillRead, &mut json!({"name": "deploy"})).is_err());
        assert!(wants_project(&off, &json!({"name": "deploy"})));
        assert!(!wants_project(&off, &json!({"name": "review"})));
        assert!(wants_project(
            &off,
            &json!({"name": "review", "source": "project"})
        ));
    }

    #[test]
    fn built_in_runner_on_several_spaces_gets_no_mcp() {
        let mut s = SpaceCaps {
            runner: Some(SpaceRunnerInfo {
                kind: "registered",
                name: "Desk".into(),
                built_in: true,
                attached: 2,
                key: "runner:r".into(),
                generation: None,
            }),
            report: Some((
                Report::parse(
                    br#"{"mcp_servers":[{"name":"a","status":"ok"},{"name":"b","status":"disabled"}],
                         "skills":[{"name":"pdf","description":"P"}]}"#,
                )
                .unwrap(),
                0,
            )),
            ..Default::default()
        };
        let r = s.run();
        assert!(r.mcp_refused && r.servers.is_empty() && r.skills.len() == 1);
        s.runner.as_mut().unwrap().attached = 1;
        let r = s.run();
        assert_eq!(r.servers, ["a"], "disabled servers are never offered");
        s.off_mcp.insert("a".into());
        s.off_skills.insert("pdf".into());
        let r = s.run();
        assert!(r.servers.is_empty() && r.skills.is_empty());
    }
}
