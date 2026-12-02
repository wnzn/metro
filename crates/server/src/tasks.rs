//! Background tasks: shell commands an agent starts on the Space's runner
//! that keep running after the run (design: `docs/design/background-tasks.md`,
//! §1, §3.6, §5.1, §5.2 and §6).
//!
//! - **Storage** (`runner_tasks`): one row per task, from `starting` through
//!   `running` and `stopping` to an ended state (`exited`, `stopped`,
//!   `lost`). A row is bound to the runner credential that serves its Space
//!   (`runner_key`) and to the Space's assignment fence
//!   (`spaces.runner_drop_before`) when it started.
//! - **The task channel** (`POST /v1/runner/tasks`, runner credential): each
//!   report is a full list of what the runner holds; [`reconcile_in`]
//!   compares it with the rows and answers what to stop, forget and read.
//!   Bad entries are refused one by one (they go in `stop` + `forget`), so a
//!   whole report is refused (`400`, `413`) only when it can't be read at
//!   all; a runner then stops everything (fail closed).
//! - **Lost**: a report from a new runner instance, a report that omits a
//!   task the same instance registered, or no report for [`LOST_AFTER_MS`]
//!   (checked by the sweeper every [`SWEEP_EVERY`]).
//! - **People** (`GET /v1/spaces/{sid}/tasks`, `POST .../tasks/{tid}/stop`):
//!   any current member sees and stops the Space's tasks; outsiders and
//!   unknown ids get 404; no admin bypass. Nothing here calls a model.
//! - **Hooks**, each in its caller's transaction: Space deleted
//!   ([`space_deleted`]), room or thread deleted ([`room_deleted`]), the
//!   assignment fence moved ([`assignment_changed_in`]). A member leaving
//!   changes nothing: their tasks keep running, any member can stop them, and
//!   when one ends the room gets a note instead of a wake ([`end_in`]).
//! - **Ended tasks** are listed for `ended_tasks_visible_hours` and deleted
//!   after `ended_tasks_kept_days` ([`crate::admin_settings`]).
//!
//! Output tails of live tasks are kept in memory only ([`Tasks`]); an ended
//! row keeps its `final_tail` (at most [`wire::TAIL_BYTES`]).
//!
//! Waking the agent is `crate::task_wakes` (lane L6): every end that should
//! wake it calls [`wake_in`] inside the ending transaction, and after commit
//! [`Tasks::ended`] fires. The `task_ended` event is written here.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit},
};
use metro_runner_ext::tasks::{
    self as wire, Ended, EndedHow, EndedReason, OrdersResponse, ReadAnswer, ReadOrder,
    ReportedState, ReportedTask, StartResult, StartState, TaskOrders,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, broadcast, oneshot};

use crate::AppState;
use crate::api::{ApiError, ApiResult, db};
use crate::auth::{Human, Runner, RunnerCredential};
use crate::db::{Addressed, Author, Db, ThreadGone, actor, kind, now_ms, rfc3339_utc};

pub(crate) mod paging;
mod terminal_receipts;

/// No report from a runner key for this long: its running tasks are lost
/// (`runner_unreachable`). Fixed (owner decision), the same as the runner
/// online window.
pub const LOST_AFTER_MS: i64 = crate::updates::ONLINE_WINDOW_MS;
/// How often a runner key's report time is written to the database when
/// nothing changed.
const REPORT_WRITE_EVERY_MS: i64 = 30_000;
/// How often the sweeper runs.
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);
/// A live task whose runner hasn't reported for this long shows "Runner
/// offline" (computed at read time, never stored).
pub const OFFLINE_AFTER_MS: i64 = 15_000;
/// A start that never reached the runner is deleted this long after the
/// start job's lease (claim and run timeouts).
const START_GRACE_MS: i64 = 60_000;
/// How long `workspace_task_output` waits for the runner's answer.
pub const READ_WAIT: Duration = Duration::from_secs(10);
/// Read orders waiting for one runner key at once; more fall back to the
/// stored tail.
const MAX_QUEUED_READS: usize = 64;
/// The command in a `task_ended` event, in bytes.
const EVENT_COMMAND_BYTES: usize = 2_000;
/// The output tail in a `task_ended` event, in bytes.
const EVENT_TAIL_BYTES: usize = 2_048;
/// A title made from a command, in bytes.
const TITLE_BYTES: usize = 60;

pub(crate) fn init(conn: &Connection) -> rusqlite::Result<()> {
    drop_spaces_reference(conn)?;
    init_tables(conn)?;
    paging::init(conn)?;
    terminal_receipts::init(conn)?;
    // Added during 0.7.4 development: databases that already have the
    // table gain them.
    for column in [
        "start_ack",
        "final_tail_confirmed",
        "created_rev",
        "ended_rev",
    ] {
        let present: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('runner_tasks') WHERE name = ?1)",
            [column],
            |r| r.get(0),
        )?;
        if !present {
            conn.execute_batch(&format!(
                "ALTER TABLE runner_tasks ADD COLUMN {column} INTEGER NOT NULL DEFAULT 0"
            ))?;
            if column == "start_ack" {
                // Earlier dev builds used instance as their only sign of a
                // confirmed start. Preserve their live rows on upgrade.
                conn.execute(
                    "UPDATE runner_tasks SET start_ack = 1 WHERE instance IS NOT NULL",
                    [],
                )?;
            }
        }
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS runner_task_revision (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1), revision INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO runner_task_revision VALUES (1, 0);
         CREATE TRIGGER IF NOT EXISTS runner_task_created AFTER INSERT ON runner_tasks BEGIN
             UPDATE runner_task_revision SET revision = revision + 1;
             UPDATE runner_tasks SET created_rev = (SELECT revision FROM runner_task_revision)
             WHERE id = NEW.id;
         END;
         CREATE TRIGGER IF NOT EXISTS runner_task_ended AFTER UPDATE OF ended_at ON runner_tasks
         WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL BEGIN
             UPDATE runner_task_revision SET revision = revision + 1;
             UPDATE runner_tasks SET ended_rev = (SELECT revision FROM runner_task_revision)
             WHERE id = NEW.id;
         END;",
    )
}

/// 0.7.5: a task may belong to a Chat scope, which has no row in `spaces`.
/// A database that has the table with its old `REFERENCES spaces` gets it
/// rebuilt without that, once: the stored statement is used as is (so every
/// column the later migrations added, and every `CHECK`, survives), the rows
/// are copied, and the indexes and triggers are made again by `init`.
fn drop_spaces_reference(conn: &Connection) -> rusqlite::Result<()> {
    let ddl: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'runner_tasks'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(ddl) = ddl.filter(|d| d.contains("REFERENCES spaces")) else {
        return Ok(());
    };
    let upgrade_error =
        |m: &str| rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(1), Some(m.to_owned()));
    let new_ddl = ddl
        .replacen("runner_tasks", "runner_tasks_unreferenced", 1)
        .replace(" REFERENCES spaces (id)", "")
        .replace(" REFERENCES spaces(id)", "");
    if new_ddl.contains("REFERENCES spaces") {
        return Err(upgrade_error("unexpected runner_tasks definition"));
    }
    let foreign_keys: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    // Inside a transaction the pragma is a no-op, and dropping the table with
    // foreign keys on would delete the wakes that follow its rows: refuse.
    let off: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
    if off != 0 {
        return Err(upgrade_error(
            "cannot rebuild runner_tasks inside a transaction",
        ));
    }
    let rebuilt = conn
        .execute_batch(&format!(
            "BEGIN IMMEDIATE;
             {new_ddl};
             INSERT INTO runner_tasks_unreferenced SELECT * FROM runner_tasks;
             DROP TABLE runner_tasks;
             ALTER TABLE runner_tasks_unreferenced RENAME TO runner_tasks;"
        ))
        .and_then(|()| {
            let broken: i64 = conn.query_row(
                "SELECT COUNT(*) FROM pragma_foreign_key_check WHERE parent = 'runner_tasks'",
                [],
                |r| r.get(0),
            )?;
            if broken == 0 {
                conn.execute_batch("COMMIT;")
            } else {
                Err(upgrade_error("rebuilding runner_tasks broke a reference"))
            }
        });
    if rebuilt.is_err() && !conn.is_autocommit() {
        let _ = conn.execute_batch("ROLLBACK;");
    }
    conn.execute_batch(&format!("PRAGMA foreign_keys = {foreign_keys};"))?;
    rebuilt
}

fn init_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS runner_tasks (
             id             TEXT PRIMARY KEY NOT NULL,
             -- A Space id, or a Chat scope id (`c-...`): the origin
             -- conversation is `room_id` (a Chat's thread id, or `main`).
             -- No reference to `spaces`: a Chat scope isn't one.
             space_id       TEXT NOT NULL,
             room_id        TEXT NOT NULL,
             started_by     TEXT NOT NULL,
             agent_id       TEXT NOT NULL,
             run_id         TEXT NOT NULL,
             label          TEXT,
             command        TEXT NOT NULL,
             runner_key     TEXT NOT NULL,
             fence          INTEGER NOT NULL,
             instance       TEXT,
             reg_gen        INTEGER,
             state          TEXT NOT NULL CHECK (state IN
                              ('starting','running','stopping','exited','stopped','lost')),
             exit_code      INTEGER,
             signal         INTEGER,
             stop_reason    TEXT,
             stop_by_user   TEXT,
             stop_by_run    TEXT,
             stop_by_agent  TEXT,
             output_bytes   INTEGER NOT NULL DEFAULT 0,
             final_tail     TEXT,
             created_at     INTEGER NOT NULL,
             started_at     INTEGER,
             ended_at       INTEGER,
             -- The start job's result was processed (the start tool told the
             -- agent what happened); until then a reported end waits.
             start_ack      INTEGER NOT NULL DEFAULT 0,
             -- `final_tail` came from the runner's end report, not the last
             -- running tail Metro happened to hold.
             final_tail_confirmed INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS runner_tasks_space ON runner_tasks (space_id, state, created_at);
         CREATE INDEX IF NOT EXISTS runner_tasks_runner ON runner_tasks (runner_key, state);
         -- When each runner key last reported, shared by every server
         -- process on this database (written at most every
         -- REPORT_WRITE_EVERY_MS, and on every state change), so a process
         -- that no longer receives reports doesn't think the runner is gone.
         CREATE TABLE IF NOT EXISTS runner_task_reports (
             runner_key  TEXT PRIMARY KEY NOT NULL,
             instance    TEXT NOT NULL,
             reported_at INTEGER NOT NULL
         );",
    )
}

// ---------------------------------------------------------------------------
// States and reasons
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TaskState {
    Starting,
    Running,
    Stopping,
    Exited,
    Stopped,
    Lost,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Starting => "starting",
            TaskState::Running => "running",
            TaskState::Stopping => "stopping",
            TaskState::Exited => "exited",
            TaskState::Stopped => "stopped",
            TaskState::Lost => "lost",
        }
    }

    pub fn parse(s: &str) -> Option<TaskState> {
        Some(match s {
            "starting" => TaskState::Starting,
            "running" => TaskState::Running,
            "stopping" => TaskState::Stopping,
            "exited" => TaskState::Exited,
            "stopped" => TaskState::Stopped,
            "lost" => TaskState::Lost,
            _ => return None,
        })
    }

    /// Starting, running or stopping.
    pub fn is_live(self) -> bool {
        matches!(
            self,
            TaskState::Starting | TaskState::Running | TaskState::Stopping
        )
    }
}

const LIVE: &str = "('starting', 'running', 'stopping')";
const ENDED: &str = "('exited', 'stopped', 'lost')";

