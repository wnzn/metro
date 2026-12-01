//! Background task tools for Space room and thread runs (design
//! `docs/design/background-tasks.md` §5.3): `workspace_task_start`,
//! `workspace_task_list`, `workspace_task_output` and `workspace_task_stop`,
//! one allowlist entry ([`crate::space_agents::TASKS_TOOL`]).
//!
//! - Offered only when the agent allows `workspace.tasks` and the Space's
//!   runner reports `tasks_v1` ([`crate::runner_caps::tasks_support`]).
//!   Every call rechecks membership, the allowlist and that the Space's
//!   runner still runs tasks.
//! - `workspace_task_start` goes through exactly the shell path:
//!   [`crate::shell::authorize`] (policy, approval, Decisions, fence) with
//!   `background: true`, then the `starting` row
//!   ([`crate::tasks::insert_starting`]) under the approval's fence, then the
//!   `workspace.task_start` job under the same fence.
//! - The others never queue a runner job: the list is server-side, output is
//!   a read order over the task channel, stop marks the row `stopping`.
//! - Task output is untrusted: the model gets it in a
//!   `<task-output id="tk-…">` block ([`output_block`]) in which anything that
//!   looks like the delimiter is defanged.
//! - Each call leaves a `tool_call` and a `tool_result` event in the room
//!   (bounded by `max_event_text`), as runner tools do.

use std::time::Duration;

use metro_runner_ext::tasks::{self as wire, StartResult};
use rig_core::message::ToolName;
use rig_core::tool::{DynamicTool, ToolExecutionError, ToolOutput};
use rusqlite::Connection;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::db::{Activity, Author, actor, kind, now_ms};
use crate::jobs::JobError;
use crate::runner_caps::TasksSupport;
use crate::tasks::{
    Inserted, NewTask, ReadOutcome, StopOutcome, Stopper, TaskRow, TaskState, reason,
};
use crate::tools::truncate;

/// How long `workspace_task_stop` waits for the task to end.
pub const STOP_WAIT: Duration = Duration::from_secs(15);
/// The command echoed in a start result, in bytes.
const ECHO_COMMAND_BYTES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskTool {
    Start,
    List,
    Output,
    Stop,
}

impl TaskTool {
    pub const ALL: [TaskTool; 4] = [
        TaskTool::Start,
        TaskTool::List,
        TaskTool::Output,
        TaskTool::Stop,
    ];

    /// The name the model calls.
    pub fn model_name(self) -> &'static str {
        match self {
            TaskTool::Start => "workspace_task_start",
            TaskTool::List => "workspace_task_list",
            TaskTool::Output => "workspace_task_output",
            TaskTool::Stop => "workspace_task_stop",
        }
    }

    /// The name in room activity (`tool_call`, `tool_result`).
    pub fn event_name(self) -> &'static str {
        match self {
            TaskTool::Start => wire::START_JOB,
            TaskTool::List => "workspace.task_list",
            TaskTool::Output => "workspace.task_output",
            TaskTool::Stop => "workspace.task_stop",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            TaskTool::Start => {
                "Start one shell command in the background in the workspace root on the runner's \
                 machine and return its task id at once, with its first output. Depending on the \
                 runner's policy a person may have to approve it first."
            }
            TaskTool::List => {
                "List this Space's background tasks, this room's first: id, label, state, room, \
                 agent, who started it, runtime, how it ended and output size. Long lists come in \
                 pages; pass the returned cursor for the next one."
            }
            TaskTool::Output => {
                "Read a background task's merged stdout and stderr. Without offset, returns the \
                 last max_bytes. The runner keeps the last 1 MiB of each task."
            }
            TaskTool::Stop => {
                "Stop a background task of this Space (its whole process tree) and wait up to 15 \
                 seconds for it to end."
            }
        }
    }

    pub fn parameters(self) -> Value {
        match self {
            TaskTool::Start => json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "The shell command line."},
                    "label": {"type": "string", "maxLength": wire::MAX_LABEL_CHARS,
                              "description": "A short name people see, such as \"dev server\"."}
                },
                "required": ["command"],
                "additionalProperties": false
            }),
            TaskTool::List => json!({
                "type": "object",
                "properties": {
                    "state": {"type": "string", "enum": ["running", "all"],
                              "description": "running (default) or all, which adds recently ended tasks."},
                    "cursor": {"type": "string", "description": "From the previous page."}
                },
                "additionalProperties": false
            }),
            TaskTool::Output => json!({
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "offset": {"type": "integer", "minimum": 0,
                               "description": "Byte offset to read from."},
                    "max_bytes": {"type": "integer", "minimum": 1, "maximum": wire::READ_MAX,
                                  "description": "Defaults to 16384."}
                },
                "required": ["task_id"],
                "additionalProperties": false
            }),
            TaskTool::Stop => json!({
                "type": "object",
                "properties": {"task_id": {"type": "string"}},
                "required": ["task_id"],
                "additionalProperties": false
            }),
        }
    }
}

