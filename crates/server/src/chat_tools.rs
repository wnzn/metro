//! What a personal Chat's agent may do with its runner.
//!
//! Once a Chat has a runner ([`crate::chat_runner`]), working in its own
//! default folder until its owner chooses another, its agent gets the
//! workspace tools: list, read, write, shell, MCP, skills and
//! (background tasks) `workspace.tasks`. Each has a switch in Settings,
//! all on by default; the MCP servers and skills the runner reports are on
//! by name until the owner turns one off, like a Space's.
//!
//! What a run is offered is decided here, from one database snapshot, at
//! the start of the run ([`resolve_in`]) and again at every call
//! ([`call_allowed`]):
//!
//! - the runner, its folder (a stale choice is no folder; no choice is the
//!   default) and `folders_v1`;
//! - the person's switch for the tool;
//! - the runner's shell policy (`off` takes shell and tasks away);
//! - the runner's MCP servers and skills the person left on;
//! - **the organization-runner rule** ([`chat_gate`]), below.
//!
//! `workspace.check` is never part of Chat.
//!
//! ## An organization runner's own rule
//!
//! On an organization runner every person's Chat is a user of one host, and
//! each is the sole approver of their own commands. So on one, shell
//! commands, background tasks and MCP servers are offered only when the
//! runner's **current claim** says it runs commands in a Docker sandbox, and
//! shell and tasks (never MCP) also when its operator waived that with
//! `chat_unsandboxed_shell: true` in the runner config, which the runner
//! sends in its claim too. Neither fact comes from the server's settings or
//! from the Chat's owner; an unknown or older runner means not offered.
//! Personal runners (the person's own computer) are unaffected. This is the
//! one place that decides it: [`chat_gate`].
//!
//! Docker background tasks have network access, while the foreground shell
//! has none; Chat's settings and docs say so.
//!
//! - `GET|PATCH /v1/chat/runner/tools` `{tools: {"workspace.shell": false}}`
//! - `GET|PATCH /v1/chat/runner/capabilities`, like a Space's

use std::collections::BTreeSet;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use metro_runner_ext::tasks::{Platform, Sandbox};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, JsonBody, db};
use crate::auth::Human;
use crate::db::now_ms;
use crate::runner_caps::{Host, RunCaps, TasksSupport};
use crate::runners::Visibility;
use crate::tools::RunnerTool;

/// The switches, in the order Settings shows them: `(id, label)`.
pub const TOOLS: [(&str, &str); 7] = [
    ("workspace.list", "List files"),
    ("workspace.read", "Read files"),
    ("workspace.write", "Write files"),
    ("workspace.shell", "Run commands"),
    ("workspace.mcp", "Use MCP servers"),
    ("skill.read", "Read skills"),
    ("workspace.tasks", "Background tasks"),
];

pub const TASKS: &str = "workspace.tasks";

/// The runner tools one switch covers.
fn runner_tools(id: &str) -> &'static [RunnerTool] {
    match id {
        "workspace.list" => &[RunnerTool::List],
        "workspace.read" => &[RunnerTool::Read],
        "workspace.write" => &[RunnerTool::Write],
        "workspace.shell" => &[RunnerTool::Shell],
        "workspace.mcp" => &[RunnerTool::McpList, RunnerTool::Mcp],
        "skill.read" => &[RunnerTool::SkillRead],
        _ => &[],
    }
}

/// The switch a runner tool belongs to. `workspace.check` has none: it is
/// not part of Chat.
pub fn switch_of(tool: RunnerTool) -> Option<&'static str> {
    TOOLS
        .iter()
        .map(|(id, _)| *id)
        .find(|id| runner_tools(id).contains(&tool))
}

// ---- the organization-runner rule ----

const WHY_UNKNOWN: &str = "this organization runner hasn't said whether it runs commands in a Docker \
     sandbox";
const WHY_SHELL: &str = "this organization runner runs commands on its own host without a Docker \
     sandbox; its operator can allow that with chat_unsandboxed_shell in the runner config";
const WHY_MCP: &str = "this organization runner has no Docker sandbox, which MCP servers need";

/// What the organization-runner rule takes away: each field is the reason,
/// or `None` when it takes nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Gate {
    /// `workspace.shell` and `workspace.tasks`.
    pub shell_and_tasks: Option<&'static str>,
    /// `workspace.mcp`.
    pub mcp: Option<&'static str>,
}