/// `stop_reason` values: why a task was `stopped` or `lost`.
pub mod reason {
    /// Stopped: a person pressed Stop.
    pub const PERSON: &str = "person";
    /// Stopped: an agent's `workspace_task_stop`.
    pub const AGENT: &str = "agent";
    /// Stopped: the Space's runner assignment changed (detach, replace,
    /// revoke, runner deleted).
    pub const RUNNER_CHANGED: &str = "runner_changed";
    /// Stopped: the runner shut down.
    pub const RUNNER_SHUTDOWN: &str = "runner_shutdown";
    /// Lost: a new runner instance reported.
    pub const RUNNER_RESTARTED: &str = "runner_restarted";
    /// Lost: no report for `LOST_AFTER_MS`.
    pub const RUNNER_UNREACHABLE: &str = "runner_unreachable";
    /// Lost: the runner no longer has it, or couldn't account for it.
    pub const RUNNER_LOST: &str = "runner_lost";
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRow {
    pub id: String,
    pub space_id: String,
    /// The room or thread it was started in.
    pub room_id: String,
    /// Stable id of the person who started the run that started it.
    pub started_by: String,
    pub agent_id: String,
    /// The run that started it.
    pub run_id: String,
    pub label: Option<String>,
    pub command: String,
    pub runner_key: String,
    pub fence: i64,
    pub instance: Option<String>,
    pub reg_gen: Option<i64>,
    pub state: TaskState,
    pub exit_code: Option<i64>,
    pub signal: Option<i64>,
    pub stop_reason: Option<String>,
    pub stop_by_user: Option<String>,
    pub stop_by_run: Option<String>,
    pub stop_by_agent: Option<String>,
    pub output_bytes: i64,
    pub final_tail: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    /// The start job's result was processed.
    pub start_ack: bool,
    /// `final_tail` is the runner's own final tail (not provisional).
    pub final_tail_confirmed: bool,
}

impl TaskRow {
    /// A report's generation is the scan cutoff, not permission to affect a
    /// later registration of the same task. The start result, not an early
    /// running observation, supplies the exact registration generation.
    fn registered_by(&self, instance: &str, generation: u64) -> bool {
        self.start_ack
            && self.instance.as_deref() == Some(instance)
            && self.reg_gen.is_some_and(|g| g as u64 <= generation)
    }
}

const COLUMNS: &str = "id, space_id, room_id, started_by, agent_id, run_id, label, command, \
     runner_key, fence, instance, reg_gen, state, exit_code, signal, stop_reason, stop_by_user, \
     stop_by_run, stop_by_agent, output_bytes, final_tail, created_at, started_at, ended_at, \
     start_ack, final_tail_confirmed";

fn row_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRow> {
    let state: String = r.get(12)?;
    Ok(TaskRow {
        id: r.get(0)?,
        space_id: r.get(1)?,
        room_id: r.get(2)?,
        started_by: r.get(3)?,
        agent_id: r.get(4)?,
        run_id: r.get(5)?,
        label: r.get(6)?,
        command: r.get(7)?,
        runner_key: r.get(8)?,
        fence: r.get(9)?,
        instance: r.get(10)?,
        reg_gen: r.get(11)?,
        state: TaskState::parse(&state).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                12,
                rusqlite::types::Type::Text,
                format!("unknown task state {state}").into(),
            )
        })?,
        exit_code: r.get(13)?,
        signal: r.get(14)?,
        stop_reason: r.get(15)?,
        stop_by_user: r.get(16)?,
        stop_by_run: r.get(17)?,
        stop_by_agent: r.get(18)?,
        output_bytes: r.get(19)?,
        final_tail: r.get(20)?,
        created_at: r.get(21)?,
        started_at: r.get(22)?,
        ended_at: r.get(23)?,
        start_ack: r.get(24)?,
        final_tail_confirmed: r.get(25)?,
    })
}

impl TaskRow {
    /// The label, or else the command's first line (clipped).
    pub fn title(&self) -> String {
        match &self.label {
            Some(l) => l.clone(),
            None => {
                let first = self.command.trim().lines().next().unwrap_or("").trim();
                let clipped = metro_runner_ext::clip(first, TITLE_BYTES);
                if clipped.len() < first.len() {
                    format!("{clipped}…")
                } else {
                    clipped.to_owned()
                }
            }
        }
    }
}

pub(crate) fn get_in(conn: &Connection, id: &str) -> rusqlite::Result<Option<TaskRow>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM runner_tasks WHERE id = ?1"),
        [id],
        row_of,
    )
    .optional()
}

/// A task of Space `sid` (another Space's task is "no such task").
pub(crate) fn get_in_space(
    conn: &Connection,
    sid: &str,
    id: &str,
) -> rusqlite::Result<Option<TaskRow>> {
    Ok(get_in(conn, id)?.filter(|t| t.space_id == sid))
}

fn rows_where(
    conn: &Connection,
    filter: &str,
    p: impl rusqlite::Params,
) -> rusqlite::Result<Vec<TaskRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM runner_tasks WHERE {filter}"
    ))?;
    let rows = stmt.query_map(p, row_of)?;
    rows.collect()
}

/// The runner key (`runner:<id>` or `space:<sid>`) serving Space `sid` and
/// its assignment fence, or `None` without a runner.
pub(crate) fn assignment_in(
    conn: &Connection,
    sid: &str,
) -> rusqlite::Result<Option<(String, i64)>> {
    crate::scope::assignment_in(conn, sid)
}

fn random_u64() -> anyhow::Result<u64> {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("no system randomness: {e}"))?;
    Ok(u64::from_le_bytes(b))
}

// ---------------------------------------------------------------------------
// Memory: tails, report times, read orders
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub(crate) struct Live {
    tail: Option<String>,
    output_bytes: u64,
}

struct Waiting {
    key: String,
    task_id: String,
    tx: oneshot::Sender<ReadAnswer>,
}

#[derive(Default)]
struct Inner {
    /// Per (runner key, live task): the last tail and output size a report
    /// from that runner gave. Keyed by runner too, so orders to one runner
    /// never touch another's entries.
    live: HashMap<(String, String), Live>,
    /// Per runner key: when its last task report arrived.
    reports: HashMap<String, i64>,
    /// Per runner key: read orders not yet sent.
    reads: HashMap<String, VecDeque<ReadOrder>>,
    /// Read orders sent or queued, by read id.
    waiting: HashMap<String, Waiting>,
    /// Per runner key: the report time this process last wrote, and the
    /// instance it was for.
    report_written: HashMap<String, (String, i64)>,
    /// Per runner key: `forget` ids a response had no room for.
    deferred_forget: HashMap<String, Vec<String>>,
}

/// Background task state kept in memory (lost on restart, by design).
pub struct Tasks {
    /// When this process started: the baseline for lost and offline checks.
    started_at: i64,
    inner: Mutex<Inner>,
    ended_ids: broadcast::Sender<String>,
    ended: Arc<Notify>,
    pub(crate) notices: Arc<crate::task_wakes::Notices>,
    paging_sweep: Notify,
}

impl Tasks {
    pub fn new() -> Tasks {
        let ended = Arc::new(Notify::new());
        Tasks {
            started_at: now_ms(),
            inner: Mutex::new(Inner::default()),
            ended_ids: broadcast::channel(256).0,
            notices: Arc::new(crate::task_wakes::Notices::new(ended.clone())),
            ended,
            paging_sweep: Notify::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Fires after any transaction ended a task (or might have: assignment
    /// changes). Lane L6 waits on it to pick up `pending_wakes` rows.
    pub fn ended(&self) -> &Notify {
        &self.ended
    }

    /// Ids of tasks ended in this process, as they end (for
    /// `workspace_task_stop`'s wait).
    pub fn subscribe_ended(&self) -> broadcast::Receiver<String> {
        self.ended_ids.subscribe()
    }

    /// Announce tasks a committed transaction ended: drops their live
    /// output, sends their ids to [`Tasks::subscribe_ended`] and fires
    /// [`Tasks::ended`]. Every caller of a function that returns
    /// [`EndedTasks`] calls this after commit.
    pub fn announce(&self, ended: &[TaskEnded]) {
        if ended.is_empty() {
            return;
        }
        {
            let mut inner = self.lock();
            for e in ended {
                inner
                    .live
                    .remove(&(e.runner_key.clone(), e.task_id.clone()));
            }
        }
        for e in ended {
            self.notices.announce(e);
            let _ = self.ended_ids.send(e.task_id.clone());
        }
        self.ended.notify_one();
    }

    /// Read orders queued for `key` and not yet sent, and reads waiting
    /// for an answer from it (diagnostics and tests).
    pub fn pending_reads(&self, key: &str) -> (usize, usize) {
        let inner = self.lock();
        (
            inner.reads.get(key).map_or(0, VecDeque::len),
            inner.waiting.values().filter(|w| w.key == key).count(),
        )
    }

    /// When `key` last sent a task report, if it has since this process
    /// started.
    pub fn last_report(&self, key: &str) -> Option<i64> {
        self.lock().reports.get(key).copied()
    }

    /// The in-memory tail and output size of a live task, as its runner
    /// (`runner_key`) last reported them.
    pub fn live_output(&self, runner_key: &str, task_id: &str) -> Option<(Option<String>, u64)> {
        self.lock()
            .live
            .get(&(runner_key.to_owned(), task_id.to_owned()))
            .map(|l| (l.tail.clone(), l.output_bytes))
    }

    /// Whether a live task of `key` counts as on an offline runner now.
    fn offline(&self, key: &str, started_at: Option<i64>, now: i64) -> bool {
        let last = self
            .last_report(key)
            .unwrap_or(0)
            .max(self.started_at)
            .max(started_at.unwrap_or(0));
        now - last >= OFFLINE_AFTER_MS
    }
}

impl Default for Tasks {
    fn default() -> Self {
        Tasks::new()
    }
}

// ---------------------------------------------------------------------------
// Starting a task (lane L5 calls these)
// ---------------------------------------------------------------------------

/// A task about to be started by an agent run.
#[derive(Clone, Debug)]
pub struct NewTask {
    pub space_id: String,
    pub room_id: String,
    /// The run's initiator.
    pub started_by: String,
    pub agent_id: String,
    pub run_id: String,
    pub label: Option<String>,
    pub command: String,
    /// The fence the shell approval was granted under; a moved fence
    /// refuses the start.
    pub expected_fence: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inserted {
    /// The `starting` row: queue `workspace.task_start` with this id.
    Task {
        id: String,
        runner_key: String,
        fence: i64,
    },
    NoRunner,
    /// The assignment changed since the approval.
    FenceMoved,
    /// The initiator can't read the room any more.
    NotMember,
    /// The command or label is invalid (the message says why).
    Invalid(String),
}

/// Whether `user` may start a task in conversation `room` of the scope: a
/// member of the room (or thread), or the owner of the Chat the conversation
/// (`main` or one of their Chat threads) belongs to.
fn can_start_in(conn: &Connection, scope: &str, room: &str, user: &str) -> rusqlite::Result<bool> {
    if crate::scope::Scope::is_chat_id(scope) {
        return Ok(crate::scope::chat_conversation_in(conn, scope, room)?.as_deref() == Some(user));
    }
    Db::room_member_in(conn, scope, room, user)
}

/// Insert the `starting` row in the caller's transaction, after rechecking
/// membership and the assignment.
pub fn insert_starting_in(conn: &Connection, new: &NewTask) -> anyhow::Result<Inserted> {
    if let Err(e) = wire::validate_command(&new.command) {
        return Ok(Inserted::Invalid(e));
    }
    let label = match wire::clean_label(new.label.as_deref()) {
        Ok(l) => l,
        Err(e) => return Ok(Inserted::Invalid(e)),
    };
    if !can_start_in(conn, &new.space_id, &new.room_id, &new.started_by)? {
        return Ok(Inserted::NotMember);
    }
    let Some((runner_key, fence)) = assignment_in(conn, &new.space_id)? else {
        return Ok(Inserted::NoRunner);
    };
    if new.expected_fence.is_some_and(|f| f != fence) {
        return Ok(Inserted::FenceMoved);
    }
    let id = wire::task_id(random_u64()?);
    conn.execute(
        "INSERT INTO runner_tasks (id, space_id, room_id, started_by, agent_id, run_id, label,
             command, runner_key, fence, state, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'starting', ?11)",
        params![
            id,
            new.space_id,
            new.room_id,
            new.started_by,
            new.agent_id,
            new.run_id,
            label,
            new.command,
            runner_key,
            fence,
            now_ms()
        ],
    )?;
    Ok(Inserted::Task {
        id,
        runner_key,
        fence,
    })
}

/// [`insert_starting_in`] in its own immediate transaction.
pub async fn insert_starting(state: &AppState, new: NewTask) -> anyhow::Result<Inserted> {
    state
        .db
        .call(move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let out = insert_starting_in(&tx, &new)?;
            tx.commit()?;
            Ok(out)
        })
        .await
}

/// What a start result did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Started {
    /// It runs (or a stop is already pending).
    Running(TaskRow),
    /// It already ended; the tool result says so, so the agent isn't woken.
    Ended(TaskRow),
    /// The row is gone (its room, Space or start was deleted) or belongs to
    /// another runner.
    Gone,
}

/// Process the `workspace.task_start` result in the caller's transaction
/// (`runner_key` is the credential that claimed the job). Marks the start
/// acknowledged: from now on a reported end wakes the agent. An early exit
/// ends it here without a wake (the tool result says so).
pub fn start_result_in(
    tx: &Connection,
    task_id: &str,
    runner_key: &str,
    r: &StartResult,
) -> anyhow::Result<(Started, Option<TaskEnded>)> {
    if r.task_id != task_id {
        anyhow::bail!("the start result names another task");
    }
    r.validate().map_err(anyhow::Error::msg)?;
    let Some(row) = get_in(tx, task_id)? else {
        return Ok((Started::Gone, None));
    };
    if row.runner_key != runner_key {
        return Ok((Started::Gone, None));
    }
    if !row.state.is_live() {
        return Ok((Started::Ended(row), None));
    }
    paging::bind_start_result(tx, &row, r)?;
    // A report may have observed it first; the start result's generation
    // is the exact one.
    tx.execute(
        "UPDATE runner_tasks SET instance = ?2, reg_gen = ?3, start_ack = 1,
             started_at = coalesce(started_at, ?4),
             state = CASE WHEN state = 'starting' THEN 'running' ELSE state END
         WHERE id = ?1",
        params![task_id, r.instance, r.generation as i64, now_ms()],
    )?;
    let ended = if r.state == StartState::Exited {
        terminal_receipts::end_from_runner(
            tx,
            &row,
            End {
                how: Outcome::Exited {
                    code: r.exit_code,
                    signal: r.signal.map(i64::from),
                },
                tail: Some(r.tail.clone()),
                tail_confirmed: true,
                output_bytes: Some(r.output_bytes),
                wake: Some(Wake::None),
            },
        )?
    } else {
        None
    };
    let row = get_in(tx, task_id)?.expect("row");
    Ok((
        if ended.is_some() {
            Started::Ended(row)
        } else {
            Started::Running(row)
        },
        ended,
    ))
}

/// [`start_result_in`] in its own immediate transaction, then the memory
/// and announcement it implies.
pub async fn start_succeeded(
    state: &AppState,
    task_id: &str,
    runner_key: &str,
    result: StartResult,
) -> anyhow::Result<Started> {
    let (id, key) = (task_id.to_owned(), runner_key.to_owned());
    let r = result.clone();
    let (started, ended) = state
        .db
        .call(move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let out = start_result_in(&tx, &id, &key, &r)?;
            tx.commit()?;
            Ok(out)
        })
        .await?;
    if matches!(started, Started::Running(_)) {
        state
            .tasks
            .lock()
            .live
            .entry((runner_key.to_owned(), task_id.to_owned()))
            .or_insert(Live {
                tail: Some(result.tail),
                output_bytes: result.output_bytes,
            });
    }
    if let Some(e) = ended {
        state.tasks.announce(&[e]);
    }
    Ok(started)
}