/// The four tools' names, descriptions and schemas, for the prompt's size.
pub fn definitions() -> Vec<(&'static str, String, Value)> {
    TaskTool::ALL
        .iter()
        .map(|t| (t.model_name(), t.description().to_owned(), t.parameters()))
        .collect()
}

/// One call's checked arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Start {
        command: String,
        label: Option<String>,
    },
    List {
        all: bool,
        cursor: Option<String>,
    },
    Output {
        task_id: String,
        offset: Option<u64>,
        max: u32,
    },
    Stop {
        task_id: String,
    },
}

impl Call {
    /// The arguments as recorded in the room.
    fn recorded(&self) -> Value {
        match self {
            Call::Start { command, label } => match label {
                Some(l) => json!({"command": command, "label": l}),
                None => json!({"command": command}),
            },
            Call::List { all, cursor } => {
                let state = if *all { "all" } else { "running" };
                match cursor {
                    Some(c) => json!({"state": state, "cursor": c}),
                    None => json!({"state": state}),
                }
            }
            Call::Output {
                task_id,
                offset,
                max,
            } => json!({"task_id": task_id, "offset": offset, "max_bytes": max}),
            Call::Stop { task_id } => json!({"task_id": task_id}),
        }
    }
}

fn parse(tool: TaskTool, args: &Value) -> Result<Call, String> {
    let empty = Map::new();
    let obj = match args {
        Value::Object(o) => o,
        Value::Null => &empty,
        _ => return Err("arguments must be a JSON object".into()),
    };
    let allowed: &[&str] = match tool {
        TaskTool::Start => &["command", "label"],
        TaskTool::List => &["state", "cursor"],
        TaskTool::Output => &["task_id", "offset", "max_bytes"],
        TaskTool::Stop => &["task_id"],
    };
    if let Some(extra) = obj.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("unknown argument `{extra}`"));
    }
    // An id that can't be a task is "no such task", not an argument error.
    let task_id = || -> Result<String, String> {
        obj.get("task_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "`task_id` must be a string".to_owned())
    };
    Ok(match tool {
        TaskTool::Start => {
            let command = obj
                .get("command")
                .and_then(Value::as_str)
                .ok_or("`command` must be a string")?;
            wire::validate_command(command)?;
            let label = match obj.get("label") {
                None | Some(Value::Null) => None,
                Some(Value::String(l)) => wire::clean_label(Some(l))?,
                Some(_) => return Err("`label` must be a string".into()),
            };
            Call::Start {
                command: command.to_owned(),
                label,
            }
        }
        TaskTool::List => Call::List {
            all: match obj.get("state") {
                None | Some(Value::Null) => false,
                Some(Value::String(s)) if s == "running" => false,
                Some(Value::String(s)) if s == "all" => true,
                Some(_) => return Err("`state` must be running or all".into()),
            },
            cursor: match obj.get("cursor") {
                None | Some(Value::Null) => None,
                Some(Value::String(c)) if crate::tasks::Cursor::parse(c).is_some() => {
                    Some(c.clone())
                }
                Some(_) => return Err("`cursor` must be one this tool returned".into()),
            },
        },
        TaskTool::Output => Call::Output {
            task_id: task_id()?,
            offset: match obj.get("offset") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_u64()
                        .filter(|o| *o <= wire::MAX_SAFE_INT)
                        .ok_or("`offset` must be an integer ≥ 0")?,
                ),
            },
            max: match obj.get("max_bytes") {
                None | Some(Value::Null) => wire::READ_DEFAULT,
                Some(v) => v
                    .as_u64()
                    .filter(|n| (1..=u64::from(wire::READ_MAX)).contains(n))
                    .map(|n| n as u32)
                    .ok_or(format!(
                        "`max_bytes` must be an integer 1..={}",
                        wire::READ_MAX
                    ))?,
            },
        },
        TaskTool::Stop => Call::Stop {
            task_id: task_id()?,
        },
    })
}