/// The one place that decides whether a Chat on this runner gets commands,
/// background tasks and MCP. Changing the rule changes only this function.
///
/// - A personal runner: nothing is taken away.
/// - An organization runner: only what its **current claim** advertises
///   counts. No claim yet, an older runner (no platform), or one that
///   doesn't say it has a Docker sandbox, takes shell, tasks and MCP away;
///   with a sandbox nothing is taken away; without one, only its operator's
///   waiver (`chat_unsandboxed_shell`) gives shell and tasks back, never MCP.
pub(crate) fn chat_gate(visibility: Visibility, host: Option<&Host>) -> Gate {
    if visibility != Visibility::Organization {
        return Gate::default();
    }
    let Some(host) = host else {
        return Gate {
            shell_and_tasks: Some(WHY_UNKNOWN),
            mcp: Some(WHY_UNKNOWN),
        };
    };
    let Some(platform) = &host.platform else {
        return Gate {
            shell_and_tasks: Some(WHY_UNKNOWN),
            mcp: Some(WHY_UNKNOWN),
        };
    };
    if platform.sandbox == Some(Sandbox::Docker) {
        return Gate::default();
    }
    Gate {
        shell_and_tasks: (!host.features.chat_unsandboxed_shell).then_some(WHY_SHELL),
        mcp: Some(WHY_MCP),
    }
}

/// The organization-runner rule applied to a **claim**: a job of a Chat
/// served by an organization runner may be handed out only if what *this
/// claim* advertises passes [`chat_gate`] for what the job does. The stored
/// host report is no help here: a job queued or approved while the runner
/// ran in Docker mustn't run on one that restarted without it. `Some(why)`:
/// fail the job with that text; nothing else is checked (a Space's job, a
/// personal runner or a job that isn't a command, a task start or MCP is
/// never refused here).
pub(crate) fn claim_refusal(
    conn: &Connection,
    scope: &str,
    tool: &str,
    platform: Option<metro_runner_ext::tasks::Platform>,
    features: metro_runner_ext::tasks::Features,
) -> rusqlite::Result<Option<&'static str>> {
    use metro_runner_ext::tasks::START_JOB;
    if !crate::scope::Scope::is_chat_id(scope) {
        return Ok(None);
    }
    let shell = matches!(tool, "workspace.shell" | START_JOB);
    let mcp = matches!(tool, "workspace.mcp" | "workspace.mcp_list");
    if !shell && !mcp {
        return Ok(None);
    }
    let Some((key, _)) = crate::scope::assignment_in(conn, scope)? else {
        return Ok(None);
    };
    use rusqlite::OptionalExtension;
    let visibility: Option<String> = conn
        .query_row(
            "SELECT visibility FROM runners WHERE 'runner:' || id = ?1",
            [&key],
            |r| r.get(0),
        )
        .optional()?;
    let visibility = if visibility.as_deref() == Some("organization") {
        Visibility::Organization
    } else {
        Visibility::Personal
    };
    let host = Host {
        platform,
        features,
        generation: None,
        reported_at: 0,
    };
    let gate = chat_gate(visibility, Some(&host));
    Ok(if shell {
        gate.shell_and_tasks
    } else {
        gate.mcp
    })
}

// ---- what a run is offered ----

/// Why the workspace tools aren't there at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unavailable {
    StaleFolder,
    UpdateRequired,
    NotConnected,
}

impl Unavailable {
    pub fn code(&self) -> &'static str {
        match self {
            Unavailable::StaleFolder => "stale_folder",
            Unavailable::UpdateRequired => "update_required",
            Unavailable::NotConnected => "waiting_for_runner",
        }
    }

    pub fn text(&self) -> &'static str {
        match self {
            Unavailable::StaleFolder => "the folder choice is stale and must be chosen again",
            Unavailable::UpdateRequired => "the runner must be updated to serve a chosen folder",
            Unavailable::NotConnected => "the runner hasn't connected since it was attached",
        }
    }
}

/// A group of tools that is off for a reason other than the person's switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Withheld {
    pub tools: Vec<&'static str>,
    pub reason: String,
}