/// The start job failed: the agent got the error and nothing else saw the
/// row, so it is deleted.
pub async fn start_failed(state: &AppState, task_id: &str) -> anyhow::Result<()> {
    let id = task_id.to_owned();
    state
        .db
        .call(move |db| {
            db.lock().execute(
                "DELETE FROM runner_tasks WHERE id = ?1 AND start_ack = 0
                   AND state IN ('starting', 'running', 'stopping')",
                [id],
            )?;
            Ok(())
        })
        .await
}

// ---------------------------------------------------------------------------
// Ending a task
// ---------------------------------------------------------------------------

/// Whether, and how, the agent is told a task ended (the event's `wake`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    /// A wake is due (a new run, or delivery into the live starting run).
    Run,
    /// No wake: the tool result already said so, or an agent stopped it.
    None,
    /// Refused at the end; the room got a visible note.
    Refused,
}

impl Wake {
    pub fn as_str(self) -> &'static str {
        match self {
            Wake::Run => "run",
            Wake::None => "none",
            Wake::Refused => "refused",
        }
    }
}

/// How a task ended, before the row's own state is taken into account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It ended on its own.
    Exited {
        code: Option<i64>,
        signal: Option<i64>,
    },
    /// Something stopped it (one of [`reason`]'s `stopped` values).
    Stopped {
        reason: &'static str,
        code: Option<i64>,
        signal: Option<i64>,
    },
    /// Metro can't account for it (one of [`reason`]'s `lost` values),
    /// keeping any exit code or signal the runner reported.
    Lost {
        reason: &'static str,
        code: Option<i64>,
        signal: Option<i64>,
    },
}

#[derive(Clone, Debug)]
pub struct End {
    pub how: Outcome,
    /// The final tail (cleaned, at most [`wire::TAIL_BYTES`]); `None` keeps
    /// whatever the caller knew.
    pub tail: Option<String>,
    /// `tail` is the runner's own final tail; otherwise it is the last
    /// running tail Metro held (provisional: a later real one replaces it).
    pub tail_confirmed: bool,
    pub output_bytes: Option<u64>,
    /// Forces the event's `wake`; `None` decides as [`end_in`] says.
    pub wake: Option<Wake>,
}

fn normalize_end(
    how: Outcome,
    pending_stop: bool,
    requested_reason: Option<&str>,
) -> (TaskState, Option<&str>, Option<i64>, Option<i64>) {
    match how {
        Outcome::Lost {
            reason,
            code,
            signal,
        } => (TaskState::Lost, Some(reason), code, signal),
        Outcome::Exited { code, signal } if !pending_stop => {
            (TaskState::Exited, None, code, signal)
        }
        Outcome::Exited { code, signal } => (TaskState::Stopped, requested_reason, code, signal),
        Outcome::Stopped {
            reason,
            code,
            signal,
        } => {
            let reason = if pending_stop {
                requested_reason.unwrap_or(reason)
            } else {
                reason
            };
            (TaskState::Stopped, Some(reason), code, signal)
        }
    }
}

/// Tasks a transaction ended, to [`Tasks::announce`] after it commits.
pub type EndedTasks = Vec<TaskEnded>;

/// A task that just ended, for whoever wakes the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskEnded {
    pub task_id: String,
    runner_key: String,
    pub space_id: String,
    pub room_id: String,
    /// The `task_ended` event; `None` when the room is gone.
    pub event_id: Option<i64>,
    pub started_by: String,
    pub agent_id: String,
    /// The run that started it.
    pub run_id: String,
    pub state: TaskState,
    pub stop_reason: Option<String>,
    /// The run whose `workspace_task_stop` stopped it.
    pub stop_by_run: Option<String>,
    pub wake: Wake,
    pub created_at: i64,
}

/// Store work atomically with its task's `task_ended` event.
pub(crate) fn wake_in(tx: &Connection, ended: &TaskEnded) -> anyhow::Result<()> {
    if crate::scope::Scope::is_chat_id(&ended.space_id) {
        return crate::task_wakes::insert_chat_in(tx, ended);
    }
    crate::task_wakes::insert_in(tx, ended)
}

/// Why the agent wasn't told a task ended (§4.1). Lane L6 uses the other
/// cases when a wake can't start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The person who started it left or was removed (their display name).
    NotMember(String),
    AgentDeleted,
    /// Their model connection can't be used here (their display name).
    Connection(String),
    TooManyRuns,
    /// Metro restarted and the wake was over an hour old.
    Restarted,
}

/// The visible room note for a refused wake. Names and the title are data
/// from people and agents; the note names no connection details.
pub fn refusal_note(title: &str, handle: Option<&str>, why: &Refusal) -> String {
    let who = handle.map_or_else(|| "the agent".to_owned(), |h| format!("@{h}"));
    if *why == Refusal::Restarted {
        return format!("Metro restarted; {who} wasn't told background task \"{title}\" ended.");
    }
    let because = match why {
        Refusal::NotMember(name) => format!("{name} is no longer a member of this Space"),
        Refusal::AgentDeleted => "the agent was deleted".to_owned(),
        Refusal::Connection(name) => format!("{name}'s model connection can't be used here"),
        Refusal::TooManyRuns => "the Space is running too many agents".to_owned(),
        Refusal::Restarted => unreachable!(),
    };
    format!("Background task \"{title}\" ended, but {who} wasn't told: {because}.")
}

