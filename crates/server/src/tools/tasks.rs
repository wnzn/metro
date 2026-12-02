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
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::db::{Activity, Author, Db, actor, kind, now_ms};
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
                "Run a command from the workspace root. Returns the task ID and any initial \
                 output, or the exit status if it already ended."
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
    /// Only non-identifying arguments, even if access is revoked before the
    /// activity write. A cursor, task ID or label may come from a prior read.
    fn recorded(&self) -> Value {
        match self {
            Call::Start { command, .. } => json!({"command_bytes": command.len()}),
            Call::List { all, .. } => json!({"state": if *all { "all" } else { "running" }}),
            Call::Output { max, .. } => json!({"max_bytes": max}),
            Call::Stop { .. } => json!({}),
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
        return Err(format!(
            "unknown argument {}",
            quoted_data(&truncate(extra, 80))
        ));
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

/// Angle syntax and invisible formatting must never look like Metro's
/// delimiters or alter how surrounding text reads.
fn escape_data(text: &str, multiline: bool) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => out.push_str(r"\u003c"),
            '>' => out.push_str(r"\u003e"),
            c if escape_control(c, multiline) => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn escape_control(c: char, multiline: bool) -> bool {
    wire::is_format_char(c) || (c.is_control() && !(multiline && matches!(c, '\t' | '\n')))
}

/// Untrusted task output, within `max` bytes including both delimiters.
/// If even the delimiters won't fit, no block is emitted. Lane L6's
/// `task_turn` uses the same framing for tails.
pub fn output_block(task_id: &str, text: &str, max: usize) -> String {
    if !wire::valid_task_id(task_id) {
        return String::new();
    }
    let open = format!("<task-output id=\"{task_id}\">\n");
    let close = "\n</task-output>";
    let Some(room) = max.checked_sub(open.len() + close.len()) else {
        return String::new();
    };
    let body = escape_data(text, true);
    if body.len() <= room {
        return format!("{open}{body}{close}");
    }
    let marker = "[Earlier output omitted from this result]\n";
    let Some(mut available) = room.checked_sub(marker.len()) else {
        return String::new();
    };
    // Cut on a source character boundary so an escape isn't cut in half.
    let mut start = text.len();
    for (i, c) in text.char_indices().rev() {
        let len = match c {
            '<' | '>' => 6,
            c if escape_control(c, true) => format!("\\u{{{:x}}}", c as u32).len(),
            c => c.len_utf8(),
        };
        let Some(left) = available.checked_sub(len) else {
            break;
        };
        available = left;
        start = i;
    }
    let kept = escape_data(&text[start..], true);
    format!("{open}{marker}{kept}{close}")
}

fn with_output(header: &str, task_id: &str, text: &str, max: usize) -> String {
    let block = output_block(task_id, text, max.saturating_sub(header.len() + 1));
    if block.is_empty() {
        metro_runner_ext::clip(
            &format!("{header} [Output not shown: result size limit.]"),
            max,
        )
        .to_owned()
    } else {
        format!("{header}\n{block}")
    }
}

fn quoted_data(text: &str) -> String {
    escape_data(
        &serde_json::to_string(text).expect("string serialization"),
        false,
    )
}

fn quoted(t: &TaskRow) -> String {
    quoted_data(&t.title())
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
    starter_member: bool,
    stopped_by: Option<String>,
}

fn facts_in(conn: &Connection, t: &TaskRow) -> anyhow::Result<Facts> {
    if crate::scope::Scope::is_chat_id(&t.space_id) {
        // A Chat's task: the conversation it started in, started by the
        // Chat's owner, who is always there.
        let (room, thread) =
            crate::scope::chat_conversation_name_in(conn, &t.space_id, &t.room_id)?;
        let stopped_by = match t.stop_reason.as_deref() {
            Some(reason::PERSON) => t
                .stop_by_user
                .as_deref()
                .map(|u| crate::tasks::display_name_in(conn, u))
                .transpose()?,
            Some(reason::AGENT) => Some("Metro".to_owned()),
            _ => None,
        };
        return Ok(Facts {
            room,
            thread,
            agent: None,
            started_by: crate::tasks::display_name_in(conn, &t.started_by)?,
            starter_member: true,
            stopped_by,
        });
    }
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
        starter_member: conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM space_members WHERE space_id = ?1 AND user_id = ?2)",
            params![t.space_id, t.started_by],
            |r| r.get(0),
        )?,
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
    let by = |f: &Facts| {
        f.stopped_by
            .as_deref()
            .map_or_else(|| "someone".to_owned(), quoted_data)
    };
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
        Some(name) if f.thread => format!("thread {}", quoted_data(name)),
        Some(name) => format!("#{}", quoted_data(name)),
        None => "a deleted room".to_owned(),
    };
    let start = t.started_at.unwrap_or(t.created_at);
    let ran = runtime(t.ended_at.unwrap_or(now) - start);
    format!(
        "- {} {}: {} · {place} · {} · started by {}{} · {} {ran} · {output_bytes} bytes of output",
        t.id,
        quoted(t),
        describe(t, f),
        f.agent
            .as_deref()
            .map_or_else(|| "a deleted agent".to_owned(), quoted_data),
        quoted_data(&f.started_by),
        if f.starter_member {
            ""
        } else {
            " (left the Space)"
        },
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
#[derive(Debug)]
struct Failure {
    text: String,
}

struct Collected {
    text: String,
    task_ids: Vec<String>,
    terminal_stop: Option<String>,
}

impl Collected {
    fn one(text: String, task_id: String) -> Self {
        Self {
            text,
            task_ids: vec![task_id],
            terminal_stop: None,
        }
    }
}

impl Failure {
    fn other(text: impl Into<String>) -> Self {
        Failure { text: text.into() }
    }
}

type Assignment = (String, i64);

#[derive(Debug)]
struct AccessChanged;

impl std::fmt::Display for AccessChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("background task access changed (room access, agent tools or runner)")
    }
}