// ---- Rendering ----

/// `text` with every ASCII-case-insensitive `task-output` broken by a
/// non-breaking hyphen (U+2011), so untrusted output can never open or
/// close a `task-output` block.
pub(crate) fn defang(text: &str) -> String {
    const NEEDLE: &str = "task-output";
    let lower = text.to_ascii_lowercase();
    if !lower.contains(NEEDLE) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut i = 0;
    while let Some(rel) = lower[i..].find(NEEDLE) {
        let at = i + rel;
        out.push_str(&text[i..at]);
        out.push_str(&text[at..at + 4]);
        out.push('\u{2011}');
        out.push_str(&text[at + 5..at + NEEDLE.len()]);
        i = at + NEEDLE.len();
    }
    out.push_str(&text[i..]);
    out
}

/// Untrusted task output for the model: `<task-output id="tk-…">`, the
/// defanged text (cut at the start so its newest part stays) and
/// `</task-output>`, at most `max` bytes in all. Lane L6's `task_turn`
/// renders tails with it too.
pub fn output_block(task_id: &str, text: &str, max: usize) -> String {
    let open = format!("<task-output id=\"{task_id}\">\n");
    let close = "\n</task-output>";
    let body = defang(text);
    let room = max.saturating_sub(open.len() + close.len() + 64);
    let body = if body.len() > room {
        let kept = wire::tail_of(&body, room);
        format!(
            "[{} earlier bytes not shown]\n{kept}",
            body.len() - kept.len()
        )
    } else {
        body
    };
    format!("{open}{body}{close}")
}

/// A task's title in quotes (JSON-escaped: labels and commands are data).
fn quoted(t: &TaskRow) -> String {
    serde_json::to_string(&t.title()).unwrap_or_default()
}

/// "45 s", "12 min", "1 h 4 min".
fn runtime(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

/// What people and agents call a task's room, who started it and who
/// stopped it (all data).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Facts {
    room: Option<String>,
    thread: bool,
    agent: Option<String>,
    started_by: String,
    stopped_by: Option<String>,
}

fn facts_in(conn: &Connection, t: &TaskRow) -> anyhow::Result<Facts> {
    let room = crate::db::Db::room_in(conn, &t.space_id, &t.room_id)?;
    let handle = |agent: &str| -> anyhow::Result<Option<String>> {
        Ok(
            crate::tasks::agent_json_in(conn, &t.space_id, agent)?["handle"]
                .as_str()
                .map(|h| format!("@{h}")),
        )
    };
    let stopped_by = match t.stop_reason.as_deref() {
        Some(reason::PERSON) => t
            .stop_by_user
            .as_deref()
            .map(|u| crate::tasks::display_name_in(conn, u))
            .transpose()?,
        Some(reason::AGENT) => match &t.stop_by_agent {
            Some(a) => Some(handle(a)?.unwrap_or_else(|| "an agent".to_owned())),
            None => Some("an agent".to_owned()),
        },
        _ => None,
    };
    Ok(Facts {
        thread: room.as_ref().is_some_and(|r| r.parent_room_id.is_some()),
        room: room.map(|r| r.name),
        agent: handle(&t.agent_id)?,
        started_by: crate::tasks::display_name_in(conn, &t.started_by)?,
        stopped_by,
    })
}

/// The state in words: "running", "failed (exit code 1)", "stopped by Bob",
/// "lost: the runner restarted".
fn describe(t: &TaskRow, f: &Facts) -> String {
    let exit = || match (t.exit_code, t.signal) {
        (Some(c), _) => format!("exit code {c}"),
        (None, Some(s)) => format!("signal {s}"),
        (None, None) => String::new(),
    };
    let by = |f: &Facts| f.stopped_by.clone().unwrap_or_else(|| "someone".to_owned());
    match t.state {
        TaskState::Starting => "starting".to_owned(),
        TaskState::Running => "running".to_owned(),
        TaskState::Stopping => format!("stopping (stop requested by {})", by(f)),
        TaskState::Exited => match (t.exit_code, t.signal) {
            (Some(0), _) => "finished (exit code 0)".to_owned(),
            (Some(c), _) => format!("failed (exit code {c})"),
            (None, Some(s)) => format!("ended by signal {s}"),
            (None, None) => "ended".to_owned(),
        },
        TaskState::Stopped => {
            let why = match t.stop_reason.as_deref() {
                Some(reason::PERSON) | Some(reason::AGENT) => format!("stopped by {}", by(f)),
                Some(reason::RUNNER_CHANGED) => {
                    "stopped because the Space's runner changed".to_owned()
                }
                Some(reason::RUNNER_SHUTDOWN) => "stopped because the runner shut down".to_owned(),
                _ => "stopped".to_owned(),
            };
            match exit() {
                e if e.is_empty() => why,
                e => format!("{why} ({e})"),
            }
        }
        TaskState::Lost => match t.stop_reason.as_deref() {
            Some(reason::RUNNER_RESTARTED) => "lost: the runner restarted".to_owned(),
            Some(reason::RUNNER_UNREACHABLE) => "lost: the runner stopped responding".to_owned(),
            _ => "lost: the runner no longer has it".to_owned(),
        },
    }
}