pub(crate) fn display_name_in(conn: &Connection, uid: &str) -> rusqlite::Result<String> {
    Ok(conn
        .query_row(
            "SELECT display_name FROM directory_cards WHERE id = ?1",
            [uid],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or_else(|| uid.to_owned()))
}

/// `{id, handle, name}` of an agent (handle and name null once deleted).
pub(crate) fn agent_json_in(
    conn: &Connection,
    sid: &str,
    agent_id: &str,
) -> rusqlite::Result<Value> {
    // A Chat has one agent: Metro itself.
    if crate::scope::Scope::is_chat_id(sid) {
        return Ok(json!({"id": agent_id, "handle": null, "name": "Metro"}));
    }
    let found = conn
        .query_row(
            "SELECT handle, name FROM space_agents WHERE space_id = ?1 AND id = ?2",
            params![sid, agent_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    Ok(match found {
        Some((handle, name)) => json!({"id": agent_id, "handle": handle, "name": name}),
        None => json!({"id": agent_id, "handle": null, "name": null}),
    })
}

/// Whether `uid` may act on the scope's tasks: a Space's member, or the
/// owner of the Chat the scope is.
fn is_member_in(conn: &Connection, sid: &str, uid: &str) -> rusqlite::Result<bool> {
    if crate::scope::Scope::is_chat_id(sid) {
        return Ok(crate::scope::chat_owner_in(conn, sid)?.as_deref() == Some(uid));
    }
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM space_members WHERE space_id = ?1 AND user_id = ?2)",
        params![sid, uid],
        |r| r.get(0),
    )
}

/// `stopped_by` for an API view or event: a person `{kind, id, name}`, an
/// agent `{kind, run_id, agent}`, or null.
fn stopped_by_in(conn: &Connection, t: &TaskRow) -> rusqlite::Result<Value> {
    Ok(match t.stop_reason.as_deref() {
        Some(reason::PERSON) => match &t.stop_by_user {
            Some(uid) => json!({"kind": "person", "id": uid, "name": display_name_in(conn, uid)?}),
            None => Value::Null,
        },
        Some(reason::AGENT) => json!({
            "kind": "agent",
            "run_id": t.stop_by_run,
            "agent": match &t.stop_by_agent {
                Some(a) => agent_json_in(conn, &t.space_id, a)?,
                None => Value::Null,
            },
        }),
        _ => Value::Null,
    })
}

fn event_text_in(conn: &Connection, t: &TaskRow, wake: Wake) -> anyhow::Result<String> {
    let started = t.started_at.unwrap_or(t.created_at);
    let runtime = t.ended_at.map(|e| (e - started).max(0));
    let tail = t
        .final_tail
        .as_deref()
        .map(|s| wire::tail_of(s, EVENT_TAIL_BYTES));
    Ok(serde_json::to_string(&json!({
        "task_id": t.id,
        "label": t.label,
        "command": metro_runner_ext::clip(&t.command, EVENT_COMMAND_BYTES),
        "state": t.state.as_str(),
        "exit_code": t.exit_code,
        "signal": t.signal,
        "stop_reason": t.stop_reason,
        "stopped_by": stopped_by_in(conn, t)?,
        "agent": agent_json_in(conn, &t.space_id, &t.agent_id)?,
        "started_by": {"id": t.started_by, "name": display_name_in(conn, &t.started_by)?},
        "run_id": t.run_id,
        "runtime_ms": runtime,
        "output_bytes": t.output_bytes,
        "tail": tail,
        "wake": wake.as_str(),
    }))?)
}

/// End task `id` in the caller's transaction, if it is still live: set the
/// ended state, store the final tail, write the `task_ended` event in its
/// room or thread and, when a wake is due, call [`wake_in`]. `None` when it
/// had already ended or doesn't exist (idempotent).
///
/// - A task with a stop pending that then ends (exits, or is stopped for
///   any reason) is `stopped` with the requester kept and any exit code
///   recorded.
/// - `wake`: forced by `end.wake`; else `none` for an agent's stop (the
///   tool result or a live delivery tells it), `refused` with a visible
///   room note when the person who started it is no longer a member, else
///   `run`.
pub fn end_in(tx: &Connection, id: &str, end: End) -> anyhow::Result<Option<TaskEnded>> {
    let Some(row) = get_in(tx, id)? else {
        return Ok(None);
    };
    if !row.state.is_live() {
        return Ok(None);
    }
    let pending_stop = row.state == TaskState::Stopping;
    let (state, stop_reason, code, signal) =
        normalize_end(end.how, pending_stop, row.stop_reason.as_deref());
    let tail = end
        .tail
        .as_deref()
        .filter(|t| wire::is_clean_text(t))
        .map(|t| wire::tail_of(t, wire::TAIL_BYTES).to_owned());
    let now = now_ms();
    let changed = tx.execute(
        &format!(
            "UPDATE runner_tasks SET state = ?2, stop_reason = ?3, exit_code = ?4, signal = ?5,
                 final_tail = coalesce(?6, final_tail),
                 final_tail_confirmed = CASE WHEN ?6 IS NULL THEN final_tail_confirmed ELSE ?9 END,
                 output_bytes = coalesce(?7, output_bytes), ended_at = ?8
             WHERE id = ?1 AND state IN {LIVE}"
        ),
        params![
            id,
            state.as_str(),
            stop_reason,
            code,
            signal,
            tail,
            end.output_bytes.map(|b| b.min(wire::MAX_SAFE_INT) as i64),
            now,
            end.tail_confirmed
        ],
    )?;
    if changed == 0 {
        return Ok(None);
    }
    let row = get_in(tx, id)?.expect("row just updated");
    let mut wake = end.wake.unwrap_or_else(|| {
        if !row.start_ack {
            // The start result wasn't processed: the start tool reports the
            // outcome itself, so no wake.
            Wake::None
        } else if row.stop_reason.as_deref() == Some(reason::AGENT) {
            Wake::None
        } else {
            Wake::Run
        }
    });
    if wake == Wake::Run && !is_member_in(tx, &row.space_id, &row.started_by)? {
        wake = Wake::Refused;
    }
    let text = event_text_in(tx, &row, wake)?;
    let author = Author::server(actor::SYSTEM);
    // In its Space's room or thread, or in the Chat conversation (the main
    // Chat or a thread) of the person whose Chat it is.
    let event_id = match Db::append_scope_event_in(
        tx,
        &row.space_id,
        &row.room_id,
        kind::TASK_ENDED,
        &author,
        &text,
        &Addressed::room(),
        None,
    ) {
        Ok(e) => Some(e.id),
        Err(e) if e.is::<ThreadGone>() => {
            // The room is gone: nobody to tell.
            wake = Wake::None;
            None
        }
        Err(e) => return Err(e),
    };
    let ended = TaskEnded {
        task_id: row.id.clone(),
        runner_key: row.runner_key.clone(),
        space_id: row.space_id.clone(),
        room_id: row.room_id.clone(),
        event_id,
        started_by: row.started_by.clone(),
        agent_id: row.agent_id.clone(),
        run_id: row.run_id.clone(),
        state: row.state,
        stop_reason: row.stop_reason.clone(),
        stop_by_run: row.stop_by_run.clone(),
        wake,
        created_at: now,
    };
    match wake {
        Wake::Refused => {
            let handle = agent_json_in(tx, &row.space_id, &row.agent_id)?["handle"]
                .as_str()
                .map(str::to_owned);
            let name = display_name_in(tx, &row.started_by)?;
            let note = refusal_note(&row.title(), handle.as_deref(), &Refusal::NotMember(name));
            Db::append_scope_event_in(
                tx,
                &row.space_id,
                &row.room_id,
                kind::ERROR,
                &author,
                &note,
                &Addressed::room(),
                None,
            )?;
        }
        Wake::Run => wake_in(tx, &ended)?,
        Wake::None => {}
    }
    Ok(Some(ended))
}

// ---------------------------------------------------------------------------
// Stopping
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum Stopper {
    /// A member pressed Stop.
    Person(String),
    /// An agent run's `workspace_task_stop` (the run acts as its initiator).
    Agent {
        run_id: String,
        agent_id: String,
        initiator: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopOutcome {
    /// Now `stopping`.
    Stopping,
    /// A stop was already pending.
    AlreadyStopping,
    /// It had already ended.
    Ended(TaskState),
    /// No such task in this Space, or the stopper isn't a member.
    NotFound,
}

/// Ask for a stop, in the caller's transaction. The runner is told at its
/// next report.
pub fn request_stop_in(
    tx: &Connection,
    sid: &str,
    tid: &str,
    by: &Stopper,
) -> rusqlite::Result<StopOutcome> {
    let member = match by {
        Stopper::Person(uid) => uid,
        Stopper::Agent { initiator, .. } => initiator,
    };
    if !is_member_in(tx, sid, member)? {
        return Ok(StopOutcome::NotFound);
    }
    let Some(row) = get_in_space(tx, sid, tid)? else {
        return Ok(StopOutcome::NotFound);
    };
    match row.state {
        TaskState::Stopping => return Ok(StopOutcome::AlreadyStopping),
        s if !s.is_live() => return Ok(StopOutcome::Ended(s)),
        _ => {}
    }
    let (why, user, run, agent) = match by {
        Stopper::Person(uid) => (reason::PERSON, Some(uid.as_str()), None, None),
        Stopper::Agent {
            run_id, agent_id, ..
        } => (
            reason::AGENT,
            None,
            Some(run_id.as_str()),
            Some(agent_id.as_str()),
        ),
    };
    tx.execute(
        "UPDATE runner_tasks SET state = 'stopping', stop_reason = ?2, stop_by_user = ?3,
             stop_by_run = ?4, stop_by_agent = ?5
         WHERE id = ?1 AND state IN ('starting', 'running')",
        params![tid, why, user, run, agent],
    )?;
    Ok(StopOutcome::Stopping)
}

/// [`request_stop_in`] in its own immediate transaction.
pub async fn request_stop(
    state: &AppState,
    sid: &str,
    tid: &str,
    by: Stopper,
) -> anyhow::Result<StopOutcome> {
    let (sid, tid) = (sid.to_owned(), tid.to_owned());
    state
        .db
        .call(move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let out = request_stop_in(&tx, &sid, &tid, &by)?;
            tx.commit()?;
            Ok(out)
        })
        .await
}

/// Wait up to `timeout` for task `tid` of Space `sid` to end; returns its
/// row as it is then (`None` if it is gone).
pub async fn wait_ended(
    state: &AppState,
    sid: &str,
    tid: &str,
    timeout: Duration,
) -> anyhow::Result<Option<TaskRow>> {
    let mut rx = state.tasks.subscribe_ended();
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let (s, t) = (sid.to_owned(), tid.to_owned());
        let row = state
            .db
            .call(move |db| Ok(get_in_space(&db.lock(), &s, &t)?))
            .await?;
        match &row {
            Some(r) if r.state.is_live() => {}
            _ => return Ok(row),
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(row);
        }
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                // Timed out (or closed): one last read below. It may have
                // ended in a transaction this process didn't announce.
                Err(_) | Ok(Err(broadcast::error::RecvError::Closed)) => break,
                Ok(Ok(id)) if id != tid => continue,
                // Our id, or lagged: read again.
                Ok(_) => break,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Reading output (lane L5's `workspace_task_output`)
// ---------------------------------------------------------------------------

struct ReadGuard {
    tasks: Arc<Tasks>,
    read_id: String,
    cancelled: Arc<AtomicBool>,
}

impl Drop for ReadGuard {
    fn drop(&mut self) {
        let mut inner = self.tasks.lock();
        // The admission worker checks this under the same queue lock.
        self.cancelled.store(true, Ordering::Relaxed);
        inner.waiting.remove(&self.read_id);
        inner.reads.retain(|_, q| {
            q.retain(|o| o.id != self.read_id);
            !q.is_empty()
        });
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    /// The runner answered.
    Output {
        from: u64,
        to: u64,
        total: u64,
        dropped: u64,
        text: String,
        state: TaskState,
    },
    /// The runner no longer has it (or didn't answer in time): the stored
    /// final tail, or the last tail Metro saw.
    Stored {
        tail: Option<String>,
        state: TaskState,
        output_bytes: i64,
    },
    NoSuchTask,
}

/// Read a task's output through the task channel, waiting up to
/// [`READ_WAIT`]. `offset: None` reads the last `max` bytes.
pub async fn read_output(
    state: &AppState,
    sid: &str,
    tid: &str,
    offset: Option<u64>,
    max: u32,
) -> anyhow::Result<ReadOutcome> {
    read_output_checked(state, sid, tid, offset, max, |_| Ok(())).await
}

/// Like [`read_output`], with an admission guard for callers whose access
/// can change. The guard, task lookup, and order admission share a short
/// immediate transaction. The guard's error propagates without queuing
/// anything, including when the read would only return a stored tail.
pub async fn read_output_checked(
    state: &AppState,
    sid: &str,
    tid: &str,
    offset: Option<u64>,
    max: u32,
    guard: impl FnOnce(&Connection) -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<ReadOutcome> {
    let (sid, tid) = (sid.to_owned(), tid.to_owned());
    let tasks = state.tasks.clone();
    let read_id = wire::read_id(random_u64()?);
    let cancelled = Arc::new(AtomicBool::new(false));
    // Owned by the async caller, even while admission runs synchronously.
    let _cleanup = ReadGuard {
        tasks: tasks.clone(),
        read_id: read_id.clone(),
        cancelled: cancelled.clone(),
    };
    let Some((row, pending)) = state
        .db
        .call(move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            guard(&tx)?;
            let Some(row) = get_in_space(&tx, &sid, &tid)? else {
                return Ok(None);
            };
            let retained = row
                .ended_at
                .is_none_or(|e| now_ms() - e < wire::RETAIN_ENDED.as_millis() as i64);
            if row.instance.is_none() || row.state == TaskState::Lost || !retained {
                tx.commit()?;
                return Ok(Some((row, None)));
            }
            let order = ReadOrder {
                id: read_id,
                task_id: row.id.clone(),
                offset: offset.map(|o| o.min(wire::MAX_SAFE_INT)),
                max: max.clamp(1, wire::READ_MAX),
            };
            let mut inner = tasks.lock();
            if cancelled.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let room = inner
                .reads
                .get(&row.runner_key)
                .is_none_or(|q| q.len() < MAX_QUEUED_READS);
            // Same DB -> queue locking order as reconciliation. Nothing is
            // inserted until commit succeeds, and the queue stays locked
            // from the capacity check through publication.
            tx.commit()?;
            if !room {
                return Ok(Some((row, None)));
            }
            let (send, recv) = oneshot::channel();
            let id = order.id.clone();
            inner
                .reads
                .entry(row.runner_key.clone())
                .or_default()
                .push_back(order);
            inner.waiting.insert(
                id.clone(),
                Waiting {
                    key: row.runner_key.clone(),
                    task_id: row.id.clone(),
                    tx: send,
                },
            );
            Ok(Some((row, Some(recv))))
        })
        .await?
    else {
        return Ok(ReadOutcome::NoSuchTask);
    };
    let stored = |row: &TaskRow, st: &Tasks| {
        let (tail, bytes) = match row.final_tail.clone() {
            Some(t) => (Some(t), row.output_bytes),
            None => match st.live_output(&row.runner_key, &row.id) {
                Some((tail, b)) => (tail, b as i64),
                None => (None, row.output_bytes),
            },
        };
        ReadOutcome::Stored {
            tail,
            state: row.state,
            output_bytes: bytes,
        }
    };
    let Some(rx) = pending else {
        return Ok(stored(&row, &state.tasks));
    };
    let answer = tokio::time::timeout(READ_WAIT, rx).await;
    match answer {
        Ok(Ok(a)) if a.ok => Ok(ReadOutcome::Output {
            from: a.from.unwrap_or(0),
            to: a.to.unwrap_or(0),
            total: a.total.unwrap_or(0),
            dropped: a.dropped.unwrap_or(0),
            text: a.text.unwrap_or_default(),
            state: row.state,
        }),
        _ => Ok(stored(&row, &state.tasks)),
    }
}

// ---------------------------------------------------------------------------
// Hooks (in their callers' transactions)
// ---------------------------------------------------------------------------

/// Space deleted: its tasks go with no events and no wakes. The runner is
/// told to stop them at its next report (a dedicated one gets 401 and stops
/// everything).
pub(crate) fn space_deleted(tx: &Connection, sid: &str) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM runner_tasks WHERE space_id = ?1", [sid])?;
    Ok(())
}

/// A room or thread deleted: its tasks go (no event, no wake: the room is
/// gone). The runner stops them at its next report.
pub(crate) fn room_deleted(tx: &Connection, sid: &str, rid: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM runner_tasks WHERE space_id = ?1 AND room_id = ?2",
        params![sid, rid],
    )?;
    Ok(())
}

/// The origin conversation of a Chat task that belongs to the main Chat.
pub const CHAT_MAIN: &str = "main";

/// A Chat conversation deleted (a Chat thread deleted, or the main Chat or a
/// thread cleared): its task records go like a room's do, with no event and
/// no wake (the conversation they would wake is gone). The runner stops them
/// at its next report. `thread`: the Chat thread, or `None` for the main
/// Chat. Call it in the transaction that deletes the conversation's events.
pub(crate) fn chat_conversation_deleted(
    tx: &Connection,
    user_id: &str,
    thread: Option<&str>,
) -> rusqlite::Result<()> {
    let Some(chat) = crate::scope::chat_scope_of_user_in(tx, user_id)? else {
        return Ok(());
    };
    tx.execute(
        "DELETE FROM runner_tasks WHERE space_id = ?1 AND room_id = ?2",
        params![chat.scope_id, thread.unwrap_or(CHAT_MAIN)],
    )?;
    Ok(())
}

/// Live tasks whose Space's current runner or fence no longer matches the
/// row (`sid`: one Space, or every Space).
fn fenced_off_in(tx: &Connection, sid: Option<&str>) -> rusqlite::Result<Vec<String>> {
    // A scope is a Space or a Chat: its current runner and fence come from
    // `scope`, never from joining one table.
    let mut stmt = tx.prepare(&format!(
        "SELECT t.id, t.space_id, t.runner_key, t.fence FROM runner_tasks t
         WHERE t.state IN {LIVE} AND (?1 IS NULL OR t.space_id = ?1)"
    ))?;
    let rows = stmt
        .query_map([sid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut ids = Vec::new();
    for (id, scope, key, fence) in rows {
        let current = crate::scope::assignment_in(tx, &scope)?;
        // A task of a Space that no longer exists has no fence to match.
        let exists = match crate::scope::Scope::is_chat_id(&scope) {
            true => crate::scope::chat_owner_in(tx, &scope)?.is_some(),
            false => crate::scope::queue_version_in(tx, &scope)?.is_some(),
        };
        if exists
            && current
                .as_ref()
                .is_none_or(|(k, f)| *k != key || *f != fence)
        {
            ids.push(id);
        }
    }
    Ok(ids)
}

fn end_runner_changed(tx: &Connection, ids: &[String]) -> anyhow::Result<Vec<TaskEnded>> {
    let mut ended = Vec::new();
    for id in ids {
        if let Some(e) = end_in(
            tx,
            id,
            End {
                how: Outcome::Stopped {
                    reason: reason::RUNNER_CHANGED,
                    code: None,
                    signal: None,
                },
                tail: None,
                tail_confirmed: false,
                output_bytes: None,
                wake: None,
            },
        )? {
            ended.push(e);
        }
    }
    Ok(ended)
}

/// The Space's assignment changed (detach, replace, revoke, runner deleted:
/// the fence moved): its live tasks under the old fence or runner are
/// `stopped` / `runner_changed`, with events and wakes. The old runner is
/// told to stop them at its next report. Call after the fence moved; a
/// token rotation (fence unchanged) ends nothing. Callers with an
/// [`AppState`] call [`Tasks::poke`] after commit.
pub(crate) fn assignment_changed_in(tx: &Connection, sid: &str) -> anyhow::Result<Vec<TaskEnded>> {
    let ids = fenced_off_in(tx, Some(sid))?;
    end_runner_changed(tx, &ids)
}

// ---------------------------------------------------------------------------
// The task channel
// ---------------------------------------------------------------------------

/// A report read entry by entry ([`wire::TaskReport::parse_lenient`]):
/// entries that fail validation are refused one by one (their ids go in
/// `stop` + `forget` and count as omitted).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ParsedReport {
    pub instance: String,
    pub generation: u64,
    pub tasks: Vec<ReportedTask>,
    pub reads: Vec<ReadAnswer>,
    /// Task ids of refused entries.
    pub rejected: Vec<String>,
    /// Read ids of refused answers (their reads fail).
    pub rejected_reads: Vec<String>,
}

/// Parse a report. `Err` only when the body can't be read as a report at
/// all (too large, not an object, bad instance or `gen`, a list that isn't
/// an array).
pub(crate) fn parse_report(body: &[u8]) -> Result<ParsedReport, String> {
    let l = wire::TaskReport::parse_lenient(body)?;
    if l.unnamed_rejects > 0 {
        tracing::debug!(
            count = l.unnamed_rejects,
            "task report entries without a usable id were ignored"
        );
    }
    Ok(ParsedReport {
        instance: l.report.instance,
        generation: l.report.generation,
        tasks: l.report.tasks,
        reads: l.report.reads,
        rejected: l.rejected_tasks,
        rejected_reads: l.rejected_reads,
    })
}

/// What one report changed.
#[derive(Debug, Default)]
pub(crate) struct Reconciled {
    terminal_ids: wire::paging::TerminalIds,
    pub stop: Vec<String>,
    pub forget: Vec<String>,
    pub ended: Vec<TaskEnded>,
    /// Valid live tasks with their reported tail (if sent) and output size.
    pub live: Vec<(String, Option<String>, u64)>,
    /// A row changed state or was confirmed.
    pub changed: bool,
    /// Tasks this reporting instance may serve reads for.
    readable: HashSet<String>,
}

impl Reconciled {
    fn refuse(&mut self, id: &str) {
        self.stop.push(id.to_owned());
        self.forget.push(id.to_owned());
    }
}

/// The Spaces credential `key` serves right now, with their fences, read
/// in the caller's transaction.
fn served_in(
    tx: &Connection,
    credential: &RunnerCredential,
    dedicated_space: Option<&str>,
) -> rusqlite::Result<HashMap<String, i64>> {
    match credential {
        RunnerCredential::Registered { runner_id } => {
            Ok(crate::scope::served_by_runner_in(tx, runner_id)?
                .into_iter()
                .map(|s| (s.scope_id, s.fence))
                .collect())
        }
        RunnerCredential::Dedicated => {
            let Some(sid) = dedicated_space else {
                return Ok(HashMap::new());
            };
            Ok(tx
                .query_row(
                    "SELECT runner_drop_before FROM spaces WHERE id = ?1 AND runner_token_hash IS NOT NULL
                       AND NOT EXISTS (SELECT 1 FROM space_runners WHERE space_id = ?1)",
                    [sid],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
                .map(|f| HashMap::from([(sid.to_owned(), f)]))
                .unwrap_or_default())
        }
    }
}

/// Lost for `why`, with no exit details.
pub fn lost(why: &'static str) -> Outcome {
    Outcome::Lost {
        reason: why,
        code: None,
        signal: None,
    }
}

/// How a reported end is stored (§3.6): an exit as `exited`; a shutdown
/// as `stopped` / `runner_shutdown`; a stop the server asked for as the
/// pending stop (with the requester); anything else (`failed`, an unknown
/// `how`, reason or state, or a stop nobody here asked for) as `lost` /
/// `runner_lost`, keeping any exit code or signal.
fn outcome_of(e: Option<&Ended>, stop_pending: bool) -> Outcome {
    let Some(e) = e else {
        return lost(reason::RUNNER_LOST);
    };
    let (code, signal) = (e.code, e.signal.map(i64::from));
    match (e.how, e.reason) {
        (EndedHow::Exited, _) => Outcome::Exited { code, signal },
        (EndedHow::Stopped, Some(EndedReason::RunnerShutdown)) => Outcome::Stopped {
            reason: reason::RUNNER_SHUTDOWN,
            code,
            signal,
        },
        (EndedHow::Stopped, Some(EndedReason::Requested)) if stop_pending => Outcome::Stopped {
            // The pending stop's reason is kept by `end_in`.
            reason: reason::RUNNER_LOST,
            code,
            signal,
        },
        _ => Outcome::Lost {
            reason: reason::RUNNER_LOST,
            code,
            signal,
        },
    }
}

/// Reconcile one report from credential `key` against the rows, in the
/// caller's transaction (§3.6).
pub(crate) fn reconcile_in(
    tx: &Connection,
    key: &str,
    served: &HashMap<String, i64>,
    report: &ParsedReport,
    known: &HashMap<String, Live>,
) -> anyhow::Result<Reconciled> {
    let mut out = reconcile_entries_in(tx, key, report, known, |row, _| {
        Ok(if served.get(&row.space_id) == Some(&row.fence) {
            EntryAccess::Current
        } else {
            EntryAccess::AssignmentChanged
        })
    })?;
    let present: HashSet<&str> = report.tasks.iter().map(|task| task.id.as_str()).collect();
    reconcile_omissions(tx, key, report, known, &present, &mut out)?;
    Ok(out)
}

enum EntryAccess {
    Current,
    AssignmentChanged,
    Refused,
    Deferred,
}

fn reconcile_entries_in(
    tx: &Connection,
    key: &str,
    report: &ParsedReport,
    known: &HashMap<String, Live>,
    mut access: impl FnMut(&TaskRow, &ReportedTask) -> anyhow::Result<EntryAccess>,
) -> anyhow::Result<Reconciled> {
    let mut out = Reconciled::default();
    let mut terminals = Vec::new();
    let now = now_ms();
    for id in &report.rejected {
        out.refuse(id);
    }
    for t in &report.tasks {
        let row = get_in(tx, &t.id)?;
        let Some(row) = row.filter(|r| r.runner_key == key && r.space_id == t.space_id) else {
            out.refuse(&t.id);
            continue;
        };
        match access(&row, t)? {
            EntryAccess::Current => {}
            EntryAccess::Deferred => continue,
            EntryAccess::AssignmentChanged => {
                out.ended
                    .extend(end_runner_changed(tx, std::slice::from_ref(&row.id))?);
                out.refuse(&t.id);
                continue;
            }
            EntryAccess::Refused => {
                out.refuse(&t.id);
                continue;
            }
        }
        if row
            .instance
            .as_deref()
            .is_some_and(|i| i != report.instance)
        {
            if row.state.is_live() || t.state == ReportedState::Running {
                out.refuse(&t.id);
            }
            continue;
        }
        // Defer same-instance entries outside this scan's cutoff: Stop or
        // Forget here could kill the newer registration a later scan owns.
        if row.reg_gen.is_some_and(|g| g as u64 > report.generation) {
            continue;
        }
        let registered = row.registered_by(&report.instance, report.generation);
        if t.state != ReportedState::Running && !registered {
            // Before start_ack only the start result may report an end.
            // A subsequent report can end a task that result says ran.
            continue;
        }
        match (t.state, row.state) {
            (ReportedState::Running, s) if s.is_live() => {
                // Legacy may observe a running start early; its output is
                // not authoritative until the exact registration is known.
                out.changed |= row.instance.is_none() || row.state == TaskState::Starting;
                if row.instance.is_none() {
                    let started = t.started_at.min(now).max(row.created_at);
                    tx.execute(
                        "UPDATE runner_tasks SET instance = ?2, reg_gen = ?3,
                             started_at = coalesce(started_at, ?4),
                             state = CASE WHEN state = 'starting' THEN 'running' ELSE state END
                         WHERE id = ?1",
                        params![row.id, report.instance, report.generation as i64, started],
                    )?;
                } else if row.state == TaskState::Starting {
                    tx.execute(
                        "UPDATE runner_tasks SET state = 'running' WHERE id = ?1 AND state = 'starting'",
                        [&row.id],
                    )?;
                }
                if row.state == TaskState::Stopping {
                    out.stop.push(row.id.clone());
                }
                if registered {
                    out.live
                        .push((row.id.clone(), t.tail.clone(), t.output_bytes));
                }
            }
            (ReportedState::Running, _) => {
                out.refuse(&t.id);
                continue;
            }
            (_, s) if s.is_live() => {
                let how = if t.state == ReportedState::Ended {
                    outcome_of(t.ended.as_ref(), s == TaskState::Stopping)
                } else {
                    Outcome::Lost {
                        reason: reason::RUNNER_LOST,
                        code: t.ended.and_then(|e| e.code),
                        signal: t.ended.and_then(|e| e.signal).map(i64::from),
                    }
                };
                // The runner's own final tail, else the last running tail
                // (provisional: a later real one replaces it).
                let tail_confirmed = t.tail.is_some();
                let tail = t
                    .tail
                    .clone()
                    .or_else(|| known.get(&row.id).and_then(|l| l.tail.clone()));
                let end = End {
                    how,
                    tail,
                    tail_confirmed,
                    output_bytes: Some(t.output_bytes),
                    wake: None,
                };
                let ended = if t.state == ReportedState::Ended {
                    terminal_receipts::end_from_runner(tx, &row, end)?
                } else {
                    end_in(tx, &row.id, end)?
                };
                if let Some(ended) = ended {
                    out.ended.push(ended);
                }
            }
            (_, _) => {
                // Already ended here: idempotent. A late final tail fills a
                // missing or provisional one, once.
                if t.state == ReportedState::Ended
                    && row.instance.as_deref() == Some(report.instance.as_str())
                    && let Some(tail) = &t.tail
                    && !row.final_tail_confirmed
                    && wire::is_clean_text(tail)
                    && terminal_receipts::permits_late_tail(tx, &row, report, t)?
                {
                    tx.execute(
                        "UPDATE runner_tasks SET final_tail = ?2, final_tail_confirmed = 1
                         WHERE id = ?1 AND final_tail_confirmed = 0",
                        params![row.id, wire::tail_of(tail, wire::TAIL_BYTES)],
                    )?;
                }
            }
        }
        if let Some(current) = get_in(tx, &t.id)? {
            if current.registered_by(&report.instance, report.generation)
                && current.state != TaskState::Lost
            {
                out.readable.insert(t.id.clone());
            }
            if terminals.len() < wire::paging::MAX_TERMINAL_IDS
                && terminal_receipts::matches_entry(tx, &current, report, t)?
            {
                terminals.push(t.id.clone());
            }
        }
    }
    out.terminal_ids = wire::paging::TerminalIds::try_new(terminals).map_err(anyhow::Error::msg)?;
    out.changed |= !out.ended.is_empty();
    Ok(out)
}

fn reconcile_omissions(
    tx: &Connection,
    key: &str,
    report: &ParsedReport,
    known: &HashMap<String, Live>,
    present: &HashSet<&str>,
    out: &mut Reconciled,
) -> anyhow::Result<()> {
    // Lost: rows of this credential the report can't account for.
    let rows = rows_where(
        tx,
        "runner_key = ?1 AND state IN ('running', 'stopping') AND instance IS NOT NULL",
        [key],
    )?;
    for row in rows {
        let why = if row.instance.as_deref() != Some(report.instance.as_str()) {
            Some(reason::RUNNER_RESTARTED)
        } else if !present.contains(row.id.as_str())
            && row.reg_gen.is_none_or(|g| report.generation as i64 >= g)
        {
            Some(reason::RUNNER_LOST)
        } else {
            None
        };
        if let Some(why) = why
            && let Some(e) = end_in(
                tx,
                &row.id,
                End {
                    how: lost(why),
                    tail: known.get(&row.id).and_then(|l| l.tail.clone()),
                    tail_confirmed: false,
                    output_bytes: known.get(&row.id).map(|l| l.output_bytes),
                    wake: None,
                },
            )?
        {
            out.ended.push(e);
        }
    }
    for list in [&mut out.stop, &mut out.forget] {
        list.sort();
        list.dedup();
    }
    out.changed |= !out.ended.is_empty();
    Ok(())
}

/// Record that `key` reported (as `instance`) at `at`.
pub(crate) fn record_report_in(
    tx: &Connection,
    key: &str,
    instance: &str,
    at: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO runner_task_reports (runner_key, instance, reported_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (runner_key) DO UPDATE SET instance = ?2,
             reported_at = max(reported_at, ?3)",
        params![key, instance, at],
    )?;
    Ok(())
}

/// The runner token this request presented (the extractor accepted it).
pub(crate) fn presented_token(headers: &axum::http::HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(axum::http::header::AUTHORIZATION).iter();
    let v = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let v = v.to_str().ok()?.trim();
    let (scheme, token) = v.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|t| t.starts_with(crate::auth::RUNNER_TOKEN_PREFIX))
}

/// What authenticated a report, rechecked in the reconciling transaction.
#[derive(Clone, Debug)]
pub(crate) struct ReportAuth {
    pub credential: RunnerCredential,
    /// The presented token's hash.
    pub token_hash: Vec<u8>,
    /// The Spaces and runner generations it was authenticated for.
    pub spaces: Vec<(String, u64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReportRefused {
    /// The token no longer belongs to this credential (rotated, revoked,
    /// reissued): `401`.
    Credential,
    /// Its Spaces or their runner generations changed since it was
    /// authenticated: `409` (the runner retries).
    AssignmentChanged,
    Paged,
}

/// Recheck, in the caller's transaction, that the presented token still
/// is this credential and that it serves exactly the Spaces and
/// generations it was authenticated for; then reconcile. A refusal changes
/// nothing.
#[cfg(test)]
pub(crate) fn reconcile_report_in(
    tx: &Connection,
    auth: &ReportAuth,
    key: &str,
    report: &ParsedReport,
    known: &HashMap<String, Live>,
) -> anyhow::Result<Result<Reconciled, ReportRefused>> {
    if let Err(refused) = verify_legacy_auth(tx, auth, key)? {
        return Ok(Err(refused));
    }
    Ok(Ok(reconcile_legacy_in(tx, auth, key, report, known)?))
}

fn reconcile_legacy_in(
    tx: &Connection,
    auth: &ReportAuth,
    key: &str,
    report: &ParsedReport,
    known: &HashMap<String, Live>,
) -> anyhow::Result<Reconciled> {
    let dedicated = auth.spaces.first().map(|s| s.0.clone());
    let served = served_in(tx, &auth.credential, dedicated.as_deref())?;
    reconcile_in(tx, key, &served, report, known)
}

fn verify_legacy_auth(
    tx: &Connection,
    auth: &ReportAuth,
    key: &str,
) -> rusqlite::Result<Result<(), ReportRefused>> {
    if let Err(refused) = verify_report_auth(tx, auth)? {
        return Ok(Err(refused));
    }
    if paging::active_in(tx, key)? {
        return Ok(Err(ReportRefused::Paged));
    }
    Ok(Ok(()))
}

fn verify_report_auth(
    tx: &Connection,
    auth: &ReportAuth,
) -> rusqlite::Result<Result<(), ReportRefused>> {
    if !live_report_credential(tx, auth)? {
        return Ok(Err(ReportRefused::Credential));
    }
    verify_report_assignment(tx, auth)
}

fn live_report_credential(tx: &Connection, auth: &ReportAuth) -> rusqlite::Result<bool> {
    match &auth.credential {
        RunnerCredential::Registered { runner_id } => tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM runners WHERE id = ?1 AND token_hash = ?2)",
            params![runner_id, auth.token_hash],
            |r| r.get(0),
        ),
        RunnerCredential::Dedicated => {
            let Some((sid, _)) = auth.spaces.first() else {
                return Ok(false);
            };
            tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM spaces WHERE id = ?1 AND runner_token_hash = ?2)",
                params![sid, auth.token_hash],
                |r| r.get(0),
            )
        }
    }
}

fn verify_report_assignment(
    tx: &Connection,
    auth: &ReportAuth,
) -> rusqlite::Result<Result<(), ReportRefused>> {
    let mut now_serving: Vec<(String, u64)> = match &auth.credential {
        RunnerCredential::Registered { runner_id } => {
            crate::scope::served_by_runner_in(tx, runner_id)?
                .into_iter()
                .map(|s| (s.scope_id, s.generation))
                .collect()
        }
        RunnerCredential::Dedicated => {
            let Some(space) = tx
                .query_row(
                    "SELECT id, runner_generation FROM spaces WHERE runner_token_hash = ?1",
                    [&auth.token_hash],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)),
                )
                .optional()?
            else {
                return Ok(Err(ReportRefused::AssignmentChanged));
            };
            vec![space]
        }
    };
    let mut authenticated = auth.spaces.clone();
    now_serving.sort();
    authenticated.sort();
    if now_serving != authenticated {
        // Still this credential, but what it serves moved on: the runner
        // reports again and is authenticated afresh.
        return Ok(Err(ReportRefused::AssignmentChanged));
    }
    Ok(Ok(()))
}