/// What a Chat run gets of its runner.
#[derive(Clone, Debug)]
pub(crate) struct Offer {
    pub scope: String,
    pub tools: Vec<RunnerTool>,
    /// `workspace.tasks` is offered.
    pub tasks: bool,
    pub caps: RunCaps,
    pub platform: Option<Platform>,
    pub withheld: Vec<Withheld>,
    pub runner_name: String,
    /// What shell policy applies (`off` takes shell and tasks away).
    pub shell_mode: crate::shell::Mode,
    /// The person's `skill.read` switch is on.
    pub skill_switch: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum Access {
    /// The Chat has no runner attached.
    NoRunner,
    /// Attached, but no workspace tool yet.
    Unavailable(Unavailable, String),
    Ready(Box<Offer>),
}

impl Access {
    /// The prompt's view of it.
    pub(crate) fn as_prompt(&self) -> crate::prompt::ChatRunner<'_> {
        match self {
            Access::NoRunner => crate::prompt::ChatRunner::None,
            Access::Unavailable(_, why) => crate::prompt::ChatRunner::Unavailable(why),
            Access::Ready(offer) => crate::prompt::ChatRunner::Offered(offer),
        }
    }
}

/// Resolve what `user`'s Chat may use now, in one snapshot.
pub(crate) fn resolve_in(conn: &Connection, user: &str) -> anyhow::Result<Access> {
    let Some(chat) = crate::scope::chat_scope_of_user_in(conn, user)? else {
        return Ok(Access::NoRunner);
    };
    let Some(runner_id) = chat.runner_id.clone() else {
        return Ok(Access::NoRunner);
    };
    let (name, visibility): (String, String) = conn.query_row(
        "SELECT name, visibility FROM runners WHERE id = ?1",
        [&runner_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let visibility = if visibility == "organization" {
        Visibility::Organization
    } else {
        Visibility::Personal
    };
    let no = |u: Unavailable| {
        let text = u.text().to_owned();
        Ok(Access::Unavailable(u, text))
    };
    match crate::scope::folder_state_in(conn, &chat.scope_id)? {
        // No choice is the Chat's own default folder.
        crate::scope::FolderState::None => {}
        crate::scope::FolderState::Stale => return no(Unavailable::StaleFolder),
        crate::scope::FolderState::Chosen(_) => {}
    }
    let key = format!("runner:{runner_id}");
    let host = crate::runner_caps::host_in(conn, &key, None)?;
    match crate::runner_caps::folders_support_in(conn, &chat.scope_id)? {
        TasksSupport::Supported => {}
        TasksSupport::Unsupported => return no(Unavailable::UpdateRequired),
        TasksSupport::Unknown | TasksSupport::NoRunner => return no(Unavailable::NotConnected),
    }
    let off = switches_off_in(conn, user)?;
    let caps = crate::runner_caps::run_caps_in(conn, &chat.scope_id)?;
    let policy = crate::shell::policy_in(conn, &chat.scope_id)?;
    let shell_mode = policy
        .as_ref()
        .map_or(crate::shell::Mode::Off, |p| p.effective);
    let gate = chat_gate(visibility, host.as_ref());
    let tasks_ok = host.as_ref().is_some_and(|h| h.features.tasks_v1);

    let mut withheld = Vec::new();
    let mut tools = Vec::new();
    let mut note = |tools: &[&'static str], reason: &str| {
        withheld.push(Withheld {
            tools: tools.to_vec(),
            reason: reason.to_owned(),
        });
    };
    for (id, _) in TOOLS {
        if off.contains(id) || id == TASKS {
            continue;
        }
        let rts = runner_tools(id);
        let shell = id == "workspace.shell";
        let mcp = id == "workspace.mcp";
        if shell && shell_mode == crate::shell::Mode::Off {
            note(&[id], "commands are turned off on this runner");
            continue;
        }
        if shell && let Some(why) = gate.shell_and_tasks {
            note(&[id], why);
            continue;
        }
        if mcp && let Some(why) = gate.mcp {
            note(&[id], why);
            continue;
        }
        for t in rts {
            if caps.offers(*t) {
                tools.push(*t);
            }
        }
    }
    let tasks = !off.contains(TASKS)
        && tasks_ok
        && shell_mode != crate::shell::Mode::Off
        && gate.shell_and_tasks.is_none();
    if !off.contains(TASKS) && gate.shell_and_tasks.is_some() {
        note(&[TASKS], gate.shell_and_tasks.unwrap_or_default());
    } else if !off.contains(TASKS) && !tasks_ok {
        note(&[TASKS], "this runner can't run background tasks");
    } else if !off.contains(TASKS) && shell_mode == crate::shell::Mode::Off {
        note(&[TASKS], "commands are turned off on this runner");
    }
    Ok(Access::Ready(Box::new(Offer {
        scope: chat.scope_id,
        tools,
        tasks,
        caps,
        platform: host.and_then(|h| h.platform),
        withheld,
        runner_name: name,
        shell_mode,
        skill_switch: !off.contains("skill.read"),
    })))
}

pub(crate) async fn resolve(state: &AppState, user: &str) -> Access {
    let user = user.to_owned();
    match state.db.call(move |db| resolve_in(&db.lock(), &user)).await {
        Ok(a) => a,
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "reading what a Chat's runner offers");
            Access::NoRunner
        }
    }
}