/// One compact line of `workspace_task_list`.
fn list_line(t: &TaskRow, f: &Facts, output_bytes: i64, now: i64) -> String {
    let place = match &f.room {
        Some(name) if f.thread => format!("thread #{name}"),
        Some(name) => format!("#{name}"),
        None => "a deleted room".to_owned(),
    };
    let start = t.started_at.unwrap_or(t.created_at);
    let ran = runtime(t.ended_at.unwrap_or(now) - start);
    format!(
        "- {} {}: {} · {place} · {} · started by {} · {} {ran} · {output_bytes} bytes of output",
        t.id,
        quoted(t),
        describe(t, f),
        f.agent.as_deref().unwrap_or("a deleted agent"),
        f.started_by,
        if t.state.is_live() {
            "running for"
        } else {
            "ran"
        },
    )
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The command as a start result echoes it: its first line, clipped.
fn echo(command: &str) -> String {
    let first = command.trim().lines().next().unwrap_or("").trim();
    let clipped = metro_runner_ext::clip(first, ECHO_COMMAND_BYTES);
    if clipped.len() < command.trim().len() {
        format!("{clipped}…")
    } else {
        clipped.to_owned()
    }
}

// ---- Running a call ----

/// What a run's task tools are bound to.
#[derive(Clone)]
pub(crate) struct TaskBinding {
    pub state: AppState,
    pub space_id: String,
    pub room_id: String,
    pub initiator: Author,
    /// The run's turn (`turn.id` is the run id).
    pub turn: Activity,
    /// The text of the message that started the run (for shell `classify`).
    pub request: String,
    pub agent_id: String,
    pub clock: crate::agent::RunClock,
}

/// The four tools for one run.
pub(crate) fn tools(b: TaskBinding) -> Vec<DynamicTool> {
    TaskTool::ALL
        .iter()
        .map(|tool| {
            let tool = *tool;
            let b = b.clone();
            DynamicTool::new(
                ToolName::new(tool.model_name()).expect("tool names are non-empty"),
                tool.description(),
                tool.parameters(),
                move |args| {
                    let b = b.clone();
                    Box::pin(async move { b.call(tool, args).await })
                },
            )
        })
        .collect()
}

/// A failed call: why, as the model gets it and the room records it.
struct Failure {
    text: String,
}

impl Failure {
    fn other(text: impl Into<String>) -> Self {
        Failure { text: text.into() }
    }
}

impl TaskBinding {
    async fn call(&self, tool: TaskTool, args: Value) -> Result<ToolOutput, ToolExecutionError> {
        let call = parse(tool, &args).map_err(ToolExecutionError::invalid_args)?;
        self.precheck()
            .await
            .map_err(ToolExecutionError::permission_denied)?;
        let caller = Author::server(actor::AGENT);
        let max_event = self.state.config.limits.max_event_text;
        self.state
            .append_with(
                &self.space_id,
                &self.room_id,
                kind::TOOL_CALL,
                &caller,
                &truncate(
                    &format!("{} {}", tool.event_name(), call.recorded()),
                    max_event,
                ),
                Some(&self.turn),
            )
            .await;
        let max = self.state.config.limits.max_tool_output_to_model;
        // Waiting for a person or the runner isn't the run's time.
        let _paused = (tool != TaskTool::List).then(|| self.clock.pause());
        let result = match call {
            Call::Start { command, label } => self.start(command, label, max).await,
            Call::List { all, cursor } => self.list(all, cursor.as_deref()).await,
            Call::Output {
                task_id,
                offset,
                max: bytes,
            } => self.output(&task_id, offset, bytes, max).await,
            Call::Stop { task_id } => self.stop(&task_id, max).await,
        };
        let (author, text) = match &result {
            Ok(text) => (
                if matches!(tool, TaskTool::Start | TaskTool::Output) {
                    actor::RUNNER
                } else {
                    actor::SYSTEM
                },
                format!("{} ok\n{text}", tool.event_name()),
            ),
            Err(f) => (
                actor::SYSTEM,
                format!("{} failed: {}", tool.event_name(), f.text),
            ),
        };
        self.state
            .append_with(
                &self.space_id,
                &self.room_id,
                kind::TOOL_RESULT,
                &Author::server(author),
                &truncate(&text, max_event),
                Some(&self.turn),
            )
            .await;
        match result {
            Ok(text) => Ok(ToolOutput::text(truncate(&text, max))),
            Err(f) => Err(ToolExecutionError::other(format!(
                "{} failed: {}",
                tool.event_name(),
                f.text
            ))),
        }
    }

    /// Membership, the allowlist and the Space's runner, as they are now.
    async fn precheck(&self) -> Result<(), String> {
        crate::agent::ensure_member(&self.state, &self.space_id, &self.initiator).await?;
        let (sid, aid) = (self.space_id.clone(), self.agent_id.clone());
        let allowed = self
            .state
            .db
            .call(move |db| Ok(crate::space_agents::get_in(&db.lock(), &sid, &aid)?))
            .await
            .map_err(|e| {
                tracing::error!(error = %format!("{e:#}"), "reading the agent's tools");
                "the agent's tools could not be checked".to_owned()
            })?
            .is_some_and(|a| a.allows(crate::space_agents::TASKS_TOOL));
        if !allowed {
            return Err("background tasks are turned off for this agent".to_owned());
        }
        match crate::runner_caps::tasks_support(&self.state, &self.space_id)
            .await
            .0
        {
            TasksSupport::Supported => Ok(()),
            TasksSupport::NoRunner => Err("this Space has no runner".to_owned()),
            TasksSupport::Unknown | TasksSupport::Unsupported => {
                Err("this Space's runner can't run background tasks now".to_owned())
            }
        }
    }

    fn user(&self) -> String {
        self.initiator.id.clone().unwrap_or_default()
    }

    async fn start(
        &self,
        command: String,
        label: Option<String>,
        max: usize,
    ) -> Result<String, Failure> {
        let call = crate::shell::ShellCall {
            space_id: &self.space_id,
            room_id: &self.room_id,
            initiator: &self.initiator,
            activity: &self.turn,
            command: &command,
            request: &self.request,
            background: true,
        };
        let fence = crate::shell::authorize(&self.state, &call)
            .await
            .map_err(|why| Failure::other(format!("not run: {why}")))?;
        // Approved under `fence`: recheck membership and insert the row
        // only while the assignment is still that one.
        crate::agent::ensure_member(&self.state, &self.space_id, &self.initiator)
            .await
            .map_err(|why| Failure::other(format!("not run: {why}")))?;
        let inserted = crate::tasks::insert_starting(
            &self.state,
            NewTask {
                space_id: self.space_id.clone(),
                room_id: self.room_id.clone(),
                started_by: self.user(),
                agent_id: self.agent_id.clone(),
                run_id: self.turn.id.clone(),
                label: label.clone(),
                command: command.clone(),
                expected_fence: Some(fence),
            },
        )
        .await
        .map_err(|e| {
            tracing::error!(error = %format!("{e:#}"), "recording a background task");
            Failure::other("not run: Metro couldn't record the task")
        })?;
        let (task_id, runner_key, fence) = match inserted {
            Inserted::Task {
                id,
                runner_key,
                fence,
            } => (id, runner_key, fence),
            Inserted::NoRunner => return Err(Failure::other("not run: this Space has no runner")),
            Inserted::FenceMoved => {
                return Err(Failure::other(
                    "not run: the Space's runner changed after the command was allowed",
                ));
            }
            Inserted::NotMember => {
                return Err(Failure::other(
                    "not run: the person who started this run can no longer read this room",
                ));
            }
            Inserted::Invalid(why) => return Err(Failure::other(format!("not run: {why}"))),
        };
        let args = wire::StartArgs {
            task_id: task_id.clone(),
            command: command.clone(),
            label,
        }
        .to_value();
        let outcome = crate::tools::queue_job(
            &self.state,
            &self.space_id,
            wire::START_JOB,
            args,
            Some(fence),
            None,
        )
        .await;
        let parsed = match outcome {
            Ok(o) if o.ok => StartResult::parse(o.output.as_bytes())
                .map_err(|e| format!("the runner's answer was unusable ({e})")),
            Ok(o) => Err(truncate(&o.output, max / 2)),
            Err(e) => {
                self.state
                    .monitor_space(&self.space_id, crate::monitoring::Code::from(&e))
                    .await;
                Err(match e {
                    JobError::NotClaimed => {
                        crate::runners::not_claimed_reason(&self.state, &self.space_id).await
                    }
                    e => e.to_string(),
                })
            }
        };
        let result = match parsed {
            Ok(r) => r,
            Err(why) => {
                if let Err(e) = crate::tasks::start_failed(&self.state, &task_id).await {
                    tracing::error!(error = %format!("{e:#}"), "dropping a failed task start");
                }
                return Err(Failure::other(why));
            }
        };
        let started = crate::tasks::start_succeeded(&self.state, &task_id, &runner_key, result)
            .await
            .map_err(|e| {
                tracing::warn!(error = %format!("{e:#}"), "a task start result was refused");
                Failure::other("the runner's answer was unusable")
            });
        let started = match started {
            Ok(s) => s,
            Err(f) => {
                if let Err(e) = crate::tasks::start_failed(&self.state, &task_id).await {
                    tracing::error!(error = %format!("{e:#}"), "dropping a failed task start");
                }
                return Err(f);
            }
        };
        match started {
            crate::tasks::Started::Running(row) => {
                let tail = self
                    .state
                    .tasks
                    .live_output(&row.id)
                    .and_then(|(t, _)| t)
                    .unwrap_or_default();
                let first = if tail.is_empty() {
                    "No output yet.".to_owned()
                } else {
                    format!("First output:\n{}", output_block(&row.id, &tail, max / 2))
                };
                Ok(format!(
                    "Started background task {} {}: `{}`. It keeps running after this run until \
                     it exits or someone stops it. {first}",
                    row.id,
                    quoted(&row),
                    echo(&row.command),
                ))
            }
            crate::tasks::Started::Ended(row) => {
                let facts = self.facts(&row).await;
                let tail = row.final_tail.clone().unwrap_or_default();
                Ok(format!(
                    "Background task {} {} already ended: {}. Its output:\n{}",
                    row.id,
                    quoted(&row),
                    describe(&row, &facts),
                    output_block(&row.id, &tail, max / 2)
                ))
            }
            crate::tasks::Started::Gone => Err(Failure::other(
                "the task was removed before it started (its room was deleted or the Space's \
                 runner changed)",
            )),
        }
    }

    async fn facts(&self, row: &TaskRow) -> Facts {
        let r = row.clone();
        self.state
            .db
            .call(move |db| facts_in(&db.lock(), &r))
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %format!("{e:#}"), "reading a task's names");
                Facts::default()
            })
    }

    /// One page of [`crate::tasks::list_page_in`], this room's tasks first.
    async fn list(&self, all: bool, cursor: Option<&str>) -> Result<String, Failure> {
        let (sid, here) = (self.space_id.clone(), self.room_id.clone());
        let after = cursor.and_then(crate::tasks::Cursor::parse);
        let st = self.state.clone();
        let filter = if all {
            crate::tasks::ListFilter::All
        } else {
            crate::tasks::ListFilter::Live
        };
        let (lines, next) = self
            .state
            .db
            .call(move |db| {
                let conn = db.lock();
                let now = now_ms();
                let (rows, next) = crate::tasks::list_page_in(
                    &conn,
                    &sid,
                    filter,
                    Some(&here),
                    after.as_ref(),
                    crate::tasks::PAGE_DEFAULT,
                )?;
                let lines = rows
                    .iter()
                    .map(|t| {
                        let bytes = match st.tasks.live_output(&t.id) {
                            Some((_, b)) if t.state.is_live() => b as i64,
                            _ => t.output_bytes,
                        };
                        Ok(list_line(t, &facts_in(&conn, t)?, bytes, now))
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                Ok((lines, next))
            })
            .await
            .map_err(|e| {
                tracing::error!(error = %format!("{e:#}"), "listing background tasks");
                Failure::other("the tasks could not be read")
            })?;
        let what = if all {
            "background tasks (running, then recently ended)"
        } else {
            "running background tasks"
        };
        let more = match next {
            Some(c) => format!(
                "\nMore tasks follow: call workspace_task_list again with cursor \"{}\".",
                c.encode()
            ),
            None => String::new(),
        };
        Ok(match (lines.is_empty(), cursor) {
            (true, None) => format!("No {what} in this Space."),
            (true, Some(_)) => format!("No more {what} in this Space."),
            (false, None) => format!(
                "{} in this Space:\n{}{more}",
                capitalized(what),
                lines.join("\n")
            ),
            (false, Some(_)) => format!("More {what} in this Space:\n{}{more}", lines.join("\n")),
        })
    }

    async fn output(
        &self,
        task_id: &str,
        offset: Option<u64>,
        bytes: u32,
        max: usize,
    ) -> Result<String, Failure> {
        if !wire::valid_task_id(task_id) {
            return Err(Failure::other("no such task in this Space"));
        }
        let read = crate::tasks::read_output(&self.state, &self.space_id, task_id, offset, bytes)
            .await
            .map_err(|e| {
                tracing::error!(error = %format!("{e:#}"), "reading a task's output");
                Failure::other("the output could not be read")
            })?;
        Ok(match read {
            ReadOutcome::NoSuchTask => return Err(Failure::other("no such task in this Space")),
            ReadOutcome::Output {
                from,
                to,
                total,
                dropped,
                text,
                state,
            } => {
                let gone = if dropped > 0 {
                    format!(
                        " The first {dropped} bytes are gone (the runner keeps the last 1 MiB)."
                    )
                } else {
                    String::new()
                };
                format!(
                    "Task {task_id} ({}): bytes {from}..{to} of {total}.{gone}\n{}",
                    state.as_str(),
                    output_block(task_id, &text, max)
                )
            }
            ReadOutcome::Stored {
                tail,
                state,
                output_bytes,
            } => match tail.filter(|t| !t.is_empty()) {
                Some(t) => format!(
                    "The runner no longer has task {task_id}'s full output ({}); the last {} of \
                     its {output_bytes} bytes as Metro stored them:\n{}",
                    state.as_str(),
                    t.len(),
                    output_block(task_id, &t, max)
                ),
                None => format!(
                    "The runner no longer has task {task_id}'s output ({}), and Metro stored \
                     none ({output_bytes} bytes in total).",
                    state.as_str()
                ),
            },
        })
    }

    async fn stop(&self, task_id: &str, max: usize) -> Result<String, Failure> {
        if !wire::valid_task_id(task_id) {
            return Err(Failure::other("no such task in this Space"));
        }
        let by = Stopper::Agent {
            run_id: self.turn.id.clone(),
            agent_id: self.agent_id.clone(),
            initiator: self.user(),
        };
        let internal = |e: anyhow::Error| {
            tracing::error!(error = %format!("{e:#}"), "stopping a background task");
            Failure::other("the stop could not be recorded")
        };
        match crate::tasks::request_stop(&self.state, &self.space_id, task_id, by)
            .await
            .map_err(internal)?
        {
            StopOutcome::NotFound => Err(Failure::other("no such task in this Space")),
            StopOutcome::Ended(s) => {
                self.state.tasks.notices.stop_result(&self.turn.id, task_id);
                Ok(format!(
                    "Background task {task_id} had already ended ({}).",
                    s.as_str()
                ))
            }
            StopOutcome::Stopping | StopOutcome::AlreadyStopping => {
                let row = crate::tasks::wait_ended(&self.state, &self.space_id, task_id, STOP_WAIT)
                    .await
                    .map_err(internal)?;
                match row {
                    None => Err(Failure::other("no such task in this Space")),
                    Some(row) if row.state.is_live() => Ok(format!(
                        "Stop requested for background task {} {}; it is still ending.",
                        row.id,
                        quoted(&row)
                    )),
                    Some(row) => {
                        self.state.tasks.notices.stop_result(&self.turn.id, task_id);
                        let facts = self.facts(&row).await;
                        let tail = row.final_tail.clone().unwrap_or_default();
                        let out = if tail.is_empty() {
                            String::new()
                        } else {
                            format!(
                                " Its last output:\n{}",
                                output_block(&row.id, &tail, max / 2)
                            )
                        };
                        Ok(format!(
                            "Background task {} {} {}.{out}",
                            row.id,
                            quoted(&row),
                            describe(&row, &facts)
                        ))
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