fn key_of(runner: &Runner) -> String {
    crate::updates::runner_key(runner)
}

/// `POST /v1/runner/tasks` (runner credential). The answer is at most
/// [`wire::MAX_REPORT_BYTES`] ([`TaskOrders::into_response`]): `forget` ids
/// and read orders that don't fit wait for a later response; if the `stop`
/// list alone doesn't fit, `413` with no body (the runner stops everything).
async fn post_report(
    State(state): State<AppState>,
    runner: Runner,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult<Response> {
    let parsed = parse_report(&body).map_err(|e| {
        if body.len() > wire::MAX_REPORT_BYTES {
            ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, e)
        } else {
            ApiError::bad_request(e)
        }
    });
    let k = key_of(&runner);
    let auth = ReportAuth {
        credential: runner.credential.clone(),
        token_hash: crate::auth::runner_token_hash(
            presented_token(&headers).ok_or_else(ApiError::unauthorized)?,
        ),
        spaces: runner.spaces.clone(),
    };
    let tasks = state.tasks.clone();
    db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Err(refused) = verify_legacy_auth(&tx, &auth, &k)? {
            return Ok(Err(refused.error()));
        }
        let r = match parsed {
            Ok(report) => report,
            Err(e) => return Ok(Err(e)),
        };
        let mut inner = tasks.lock();
        let known = r
            .tasks
            .iter()
            .filter_map(|t| {
                inner
                    .live
                    .get(&(k.clone(), t.id.clone()))
                    .map(|l| (t.id.clone(), l.clone()))
            })
            .collect();
        let done = reconcile_legacy_in(&tx, &auth, &k, &r, &known)?;
        let now = now_ms();
        let due = inner
            .report_written
            .get(&k)
            .is_none_or(|(i, at)| *i != r.instance || now - at >= REPORT_WRITE_EVERY_MS);
        let written = due || done.changed;
        if written {
            record_report_in(&tx, &k, &r.instance, now)?;
        }
        // Select only reads for tasks that this instance still serves in
        // the authenticated assignment snapshot. Keep the queue locked
        // through commit; no answer or order is released on rollback.
        let eligible: HashSet<_> = inner
            .reads
            .get(&k)
            .into_iter()
            .flatten()
            .filter(|o| done.readable.contains(&o.task_id))
            .take(wire::MAX_READS_PER_ORDER)
            .map(|o| o.id.clone())
            .collect();
        tx.commit()?;
        let key = k;
        let report = r;
        let mut orders = TaskOrders {
            stop: done.stop,
            forget: done.forget,
            reads: Vec::new(),
        };
        {
            inner.reports.insert(key.clone(), now);
            if written {
                inner
                    .report_written
                    .insert(key.clone(), (report.instance.clone(), now));
            }
            for (id, tail, bytes) in done.live {
                let l = inner.live.entry((key.clone(), id)).or_default();
                if tail.is_some() {
                    l.tail = tail;
                }
                l.output_bytes = bytes;
            }
            // A forget order can name an unverified or foreign entry.
            // Only committed ends and the sweeper invalidate the cache.
            if let Some(earlier) = inner.deferred_forget.remove(&key) {
                orders.forget.extend(earlier);
                orders.forget.sort();
                orders.forget.dedup();
            }
            for id in &report.rejected_reads {
                // Dropping the sender fails the wait (the stored tail is used).
                if inner.waiting.get(id).is_some_and(|w| w.key == key) {
                    inner.waiting.remove(id);
                }
            }
            for a in report.reads {
                let ours = inner.waiting.get(&a.id).is_some_and(|w| {
                    w.key == key && w.task_id == a.task_id && done.readable.contains(&a.task_id)
                });
                if ours && let Some(w) = inner.waiting.remove(&a.id) {
                    let _ = w.tx.send(a);
                }
            }
            if let Some(q) = inner.reads.get_mut(&key) {
                q.retain(|o| {
                    if eligible.contains(&o.id) {
                        orders.reads.push(o.clone());
                        false
                    } else {
                        true
                    }
                });
                if q.is_empty() {
                    inner.reads.remove(&key);
                }
            }
        }
        let (forget, reads) = (orders.forget.clone(), orders.reads.clone());
        let (response, deferred_forget, deferred_reads) =
            match wire::paging::encode_legacy_reply(orders, &done.terminal_ids) {
                OrdersResponse::Send {
                    body,
                    deferred_forget,
                    deferred_reads,
                } => (
                    (
                        StatusCode::OK,
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        body,
                    )
                        .into_response(),
                    deferred_forget,
                    deferred_reads,
                ),
                OrdersResponse::TooLarge => (
                    StatusCode::from_u16(wire::ORDERS_TOO_LARGE_STATUS)
                        .unwrap_or(StatusCode::PAYLOAD_TOO_LARGE)
                        .into_response(),
                    forget,
                    reads,
                ),
            };
        if !deferred_forget.is_empty() {
            inner.deferred_forget.insert(key.clone(), deferred_forget);
        }
        if !deferred_reads.is_empty() {
            let q = inner.reads.entry(key).or_default();
            for o in deferred_reads.into_iter().rev() {
                q.push_front(o);
            }
        }
        drop(inner);
        tasks.announce(&done.ended);
        Ok(Ok(response))
    })
    .await?
}