/// A call, checked against what the Chat may use **now**, not when the run
/// started: the runner, folder, switch, shell policy and the
/// organization-runner rule can all have changed since.
pub(crate) async fn call_allowed(
    state: &AppState,
    user: &str,
    scope: &str,
    tool: ToolRef,
) -> Result<(), String> {
    match resolve(state, user).await {
        Access::Ready(mut offer) if offer.scope == scope => {
            // A project skill counts only while the folder has it and the
            // person leaves it on ([`crate::project`]).
            if tool == ToolRef::Runner(RunnerTool::SkillRead) {
                offer.with_project(crate::project::for_run(state, scope).await.skills);
            }
            offer.allows(tool)
        }
        Access::Ready(_) | Access::NoRunner => {
            Err("your Chat has no runner attached any more".to_owned())
        }
        Access::Unavailable(_, why) => Err(format!("this Chat's runner can't be used now: {why}")),
    }
}

/// Which tool a call is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolRef {
    Runner(RunnerTool),
}

impl Offer {
    /// Add the folder's enabled project skills: `skill_read` is offered for
    /// them too while the person's switch is on.
    pub fn with_project(&mut self, skills: Vec<metro_runner_ext::skills::Skill>) {
        self.caps.project_skills = skills;
        let t = RunnerTool::SkillRead;
        if self.skill_switch && self.caps.offers(t) && !self.tools.contains(&t) {
            let at = self
                .tools
                .iter()
                .position(|x| {
                    RunnerTool::ALL.iter().position(|a| a == x)
                        > RunnerTool::ALL.iter().position(|a| *a == t)
                })
                .unwrap_or(self.tools.len());
            self.tools.insert(at, t);
        }
    }

    pub fn allows(&self, tool: ToolRef) -> Result<(), String> {
        let ToolRef::Runner(t) = tool;
        let (ok, id) = (
            self.tools.contains(&t),
            switch_of(t).unwrap_or("workspace.check"),
        );
        if ok {
            return Ok(());
        }
        Err(match self.withheld.iter().find(|w| w.tools.contains(&id)) {
            Some(w) => format!("{id} is off in this Chat: {}", w.reason),
            None => format!("{id} is off in this Chat"),
        })
    }
}

// ---- switches ----

fn switches_off_in(conn: &Connection, user: &str) -> rusqlite::Result<BTreeSet<String>> {
    let mut stmt = conn
        .prepare_cached("SELECT tool FROM chat_runner_tools WHERE user_id = ?1 AND enabled = 0")?;
    stmt.query_map([user], |r| r.get(0))?.collect()
}

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/chat/runner/tools", get(get_tools).patch(patch_tools))
        .route(
            "/v1/chat/runner/capabilities",
            get(get_caps).patch(patch_caps),
        )
}