impl std::error::Error for AccessChanged {}

fn boundary_error(e: anyhow::Error, operation: &'static str) -> Failure {
    if e.is::<AccessChanged>() {
        Failure::other(AccessChanged.to_string())
    } else {
        tracing::error!(error = %format!("{e:#}"), operation, "background task tool");
        Failure::other(format!("Metro couldn't {operation}"))
    }
}

impl TaskBinding {
    async fn call(&self, tool: TaskTool, args: Value) -> Result<ToolOutput, ToolExecutionError> {
        self.call_before_delivery(tool, args, std::future::ready(()))
            .await
    }

    async fn call_before_delivery(
        &self,
        tool: TaskTool,
        args: Value,
        before_delivery: impl Future<Output = ()>,
    ) -> Result<ToolOutput, ToolExecutionError> {
        let call = parse(tool, &args).map_err(ToolExecutionError::invalid_args)?;
        let assignment = self
            .access(None, None)
            .await
            .map_err(|f| ToolExecutionError::permission_denied(f.text))?;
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
            Call::Start { command, label } => self.start(command, label, max, &assignment).await,
            Call::List { all, cursor } => self.list(all, cursor.as_deref(), max, &assignment).await,
            Call::Output {
                task_id,
                offset,
                max: bytes,
            } => self
                .output(&task_id, offset, bytes, max, &assignment)
                .await
                .map(|text| Collected::one(text, task_id)),
            Call::Stop { task_id } => self.stop(&task_id, max, &assignment).await,
        };
        let (author, text) = match &result {
            Ok(_) => (
                if matches!(tool, TaskTool::Start | TaskTool::Output) {
                    actor::RUNNER
                } else {
                    actor::SYSTEM
                },
                format!("{} ok", tool.event_name()),
            ),
            Err(_) => (actor::SYSTEM, format!("{} failed", tool.event_name())),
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
            Ok(collected) => {
                before_delivery.await;
                self.check_delivery(assignment, collected.task_ids)
                    .await
                    .map_err(|f| ToolExecutionError::permission_denied(f.text))?;
                // Only the terminal outcome we are actually returning can
                // replace a stop notice. No suppression on a revoked grant
                // or a still-ending result, and no await after this point.
                if let Some(task_id) = collected.terminal_stop {
                    self.state
                        .tasks
                        .notices
                        .stop_result(&self.turn.id, &task_id);
                }
                Ok(ToolOutput::text(collected.text))
            }
            Err(f) => Err(ToolExecutionError::other(format!(
                "{} failed: {}",
                tool.event_name(),
                f.text
            ))),
        }
    }

    async fn check_delivery(
        &self,
        assignment: Assignment,
        task_ids: Vec<String>,
    ) -> Result<(), Failure> {
        let b = self.clone();
        self.state
            .db
            .call(move |db| {
                let mut conn = db.lock();
                let tx = conn.transaction()?;
                b.access_in(&tx, Some(&assignment))?;
                for id in task_ids {
                    if crate::tasks::get_in_space(&tx, &b.space_id, &id)?.is_none() {
                        return Err(AccessChanged.into());
                    }
                }
                Ok(())
            })
            .await
            .map_err(|e| boundary_error(e, "check background task delivery"))
    }

    /// Run inside the operation's transaction, not on separate snapshots.
    fn access_in(
        &self,
        conn: &Connection,
        expected: Option<&Assignment>,
    ) -> anyhow::Result<Assignment> {
        let sid = &self.space_id;
        let user = self.initiator.id.as_deref().ok_or(AccessChanged)?;
        if crate::scope::Scope::is_chat_id(sid) {
            // Your Chat: you own this conversation, and the runner,
            // folder, switch, shell policy and the organization-runner rule
            // all still allow background tasks.
            if crate::scope::chat_conversation_in(conn, sid, &self.room_id)?.as_deref()
                != Some(user)
            {
                return Err(AccessChanged.into());
            }
            match crate::chat_tools::resolve_in(conn, user)? {
                crate::chat_tools::Access::Ready(o) if o.scope == *sid && o.tasks => {}
                _ => return Err(AccessChanged.into()),
            }
            let assignment = crate::tasks::assignment_in(conn, sid)?.ok_or(AccessChanged)?;
            if expected.is_some_and(|bound| bound != &assignment) {
                return Err(AccessChanged.into());
            }
            return Ok(assignment);
        }
        if !Db::room_member_in(conn, sid, &self.room_id, user)?
            || !crate::space_agents::get_in(conn, sid, &self.agent_id)?
                .is_some_and(|a| a.allows(crate::space_agents::TASKS_TOOL))
        {
            return Err(AccessChanged.into());
        }
        let assignment = crate::tasks::assignment_in(conn, sid)?.ok_or(AccessChanged)?;
        if expected.is_some_and(|bound| bound != &assignment)
            || crate::runner_caps::tasks_support_in(conn, sid)?.0 != TasksSupport::Supported
        {
            return Err(AccessChanged.into());
        }
        Ok(assignment)
    }

    async fn access(
        &self,
        expected: Option<&Assignment>,
        task_id: Option<&str>,
    ) -> Result<Assignment, Failure> {
        let b = self.clone();
        let expected = expected.cloned();
        let task_id = task_id.map(str::to_owned);
        self.state
            .db
            .call(move |db| {
                let mut conn = db.lock();
                let tx = conn.transaction()?;
                let assignment = b.access_in(&tx, expected.as_ref())?;
                let found = match task_id {
                    Some(id) => crate::tasks::get_in_space(&tx, &b.space_id, &id)?.is_some(),
                    None => true,
                };
                Ok(found.then_some(assignment))
            })
            .await
            .map_err(|e| boundary_error(e, "check background task access"))?
            .ok_or_else(|| Failure::other("no such task in this Space"))
    }

    fn user(&self) -> String {
        self.initiator.id.clone().unwrap_or_default()
    }

    async fn start(
        &self,
        command: String,
        label: Option<String>,
        max: usize,
        assignment: &Assignment,
    ) -> Result<Collected, Failure> {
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
            .map_err(|why| Failure::other(format!("not run: {}", quoted_data(&why))))?;
        if fence != assignment.1 {
            return Err(Failure::other(AccessChanged.to_string()));
        }
        // A claim takes the same DB write lock before touching the queue.
        // Queue failure rolls back insertion; commit failure drops the waiter
        // and abandons the job before a claim can see it.
        let b = self.clone();
        let expected = assignment.clone();
        let pending = self
            .state
            .db
            .call(move |db| {
                let mut conn = db.lock();
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                b.access_in(&tx, Some(&expected))?;
                let new = NewTask {
                    space_id: b.space_id.clone(),
                    room_id: b.room_id.clone(),
                    started_by: b.user(),
                    agent_id: b.agent_id.clone(),
                    run_id: b.turn.id.clone(),
                    label,
                    command,
                    expected_fence: Some(fence),
                };
                let Inserted::Task { id, runner_key, .. } =
                    crate::tasks::insert_starting_in(&tx, &new)?
                else {
                    return Err(AccessChanged.into());
                };
                let version =
                    crate::db::read_runner_queue_version(&tx, &b.space_id)?.ok_or(AccessChanged)?;
                let args = wire::StartArgs {
                    task_id: id.clone(),
                    command: new.command,
                    label: new.label,
                }
                .to_value();
                let waiter = b.state.jobs.enqueue_leased(
                    &b.space_id,
                    version,
                    wire::START_JOB,
                    args,
                    None,
                )?;
                tx.commit()?;
                Ok((id, runner_key, waiter))
            })
            .await;
        let (task_id, runner_key, waiter) = match pending {
            Ok(value) => value,
            Err(e) => {
                if let Some(e) = e.downcast_ref::<JobError>() {
                    self.state
                        .monitor_space(&self.space_id, crate::monitoring::Code::from(e))
                        .await;
                    return Err(Failure::other(e.to_string()));
                }
                return Err(boundary_error(e, "queue the background task"));
            }
        };
        let outcome = waiter.await;
        let parsed = match outcome {
            Ok(o) if o.ok => StartResult::parse(o.output.as_bytes())
                .map_err(|_| "the runner's answer was unusable".to_owned()),
            Ok(_) => Err("the runner reported that the task could not start".to_owned()),
            Err(e) => {
                self.state
                    .monitor_space(&self.space_id, crate::monitoring::Code::from(&e))
                    .await;
                Err(match e {
                    JobError::NotClaimed => quoted_data(
                        &crate::runners::not_claimed_reason(&self.state, &self.space_id).await,
                    ),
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
        // Keep the job's own tail until reconciliation accepts the result.
        // An earlier running report can already have cached no tail.
        let start_tail = result.tail.clone();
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
        self.access(Some(assignment), None).await?;
        match started {
            crate::tasks::Started::Running(row) => {
                // The live byte count can advance without updating its
                // tail, so it cannot establish that the cached tail is newer.
                let tail = if start_tail.is_empty() {
                    self.state
                        .tasks
                        .live_output(&row.runner_key, &row.id)
                        .and_then(|(tail, _)| tail)
                        .unwrap_or_default()
                } else {
                    start_tail
                };
                let header = format!(
                    "Started background task {} {}: {}.",
                    row.id,
                    quoted(&row),
                    quoted_data(&echo(&row.command))
                );
                let text = if tail.is_empty() {
                    metro_runner_ext::clip(&format!("{header} No output yet."), max).to_owned()
                } else {
                    with_output(&format!("{header} First output:"), &row.id, &tail, max)
                };
                Ok(Collected::one(text, row.id))
            }
            crate::tasks::Started::Ended(row) => {
                let facts = self.facts(&row).await;
                let tail = row.final_tail.clone().unwrap_or_default();
                let header = format!(
                    "Background task {} {} already ended: {}. Its output:",
                    row.id,
                    quoted(&row),
                    describe(&row, &facts)
                );
                Ok(Collected::one(
                    with_output(&header, &row.id, &tail, max),
                    row.id,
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
    async fn list(
        &self,
        all: bool,
        cursor: Option<&str>,
        max: usize,
        assignment: &Assignment,
    ) -> Result<Collected, Failure> {
        let (sid, here) = (self.space_id.clone(), self.room_id.clone());
        let after = cursor.and_then(crate::tasks::Cursor::parse);
        let st = self.state.clone();
        let b = self.clone();
        let expected = assignment.clone();
        let filter = if all {
            crate::tasks::ListFilter::All
        } else {
            crate::tasks::ListFilter::Live
        };
        let page = self
            .state
            .db
            .call(move |db| {
                let mut conn = db.lock();
                let tx = conn.transaction()?;
                b.access_in(&tx, Some(&expected))?;
                model_list_page(
                    &tx,
                    &st.tasks,
                    ListPage {
                        sid: &sid,
                        here: &here,
                        filter,
                        after,
                        max,
                    },
                )
            })
            .await
            .map_err(|e| boundary_error(e, "list background tasks"))?;
        page.ok_or_else(|| Failure::other(
            "the next complete task row and its continuation don't fit; retry with a larger tool result budget",
        ))
    }

    async fn output(
        &self,
        task_id: &str,
        offset: Option<u64>,
        bytes: u32,
        max: usize,
        assignment: &Assignment,
    ) -> Result<String, Failure> {
        if !wire::valid_task_id(task_id) {
            return Err(Failure::other("no such task in this Space"));
        }
        // Check before asking and again inside L4's admission transaction,
        // using the same assignment and live reader policy.
        self.access(Some(assignment), Some(task_id)).await?;
        let binding = self.clone();
        let expected = assignment.clone();
        let read = crate::tasks::read_output_checked(
            &self.state,
            &self.space_id,
            task_id,
            offset,
            bytes,
            move |conn| binding.access_in(conn, Some(&expected)).map(drop),
        )
        .await
        .map_err(|e| boundary_error(e, "read the task's output"))?;
        // An admitted read can still lose authorization while it waits.
        self.access(Some(assignment), Some(task_id)).await?;
        render_read(task_id, read, max).map(|text| metro_runner_ext::clip(&text, max).to_owned())
    }

    async fn stop(
        &self,
        task_id: &str,
        max: usize,
        assignment: &Assignment,
    ) -> Result<Collected, Failure> {
        if !wire::valid_task_id(task_id) {
            return Err(Failure::other("no such task in this Space"));
        }
        let by = Stopper::Agent {
            run_id: self.turn.id.clone(),
            agent_id: self.agent_id.clone(),
            initiator: self.user(),
        };
        let b = self.clone();
        let expected = assignment.clone();
        let tid = task_id.to_owned();
        let outcome = self
            .state
            .db
            .call(move |db| {
                let mut conn = db.lock();
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                b.access_in(&tx, Some(&expected))?;
                let out = crate::tasks::request_stop_in(&tx, &b.space_id, &tid, &by)?;
                tx.commit()?;
                Ok(out)
            })
            .await
            .map_err(|e| boundary_error(e, "record the stop"))?;
        let collected = |text: String, terminal: bool| {
            let mut result = Collected::one(
                metro_runner_ext::clip(&text, max).to_owned(),
                task_id.to_owned(),
            );
            result.terminal_stop = terminal.then(|| task_id.to_owned());
            result
        };
        match outcome {
            StopOutcome::NotFound => Err(Failure::other("no such task in this Space")),
            StopOutcome::Ended(s) => {
                let text = format!(
                    "Background task {task_id} had already ended ({}).",
                    s.as_str()
                );
                let complete = text.len() <= max;
                Ok(collected(text, complete))
            }
            StopOutcome::Stopping | StopOutcome::AlreadyStopping => {
                let row = crate::tasks::wait_ended(&self.state, &self.space_id, task_id, STOP_WAIT)
                    .await
                    .map_err(|e| boundary_error(e, "read the stop result"))?;
                self.access(Some(assignment), Some(task_id)).await?;
                match row {
                    None => Err(Failure::other("no such task in this Space")),
                    Some(row) if row.state.is_live() => Ok(collected(
                        format!(
                            "Stop requested for background task {} {}; it is still ending.",
                            row.id,
                            quoted(&row)
                        ),
                        false,
                    )),
                    Some(row) => {
                        let facts = self.facts(&row).await;
                        let header = format!(
                            "Background task {} {} {}.",
                            row.id,
                            quoted(&row),
                            describe(&row, &facts)
                        );
                        let complete = header.len() <= max;
                        let text = match row.final_tail.as_deref().filter(|t| !t.is_empty()) {
                            Some(tail) => with_output(
                                &format!("{header} Its last output:"),
                                &row.id,
                                tail,
                                max,
                            ),
                            None => header,
                        };
                        Ok(collected(text, complete))
                    }
                }
            }
        }
    }
}

struct ListPage<'a> {
    sid: &'a str,
    here: &'a str,
    filter: crate::tasks::ListFilter,
    after: Option<crate::tasks::Cursor>,
    max: usize,
}

/// Return whole rows only. Each one-row query supplies the trusted cursor
/// immediately after that row, in the same traversal and DB read snapshot.
/// `None` means the very first row would not fit; do not advance the cursor.
fn model_list_page(
    conn: &Connection,
    tasks: &crate::tasks::Tasks,
    page: ListPage<'_>,
) -> anyhow::Result<Option<Collected>> {
    let (what, state) = if page.filter == crate::tasks::ListFilter::All {
        ("background tasks (running, then recently ended)", "all")
    } else {
        ("running background tasks", "running")
    };
    let continuing = page.after.is_some();
    let mut text = if continuing {
        format!("More {what} in this Space:")
    } else {
        format!("{} in this Space:", capitalized(what))
    };
    let mut after = page.after;
    let mut footer = String::new();
    let mut task_ids = Vec::new();
    let now = now_ms();
    for _ in 0..crate::tasks::PAGE_DEFAULT {
        let (rows, next) = crate::tasks::list_page_in(
            conn,
            page.sid,
            page.filter,
            Some(page.here),
            after.as_ref(),
            1,
        )?;
        let Some(row) = rows.into_iter().next() else {
            footer.clear();
            break;
        };
        let bytes = if row.state.is_live() {
            tasks
                .live_output(&row.runner_key, &row.id)
                .map_or(row.output_bytes, |(_, bytes)| bytes as i64)
        } else {
            row.output_bytes
        };
        let line = list_line(&row, &facts_in(conn, &row)?, bytes, now);
        let candidate_footer = next.as_ref().map_or_else(String::new, |c| {
            format!("\nMore tasks follow: call workspace_task_list with state \"{state}\" and cursor \"{}\".", c.encode())
        });
        if text.len() + 1 + line.len() + candidate_footer.len() > page.max {
            if task_ids.is_empty() {
                return Ok(None);
            }
            break;
        }
        text.push('\n');
        text.push_str(&line);
        task_ids.push(row.id);
        footer = candidate_footer;
        after = next;
        if after.is_none() {
            break;
        }
    }
    if task_ids.is_empty() {
        let more = if continuing { " more" } else { "" };
        text =
            metro_runner_ext::clip(&format!("No{more} {what} in this Space."), page.max).to_owned();
    } else {
        text.push_str(&footer);
    }
    Ok(Some(Collected {
        text,
        task_ids,
        terminal_stop: None,
    }))
}

fn render_read(task_id: &str, read: ReadOutcome, max: usize) -> Result<String, Failure> {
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
                format!(" The first {dropped} bytes are gone (the runner keeps the last 1 MiB).")
            } else {
                String::new()
            };
            let header = format!(
                "Task {task_id} ({}): runner read bytes {from}..{to} of {total}.{gone}",
                state.as_str()
            );
            with_output(&header, task_id, &text, max)
        }
        ReadOutcome::Stored {
            tail,
            state,
            output_bytes,
        } => match tail.filter(|t| !t.is_empty()) {
            Some(t) => with_output(
                &format!(
                    "The runner did not provide task {task_id}'s output ({}); \
                        showing Metro's saved tail ({output_bytes} total runner bytes):",
                    state.as_str()
                ),
                task_id,
                &t,
                max,
            ),
            None => format!(
                "The runner did not provide task {task_id}'s output ({}), and Metro stored \
                     none ({output_bytes} bytes in total).",
                state.as_str()
            ),
        },
    })
}

#[cfg(test)]
mod tests;