impl ReportRefused {
    fn error(self) -> ApiError {
        match self {
            Self::Credential => ApiError::unauthorized(),
            Self::AssignmentChanged => {
                ApiError::conflict("this runner's Spaces changed while the request was read; retry")
            }
            Self::Paged => ApiError::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "runner uses paged task reports",
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// The sweeper
// ---------------------------------------------------------------------------

/// Start the sweeper (once per process).
pub fn spawn(state: AppState) {
    paging::spawn(state.clone());
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SWEEP_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            // Once graceful shutdown begins, a handed-over successor
            // receives the reports: never mark tasks lost from here.
            if state.decisions.shutting_down() {
                break;
            }
            if let Err(e) = sweep_once(&state).await {
                tracing::error!(error = %format!("{e:#}"), "background task sweep");
            }
        }
    });
}

/// What a sweep needs from memory.
#[derive(Clone, Debug, Default)]
pub(crate) struct SweepInput {
    /// When each runner key last reported.
    pub reports: HashMap<String, i64>,
    /// When this process started (the baseline after a restart).
    pub since: i64,
    /// How long a start may take before its row is deleted.
    pub start_grace_ms: i64,
    /// Live output by (runner key, task id).
    pub known: HashMap<(String, String), Live>,
}

/// One sweep at `now`, in the caller's transaction: fenced-off tasks end
/// (`runner_changed`), starts that never reached a runner are deleted,
/// tasks of runners silent for [`LOST_AFTER_MS`] are lost
/// (`runner_unreachable`), and ended rows past `ended_tasks_kept_days` are
/// deleted. Returns the ended tasks and the ids still live.
pub(crate) fn sweep_in(
    tx: &Connection,
    now: i64,
    input: &SweepInput,
) -> anyhow::Result<(Vec<TaskEnded>, HashSet<String>)> {
    let mut ended = end_runner_changed(tx, &fenced_off_in(tx, None)?)?;
    tx.execute(
        "DELETE FROM runner_tasks WHERE start_ack = 0 AND state IN ('starting', 'running', 'stopping')
           AND created_at < ?1",
        [now - input.start_grace_ms],
    )?;
    let rows = rows_where(
        tx,
        "state IN ('running', 'stopping') AND instance IS NOT NULL",
        [],
    )?;
    for row in rows {
        // Another server process on this database may be the one receiving
        // the reports: its writes count too.
        let stored: i64 = tx
            .query_row(
                "SELECT reported_at FROM runner_task_reports WHERE runner_key = ?1",
                [&row.runner_key],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let last = input
            .reports
            .get(&row.runner_key)
            .copied()
            .unwrap_or(0)
            .max(stored)
            .max(input.since)
            .max(row.started_at.unwrap_or(0));
        if now - last < LOST_AFTER_MS {
            continue;
        }
        let known = input.known.get(&(row.runner_key.clone(), row.id.clone()));
        if let Some(e) = end_in(
            tx,
            &row.id,
            End {
                how: lost(reason::RUNNER_UNREACHABLE),
                tail: known.and_then(|l| l.tail.clone()),
                tail_confirmed: false,
                output_bytes: known.map(|l| l.output_bytes),
                wake: None,
            },
        )? {
            ended.push(e);
        }
    }
    tx.execute(
        "DELETE FROM runner_task_reports WHERE reported_at < ?1",
        [now - 86_400_000],
    )?;
    let keep = crate::admin_settings::task_retention(tx)?;
    tx.execute(
        &format!("DELETE FROM runner_tasks WHERE state IN {ENDED} AND ended_at < ?1"),
        [now - i64::from(keep.ended_tasks_kept_days) * 86_400_000],
    )?;
    let mut stmt = tx.prepare(&format!(
        "SELECT id FROM runner_tasks WHERE state IN {LIVE}"
    ))?;
    let live: HashSet<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    Ok((ended, live))
}

/// [`sweep_in`] now, then the memory it leaves behind. Does nothing once
/// graceful shutdown has begun.
pub async fn sweep_once(state: &AppState) -> anyhow::Result<()> {
    if state.decisions.shutting_down() {
        return Ok(());
    }
    // Also picks up a durable publication left by a previous process, or
    // retries after a transient worker error.
    if paging::sweep_once(state).await? {
        state.tasks.paging_sweep.notify_one();
    }
    let limits = &state.config.limits;
    let input = {
        let inner = state.tasks.lock();
        SweepInput {
            reports: inner.reports.clone(),
            since: state.tasks.started_at,
            start_grace_ms: (limits.claim_timeout + limits.run_timeout).as_millis() as i64
                + START_GRACE_MS,
            known: inner.live.clone(),
        }
    };
    let (ended, live_ids) = state
        .db
        .call(move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let out = sweep_in(&tx, now_ms(), &input)?;
            tx.commit()?;
            Ok(out)
        })
        .await?;
    {
        let mut inner = state.tasks.lock();
        inner.live.retain(|(_, id), _| live_ids.contains(id));
        let now = now_ms();
        // Keys that stopped reporting long ago.
        inner.reports.retain(|_, at| now - *at < LOST_AFTER_MS * 30);
    }
    state.tasks.announce(&ended);
    // Revisit pending work even if this sweep didn't end any tasks.
    state.tasks.ended().notify_one();
    Ok(())
}