/// The Settings view: every switch, whether it takes effect now, and why not.
pub(crate) fn tools_view(conn: &Connection, user: &str) -> anyhow::Result<Value> {
    let off = switches_off_in(conn, user)?;
    let access = resolve_in(conn, user)?;
    let (state, reason, offer) = match &access {
        Access::NoRunner => (
            "no_runner",
            Some("no runner is attached to your Chat".to_owned()),
            None,
        ),
        Access::Unavailable(u, why) => (u.code(), Some(why.clone()), None),
        Access::Ready(o) => ("ready", None, Some(o)),
    };
    let tools: Vec<Value> = TOOLS
        .iter()
        .map(|(id, label)| {
            let enabled = !off.contains(*id);
            let why = match offer {
                None => reason.clone(),
                Some(o) => o
                    .withheld
                    .iter()
                    .find(|w| w.tools.contains(id))
                    .map(|w| w.reason.clone()),
            };
            json!({
                "id": id,
                "label": label,
                "enabled": enabled,
                "available": enabled && why.is_none(),
                "reason": why,
            })
        })
        .collect();
    let shell = offer.map(|o| {
        json!({
            "mode": o.shell_mode,
            "runner_name": o.runner_name,
            // You decide your own Chat's commands, whatever the runner says
            // about who approves in its Spaces.
            "approver": "you",
        })
    });
    Ok(json!({
        "state": state,
        "reason": reason,
        "tools": tools,
        "shell": shell,
        // Said in Settings: the foreground shell has no network in a Docker
        // sandbox, background tasks do.
        "sandbox": offer.and_then(|o| o.platform.as_ref())
            .map(|p| json!({"docker": p.sandbox == Some(Sandbox::Docker)})),
        "withheld": offer.map(|o| o.withheld.iter()
            .map(|w| json!({"tools": w.tools, "reason": w.reason})).collect::<Vec<_>>()),
    }))
}