// ---------------------------------------------------------------------------
// People's API
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ListFilter {
    /// Starting, running and stopping.
    Live,
    /// Ended within the visible window.
    Ended,
    All,
}

/// The Space's tasks: live ones newest first, then ended ones within
/// `ended_tasks_visible_hours`, newest first.
pub fn list_in(conn: &Connection, sid: &str, filter: ListFilter) -> anyhow::Result<Vec<TaskRow>> {
    let mut out = Vec::new();
    if filter != ListFilter::Ended {
        out.extend(rows_where(
            conn,
            &format!("space_id = ?1 AND state IN {LIVE} ORDER BY created_at DESC, id"),
            [sid],
        )?);
    }
    if filter != ListFilter::Live {
        let hours = crate::admin_settings::task_retention(conn)?.ended_tasks_visible_hours;
        let since = now_ms() - i64::from(hours) * 3_600_000;
        out.extend(rows_where(
            conn,
            &format!(
                "space_id = ?1 AND state IN {ENDED} AND ended_at >= ?2 ORDER BY ended_at DESC, id"
            ),
            params![sid, since],
        )?);
    }
    Ok(out)
}

/// One task as members see it.
pub(crate) fn view_in(
    conn: &Connection,
    t: &TaskRow,
    tasks: &Tasks,
    now: i64,
) -> anyhow::Result<Value> {
    let (room_name, thread) = if crate::scope::Scope::is_chat_id(&t.space_id) {
        crate::scope::chat_conversation_name_in(conn, &t.space_id, &t.room_id)?
    } else {
        let room = Db::room_in(conn, &t.space_id, &t.room_id)?;
        (
            room.as_ref().map(|r| r.name.clone()),
            room.as_ref().is_some_and(|r| r.parent_room_id.is_some()),
        )
    };
    let (tail, output_bytes) = if t.state.is_live() {
        match tasks.live_output(&t.runner_key, &t.id) {
            Some((tail, b)) => (tail, b as i64),
            None => (None, t.output_bytes),
        }
    } else {
        (t.final_tail.clone(), t.output_bytes)
    };
    let offline = matches!(t.state, TaskState::Running | TaskState::Stopping)
        && tasks.offline(&t.runner_key, t.started_at, now);
    Ok(json!({
        "id": t.id,
        "label": t.label,
        "command": t.command,
        "room_id": t.room_id,
        "room_name": room_name,
        "thread": thread,
        "started_by": {
            "id": t.started_by,
            "name": display_name_in(conn, &t.started_by)?,
            "member": is_member_in(conn, &t.space_id, &t.started_by)?,
        },
        "agent": agent_json_in(conn, &t.space_id, &t.agent_id)?,
        "run_id": t.run_id,
        "state": t.state.as_str(),
        "runner_offline": offline,
        "exit_code": t.exit_code,
        "signal": t.signal,
        "stop_reason": t.stop_reason,
        "stopped_by": stopped_by_in(conn, t)?,
        "created_at": rfc3339_utc(t.created_at),
        "started_at": t.started_at.and_then(rfc3339_utc),
        "ended_at": t.ended_at.and_then(rfc3339_utc),
        "output_bytes": output_bytes,
        "tail": tail,
    }))
}

/// Tasks per page of `GET /v1/spaces/{sid}/tasks` by default, and at most.
pub const PAGE_DEFAULT: usize = 50;
pub const PAGE_MAX: usize = 200;

/// Where a page of the tasks list resumes. A traversal is bound to the
/// moment its first page was read (`at`): a task belongs to the live group
/// if it was live then (live now, or ended after `at`), else to the ended
/// group, and only tasks created by `at` are listed. Within a group the
/// sort key (room first, then time, then id) never changes, so tasks that
/// start or end between pages are neither repeated nor skipped. Opaque to
/// clients.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    scope: [u8; 32],
    at: i64,
    revision: i64,
    since: i64,
    group: i64,
    here: i64,
    neg_time: i64,
    id: String,
}

impl Cursor {
    fn cipher() -> XChaCha20Poly1305 {
        // Cursors last for this server process, not across restarts.
        static KEY: OnceLock<[u8; 32]> = OnceLock::new();
        XChaCha20Poly1305::new_from_slice(KEY.get_or_init(|| {
            let mut key = [0; 32];
            getrandom::fill(&mut key).expect("secure randomness for task cursors");
            key
        }))
        .expect("fixed-length task cursor key")
    }

    fn scope(sid: &str, filter: ListFilter, here: Option<&str>) -> [u8; 32] {
        Sha256::digest(serde_json::to_vec(&(sid, filter, here)).expect("cursor scope serializes"))
            .into()
    }

    pub fn encode(&self) -> String {
        let mut nonce = [0; 24];
        getrandom::fill(&mut nonce).expect("secure randomness for task cursor nonce");
        let content = serde_json::to_vec(self).expect("cursor serializes");
        let sealed = Self::cipher()
            .encrypt(&XNonce::from(nonce), content.as_slice())
            .expect("bounded task cursor seals");
        let mut token = nonce.to_vec();
        token.extend(sealed);
        URL_SAFE_NO_PAD.encode(token)
    }

    pub fn parse(s: &str) -> Option<Cursor> {
        if s.len() > 1024 {
            return None;
        }
        let token = URL_SAFE_NO_PAD.decode(s).ok()?;
        let (nonce, sealed) = token.split_at_checked(24)?;
        let nonce: [u8; 24] = nonce.try_into().ok()?;
        let content = Self::cipher().decrypt(&XNonce::from(nonce), sealed).ok()?;
        serde_json::from_slice(&content).ok()
    }
}

/// One page of the Space's tasks: those live when the traversal began
/// (newest first), then those ended within `ended_tasks_visible_hours` of
/// it (most recently ended first); in each group the tasks of room `here`
/// come first. `after` continues a traversal (its first page is read at
/// `now`). Returns the rows (with their current state) and the cursor of
/// the next page, if there is one. Nothing is capped: every task is
/// reachable by paging; tasks created after the first page wait for a new
/// traversal.
pub fn list_page_in(
    conn: &Connection,
    sid: &str,
    filter: ListFilter,
    here: Option<&str>,
    after: Option<&Cursor>,
    limit: usize,
) -> anyhow::Result<(Vec<TaskRow>, Option<Cursor>)> {
    list_page_at(conn, sid, filter, here, after, limit, now_ms())
}

fn list_page_at(
    conn: &Connection,
    sid: &str,
    filter: ListFilter,
    here: Option<&str>,
    after: Option<&Cursor>,
    limit: usize,
    now: i64,
) -> anyhow::Result<(Vec<TaskRow>, Option<Cursor>)> {
    let at = after.map_or(now, |c| c.at);
    let scope = Cursor::scope(sid, filter, here);
    anyhow::ensure!(
        after.is_none_or(|c| c.scope == scope),
        "task cursor belongs to a different list"
    );
    let current_since = now
        - i64::from(crate::admin_settings::task_retention(conn)?.ended_tasks_visible_hours)
            * 3_600_000;
    let (revision, since) = match after {
        Some(c) => (c.revision, c.since.max(current_since)),
        None => (
            conn.query_row("SELECT revision FROM runner_task_revision", [], |r| {
                r.get(0)
            })?,
            current_since,
        ),
    };
    let (live, ended) = match filter {
        ListFilter::Live => (true, false),
        ListFilter::Ended => (false, true),
        ListFilter::All => (true, true),
    };
    let limit = limit.clamp(1, PAGE_MAX);
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS}, grp, here, neg_time FROM (
             SELECT *,
                 CASE WHEN ended_at IS NULL OR ended_rev > ?11 THEN 0 ELSE 1 END AS grp,
                 CASE WHEN room_id IS ?2 THEN 0 ELSE 1 END AS here,
                 -(CASE WHEN ended_at IS NULL OR ended_rev > ?11 THEN created_at ELSE ended_at END)
                     AS neg_time
             FROM runner_tasks
             WHERE space_id = ?1 AND created_rev <= ?11)
         WHERE ((?3 AND grp = 0) OR (?4 AND grp = 1 AND ended_at >= ?5))
           AND (ended_at IS NULL OR ended_at >= ?5)
           AND (?6 IS NULL OR (grp, here, neg_time, id) > (?6, ?7, ?8, ?9))
         ORDER BY grp, here, neg_time, id
         LIMIT ?10"
    ))?;
    let rows = stmt.query_map(
        params![
            sid,
            here,
            live,
            ended,
            since,
            after.map(|c| c.group),
            after.map(|c| c.here),
            after.map(|c| c.neg_time),
            after.map(|c| c.id.as_str()),
            (limit + 1) as i64,
            revision,
        ],
        |r| {
            Ok((
                row_of(r)?,
                Cursor {
                    scope,
                    at,
                    revision,
                    since,
                    group: r.get(26)?,
                    here: r.get(27)?,
                    neg_time: r.get(28)?,
                    id: r.get(0)?,
                },
            ))
        },
    )?;
    let mut rows = rows.collect::<Result<Vec<_>, _>>()?;
    let next = if rows.len() > limit {
        rows.truncate(limit);
        rows.last().map(|(_, c)| c.clone())
    } else {
        None
    };
    Ok((rows.into_iter().map(|(t, _)| t).collect(), next))
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    room_id: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// What `GET /v1/spaces/{sid}/tasks` reads, in one snapshot.
fn tasks_page_in(
    conn: &Connection,
    state: &AppState,
    sid: &str,
    filter: ListFilter,
    here: Option<&str>,
    after: Option<&Cursor>,
    limit: usize,
) -> anyhow::Result<Value> {
    let now = now_ms();
    let runner = runner_view_in(conn, state, sid, now)?;
    let (running, running_here): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(room_id = ?2), 0) FROM runner_tasks
         WHERE space_id = ?1 AND state IN ('running', 'stopping')",
        params![sid, here],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (rows, next) = list_page_at(conn, sid, filter, here, after, limit, now)?;
    let tasks = rows
        .iter()
        .map(|t| view_in(conn, t, &state.tasks, now))
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(json!({
        "runner": runner,
        "counts": {"running": running, "running_here": running_here},
        "tasks": tasks,
        "next_cursor": next.map(|c| c.encode()),
    }))
}

/// `GET /v1/spaces/{sid}/tasks?room_id=&state=running|ended|all&cursor=&limit=`
/// (members). Pages of `limit` tasks (default [`PAGE_DEFAULT`], at most
/// [`PAGE_MAX`]); `next_cursor` is null on the last page. `counts` are
/// always the Space's totals. Membership, the runner, counts and rows are
/// read in one snapshot; not a member there is 404.
async fn get_tasks(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    if crate::config::validate_id(&sid).is_err() {
        return Err(ApiError::not_found("no such Space"));
    }
    let st = state.clone();
    db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction()?;
        if !is_member_in(&tx, &sid, &who.id)? {
            return Ok(Err(ApiError::not_found("no such Space")));
        }
        let (filter, after, limit) = match list_options(&q) {
            Ok(options) => options,
            Err(err) => return Ok(Err(err)),
        };
        if after
            .as_ref()
            .is_some_and(|c| c.scope != Cursor::scope(&sid, filter, q.room_id.as_deref()))
        {
            return Ok(Err(ApiError::bad_request("invalid cursor")));
        }
        let page = tasks_page_in(
            &tx,
            &st,
            &sid,
            filter,
            q.room_id.as_deref(),
            after.as_ref(),
            limit,
        )?;
        tx.commit()?;
        Ok(Ok(Json(page)))
    })
    .await?
}

/// `GET /v1/chat/tasks?conversation=&state=&cursor=&limit=` (your own Chat's):
/// the same pages as a Space's, for the background tasks started from your
/// main Chat and its threads. `conversation` is `main` or a Chat thread.
async fn get_chat_tasks(
    State(state): State<AppState>,
    who: Human,
    Query(q): Query<ChatListQuery>,
) -> ApiResult<Json<Value>> {
    let st = state.clone();
    db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction()?;
        let Some(chat) = crate::scope::chat_scope_of_user_in(&tx, &who.id)? else {
            return Ok(Ok(Json(json!({
                "runner": null,
                "counts": {"running": 0, "running_here": 0},
                "tasks": [],
                "next_cursor": null,
            }))));
        };
        let sid = chat.scope_id;
        let list = ListQuery {
            room_id: q.conversation.clone(),
            state: q.state.clone(),
            cursor: q.cursor.clone(),
            limit: q.limit,
        };
        let (filter, after, limit) = match list_options(&list) {
            Ok(options) => options,
            Err(err) => return Ok(Err(err)),
        };
        if after
            .as_ref()
            .is_some_and(|c| c.scope != Cursor::scope(&sid, filter, q.conversation.as_deref()))
        {
            return Ok(Err(ApiError::bad_request("invalid cursor")));
        }
        let page = tasks_page_in(
            &tx,
            &st,
            &sid,
            filter,
            q.conversation.as_deref(),
            after.as_ref(),
            limit,
        )?;
        tx.commit()?;
        Ok(Ok(Json(page)))
    })
    .await?
}

#[derive(Deserialize)]
struct ChatListQuery {
    conversation: Option<String>,
    state: Option<String>,
    cursor: Option<String>,
    limit: Option<usize>,
}

/// `POST /v1/chat/tasks/{tid}/stop` (your own Chat's tasks): `202`; ended
/// `409`; another's or unknown `404`.
async fn post_chat_stop(
    State(state): State<AppState>,
    who: Human,
    Path(tid): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    crate::api::empty_object(&body)?;
    if !wire::valid_task_id(&tid) {
        return Err(ApiError::not_found("no such task"));
    }
    let uid = who.id.clone();
    let Some(chat) = db(&state, move |db| {
        Ok(crate::scope::chat_scope_of_user_in(&db.lock(), &uid)?)
    })
    .await?
    else {
        return Err(ApiError::not_found("no such task"));
    };
    match request_stop(
        &state,
        &chat.scope_id,
        &tid,
        Stopper::Person(who.id.clone()),
    )
    .await
    .map_err(ApiError::internal)?
    {
        StopOutcome::Stopping | StopOutcome::AlreadyStopping => {
            Ok((StatusCode::ACCEPTED, Json(json!({"state": "stopping"}))))
        }
        StopOutcome::Ended(s) => Err(ApiError::conflict(format!(
            "this task already ended ({})",
            s.as_str()
        ))),
        StopOutcome::NotFound => Err(ApiError::not_found("no such task")),
    }
}

fn list_options(q: &ListQuery) -> ApiResult<(ListFilter, Option<Cursor>, usize)> {
    let filter = match q.state.as_deref() {
        None | Some("all") => ListFilter::All,
        Some("running") => ListFilter::Live,
        Some("ended") => ListFilter::Ended,
        Some(_) => return Err(ApiError::bad_request("state must be running, ended or all")),
    };
    let after = match q.cursor.as_deref() {
        None | Some("") => None,
        Some(c) => Some(Cursor::parse(c).ok_or_else(|| ApiError::bad_request("invalid cursor"))?),
    };
    let limit = match q.limit {
        None => PAGE_DEFAULT,
        Some(n) if (1..=PAGE_MAX).contains(&n) => n,
        Some(_) => {
            return Err(ApiError::bad_request(format!(
                "limit must be 1..={PAGE_MAX}"
            )));
        }
    };
    Ok((filter, after, limit))
}

/// The `runner` object of the tasks list: null without a runner.
fn runner_view_in(
    conn: &Connection,
    state: &AppState,
    sid: &str,
    now: i64,
) -> anyhow::Result<Value> {
    let Some((key, _)) = assignment_in(conn, sid)? else {
        return Ok(Value::Null);
    };
    let (support, _) = crate::runner_caps::tasks_support_in(conn, sid)?;
    let last = state.tasks.last_report(&key);
    let claimed = crate::updates::last_seen(state, &key).is_some_and(|(_, on)| on);
    Ok(json!({
        "tasks": support.as_str(),
        "online": claimed || last.is_some_and(|at| now - at < LOST_AFTER_MS),
        "last_report_at": last.and_then(rfc3339_utc),
    }))
}

/// `POST /v1/spaces/{sid}/tasks/{tid}/stop` (any current member): `202
/// {"state": "stopping"}`; ended `409`; unknown or another Space's `404`.
async fn post_stop(
    State(state): State<AppState>,
    who: Human,
    Path((sid, tid)): Path<(String, String)>,
    body: axum::body::Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    crate::api::empty_object(&body)?;
    if crate::config::validate_id(&sid).is_err() || !wire::valid_task_id(&tid) {
        return Err(ApiError::not_found("no such task"));
    }
    // Membership is checked in the transaction that requests the stop.
    match request_stop(&state, &sid, &tid, Stopper::Person(who.id.clone()))
        .await
        .map_err(ApiError::internal)?
    {
        StopOutcome::Stopping | StopOutcome::AlreadyStopping => {
            Ok((StatusCode::ACCEPTED, Json(json!({"state": "stopping"}))))
        }
        StopOutcome::Ended(s) => Err(ApiError::conflict(format!(
            "this task already ended ({})",
            s.as_str()
        ))),
        StopOutcome::NotFound => Err(ApiError::not_found("no such task")),
    }
}

pub(crate) fn router() -> Router<AppState> {
    let people = Router::new()
        .route("/v1/spaces/{sid}/tasks", get(get_tasks))
        .route("/v1/spaces/{sid}/tasks/{tid}/stop", post(post_stop))
        .route("/v1/chat/tasks", get(get_chat_tasks))
        .route("/v1/chat/tasks/{tid}/stop", post(post_chat_stop))
        .layer(DefaultBodyLimit::max(64 * 1024));
    let runner = Router::new()
        .route(wire::TASKS_PATH, post(post_report))
        .route(wire::paging::OPEN_PATH, post(paging::open))
        .route(wire::paging::REPORT_PATH, post(paging::post))
        .layer(DefaultBodyLimit::max(wire::MAX_REPORT_BYTES));
    people.merge(runner)
}

#[cfg(test)]
mod tests;