async fn get_tools(State(state): State<AppState>, who: Human) -> ApiResult<Json<Value>> {
    let uid = who.id.clone();
    Ok(Json(
        db(&state, move |db| tools_view(&db.lock(), &uid)).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolsBody {
    tools: std::collections::BTreeMap<String, bool>,
}

async fn patch_tools(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<ToolsBody>,
) -> ApiResult<Json<Value>> {
    let Json(body) = body?;
    if let Some(bad) = body
        .tools
        .keys()
        .find(|k| !TOOLS.iter().any(|(id, _)| id == k))
    {
        return Err(ApiError::bad_request(format!(
            "{:?} is not a Chat tool",
            metro_runner_ext::clip(bad, 64)
        )));
    }
    let uid = who.id.clone();
    Ok(Json(
        db(&state, move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for (id, on) in &body.tools {
                if *on {
                    tx.execute(
                        "DELETE FROM chat_runner_tools WHERE user_id = ?1 AND tool = ?2",
                        params![uid, id],
                    )?;
                } else {
                    tx.execute(
                        "INSERT INTO chat_runner_tools (user_id, tool, enabled, updated_at)
                         VALUES (?1, ?2, 0, ?3)
                         ON CONFLICT (user_id, tool) DO UPDATE SET enabled = 0, updated_at = ?3",
                        params![uid, id, now_ms()],
                    )?;
                }
            }
            tx.commit()?;
            tools_view(&conn, &uid)
        })
        .await?,
    ))
}

// ---- MCP servers and skills ----

async fn get_caps(State(state): State<AppState>, who: Human) -> ApiResult<Json<Value>> {
    let uid = who.id.clone();
    let caps = db(&state, move |db| {
        let conn = db.lock();
        let Some(chat) = crate::scope::chat_scope_of_user_in(&conn, &uid)? else {
            return Ok(None);
        };
        Ok(Some((
            crate::runner_caps::view_in(&conn, &chat.scope_id)?,
            chat.scope_id,
        )))
    })
    .await?;
    let Some((caps, scope)) = caps else {
        return Err(ApiError::conflict("your Chat has no runner attached")
            .with_code("runner_not_configured"));
    };
    let mut v = caps.view(&state, true);
    v["project"] = crate::project::view_for(&state, &scope).await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapsBody {
    #[serde(default)]
    mcp_servers: std::collections::BTreeMap<String, bool>,
    #[serde(default)]
    skills: std::collections::BTreeMap<String, bool>,
    /// Project instructions on or off ([`crate::project`]).
    #[serde(default)]
    project_instructions: Option<bool>,
    /// Project skills by name.
    #[serde(default)]
    project_skills: std::collections::BTreeMap<String, bool>,
}

async fn patch_caps(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<CapsBody>,
) -> ApiResult<Json<Value>> {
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
    if let Some(n) = body
        .skills
        .keys()
        .find(|n| !metro_runner_ext::skills::valid_skill_name(n))
    {
        return Err(ApiError::bad_request(format!(
            "{:?} is not a skill name",
            metro_runner_ext::clip(n, 64)
        )));
    }
    let uid = who.id.clone();
    let applied = db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        for (kind, map) in [("mcp", &body.mcp_servers), ("skill", &body.skills)] {
            for (name, on) in map {
                if *on {
                    tx.execute(
                        "DELETE FROM chat_capability_toggles
                         WHERE user_id = ?1 AND kind = ?2 AND name = ?3",
                        params![uid, kind, name],
                    )?;
                } else {
                    tx.execute(
                        "INSERT INTO chat_capability_toggles (user_id, kind, name, enabled, updated_at)
                         VALUES (?1, ?2, ?3, 0, ?4)
                         ON CONFLICT (user_id, kind, name) DO UPDATE SET enabled = 0, updated_at = ?4",
                        params![uid, kind, name, now],
                    )?;
                }
            }
        }
        if !crate::project::apply_in(&tx, "chat", &uid, &project)? {
            // Dropped without commit: nothing changes.
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    })
    .await?;
    if !applied {
        return Err(ApiError::conflict(
            "your Chat keeps at most 512 turned-off project entries",
        ));
    }
    get_caps(State(state), who).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use metro_runner_ext::tasks::{Features, Os, Shell};

    fn host(sandbox: Option<Sandbox>, waiver: bool, with_platform: bool) -> Host {
        Host {
            platform: with_platform.then_some(Platform {
                os: Os::Linux,
                os_version: None,
                arch: None,
                shell: Some(Shell::Sh),
                sandbox,
            }),
            features: if waiver {
                Features::CHAT_UNSANDBOXED_SHELL
            } else {
                Features::default()
            },
            generation: None,
            reported_at: 0,
        }
    }

    #[test]
    fn a_personal_runner_is_never_gated() {
        for h in [
            None,
            Some(host(None, false, false)),
            Some(host(Some(Sandbox::None), false, true)),
        ] {
            assert_eq!(chat_gate(Visibility::Personal, h.as_ref()), Gate::default());
        }
    }

    #[test]
    fn an_organization_runner_needs_a_sandbox_or_its_operators_waiver_and_mcp_needs_the_sandbox() {
        let org = |h: Option<Host>| chat_gate(Visibility::Organization, h.as_ref());
        // Unknown or older: nothing offered, shell, tasks and MCP alike.
        for g in [
            org(None),
            org(Some(host(None, false, false))),
            org(Some(host(None, true, false))),
        ] {
            assert_eq!(g.shell_and_tasks, Some(WHY_UNKNOWN));
            assert_eq!(g.mcp, Some(WHY_UNKNOWN));
        }
        // A sandbox: nothing taken away, with or without the waiver.
        for waiver in [false, true] {
            assert_eq!(
                org(Some(host(Some(Sandbox::Docker), waiver, true))),
                Gate::default()
            );
        }
        // No sandbox: the operator's waiver gives shell and tasks back, and
        // never MCP.
        let none = org(Some(host(Some(Sandbox::None), false, true)));
        assert_eq!(
            (none.shell_and_tasks, none.mcp),
            (Some(WHY_SHELL), Some(WHY_MCP))
        );
        let waived = org(Some(host(Some(Sandbox::None), true, true)));
        assert_eq!((waived.shell_and_tasks, waived.mcp), (None, Some(WHY_MCP)));
        // A platform that doesn't say its sandbox counts as none.
        let silent = org(Some(host(None, false, true)));
        assert_eq!(silent.shell_and_tasks, Some(WHY_SHELL));
    }

    #[test]
    fn every_runner_tool_but_check_has_a_switch() {
        for t in RunnerTool::ALL {
            assert_eq!(switch_of(t).is_some(), t != RunnerTool::Check, "{t:?}");
        }
        assert_eq!(
            runner_tools("workspace.mcp"),
            [RunnerTool::McpList, RunnerTool::Mcp]
        );
        assert!(runner_tools(TASKS).is_empty());
    }
}
