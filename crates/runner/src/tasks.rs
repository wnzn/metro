//! Background tasks on the standalone runner (design
//! `docs/design/background-tasks.md`, §3).
//!
//! - **Start** is the only job (`workspace.task_start`): the command is
//!   spawned like `workspace.shell` (see [`crate::exec::prepare_task`]) in its
//!   own process group, registered in the [`TaskTable`] with the next `gen`,
//!   and the job answers after at most [`wire::START_WAIT`]. The process
//!   doesn't belong to the job: it runs until it exits or is stopped.
//! - **Output**: two reader threads per task drain stdout and stderr into
//!   one [`Ring`] of [`wire::RING_BYTES`] (merged, in arrival order, with
//!   absolute offsets), so a chatty process never blocks. Memory is bounded
//!   per task; there is no task count limit (owner decision).
//! - **End**: a waiter thread sees the top shell exit without reaping it
//!   (`waitid(WNOWAIT)`, so its pid and process group id can't be reused
//!   meanwhile), kills whatever is left in the group, then reaps.
//! - **Stop**: `SIGTERM` to the group (docker: `docker stop -t 5`, then
//!   `docker rm -f`), `SIGKILL` after the grace.
//! - **The task channel** ([`TaskTable::run_channel`], its own thread):
//!   full reports to `POST /v1/runner/tasks`, the server's stop, forget and
//!   read orders back. Every exchange goes through [`wire::Supervision`]:
//!   `401`, `404`, `405`, `400`, `413` and `422` stop every task and stop
//!   reporting until a new start; anything else, transport failures
//!   included, is retried and never stops a task. There is no lease (owner
//!   decision, design §9 Q8): tasks keep running while the server can't be
//!   reached, and a Stop or a refusal takes effect at the next answer.
//! - **Crash cleanup**: a mode-600 state file ([`StateFile`]) records each
//!   running task's process group and start time; the next start kills the
//!   recorded groups whose leader still has the same start time, and removes
//!   docker task containers of earlier instances by label.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use metro_runner_ext::tasks::{
    self as wire, Ended, EndedReason, Features, Platform, ReadAnswer, ReadOrder, ReportedTask,
    StartArgs, StartResult, StartState, TaskOrders, TaskReport,
};
use serde::{Deserialize, Serialize};

use crate::config::{Config, Credential};
use crate::exec::{self, ContainerRef, Prepared};
use crate::util::Backoff;

/// The refusal when a new task would make the bare report too large
/// (orchestrator decision: refuse new starts, never drop entries).
pub const TOO_MANY_TASKS: &str = "this runner can't report more running tasks";
/// How long an ended task's readers may take to drain the pipes after the
/// process exited.
const DRAIN_WAIT: Duration = Duration::from_secs(1);
/// How long a graceful shutdown waits for stopped tasks to end, past the
/// stop grace (docker stop and rm included).
const SHUTDOWN_EXTRA: Duration = Duration::from_secs(20);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1)
        .max(1)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

// ---------------------------------------------------------------------------
// Output ring
// ---------------------------------------------------------------------------

/// Raw merged output with absolute offsets: holds bytes `dropped()..total()`.
#[derive(Debug)]
pub struct Ring {
    buf: VecDeque<u8>,
    cap: usize,
    total: u64,
    /// Bumped on every write (tail-change detection).
    seq: u64,
    /// Readers still draining a pipe.
    open: u8,
}

impl Ring {
    pub fn new(cap: usize) -> Ring {
        Ring {
            buf: VecDeque::new(),
            cap: cap.max(1),
            total: 0,
            seq: 0,
            open: 0,
        }
    }

    pub fn push(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.total += data.len() as u64;
        self.seq += 1;
        if data.len() >= self.cap {
            self.buf.clear();
            self.buf.extend(&data[data.len() - self.cap..]);
            return;
        }
        let over = (self.buf.len() + data.len()).saturating_sub(self.cap);
        self.buf.drain(..over);
        self.buf.extend(data);
    }

    /// Bytes written so far.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Bytes written but no longer held.
    pub fn dropped(&self) -> u64 {
        self.total - self.buf.len() as u64
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Bytes `from..to` (absolute), clamped to what is held.
    pub fn slice(&self, from: u64, to: u64) -> Vec<u8> {
        let d = self.dropped();
        let from = from.clamp(d, self.total);
        let to = to.clamp(from, self.total);
        self.buf
            .range((from - d) as usize..(to - d) as usize)
            .copied()
            .collect()
    }

    /// The last at most `n` bytes held.
    pub fn last(&self, n: usize) -> Vec<u8> {
        let start = self.buf.len().saturating_sub(n);
        self.buf.range(start..).copied().collect()
    }

    /// The tail a report or a start result carries.
    pub fn tail(&self) -> String {
        wire::tail_from_raw(&self.last(wire::TAIL_BYTES))
    }

    /// Answer a read order.
    pub fn answer(&self, order: &ReadOrder) -> ReadAnswer {
        let (from, to) = order.range(self.total, self.dropped());
        ReadAnswer::ok(
            order,
            from,
            &self.slice(from, to),
            self.total,
            self.dropped(),
        )
    }
}

// ---------------------------------------------------------------------------
// Process control (Unix process groups)
// ---------------------------------------------------------------------------

fn signal_group(pgid: i32, sig: libc::c_int) {
    if pgid > 1 {
        // SAFETY: signalling a process group this runner created and whose
        // leader it hasn't reaped yet (callers check `exited` under the lock).
        unsafe {
            libc::kill(-pgid, sig);
        }
    }
}

/// Wait until `pid` (our child) has exited, without reaping it.
fn wait_exit_nowait(pid: i32) -> io::Result<()> {
    loop {
        // SAFETY: zeroed siginfo_t is a valid out-parameter for waitid.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: waitid on our own child pid; WNOWAIT leaves it a zombie.
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if r == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// `/proc/<pid>/stat` field 22 (start time in clock ticks since boot).
pub fn proc_start_time(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    let s = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name (field 2) may hold spaces and parentheses.
    let rest = &s[s.rfind(')')? + 1..];
    // `rest` starts at field 3 (state); field 22 is the 20th from there.
    rest.split_whitespace().nth(19)?.parse().ok()
}

// ---------------------------------------------------------------------------
// The task table
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Proc {
    pid: i32,
    start_time: Option<u64>,
    container: Option<ContainerRef>,
    /// The top process exited (seen, maybe not yet reaped). Once true the
    /// group is never signalled again by a stop.
    exited: bool,
}

#[derive(Debug)]
struct End {
    ended: Ended,
    ended_at: i64,
    at: Instant,
}

#[derive(Debug)]
struct Entry {
    space_id: String,
    generation: u64,
    started_at: i64,
    ring: Arc<Mutex<Ring>>,
    proc: Proc,
    /// A stop was asked for, and why.
    stop: Option<EndedReason>,
    /// The server forgot it: never reported again, dropped once ended.
    forgotten: bool,
    end: Option<End>,
    /// The tail change counter the server last acknowledged.
    acked_seq: Option<u64>,
    /// A report holding its end and final tail was acknowledged.
    end_acked: bool,
}

/// A tail a report carried: acknowledged once the report is accepted.
#[derive(Debug)]
struct SentTail {
    id: String,
    seq: u64,
    ended: bool,
}

#[derive(Debug, Default)]
struct Inner {
    tasks: BTreeMap<String, Entry>,
    generation: u64,
    /// Read answers for the next report.
    reads: Vec<ReadAnswer>,
    /// Something changed: report now.
    dirty: bool,
    /// The server refused the task channel (401, 404, ...): every task was
    /// stopped and reporting is off until a new start.
    refused: bool,
    /// Shutting down (or about to replace the process): no new starts and
    /// no reports from the channel thread.
    closed: bool,
}

/// One report exchange: the HTTP status and body, or a transport failure
/// (`status: None`, `body` empty, `error` says why).
#[derive(Debug, Clone, Default)]
pub struct Exchange {
    pub status: Option<u16>,
    pub body: Vec<u8>,
    pub error: Option<String>,
}

impl Exchange {
    pub fn answered(status: u16, body: Vec<u8>) -> Exchange {
        Exchange {
            status: Some(status),
            body,
            error: None,
        }
    }

    pub fn failed(error: impl Into<String>) -> Exchange {
        Exchange {
            status: None,
            body: Vec::new(),
            error: Some(error.into()),
        }
    }
}

fn stop_all_reason(status: Option<u16>) -> String {
    match status {
        Some(401) => "HTTP 401: the server refused this runner's credential".into(),
        Some(s @ (404 | 405)) => format!("HTTP {s}: the server doesn't support background tasks"),
        Some(s) => format!("HTTP {s}: the server can't use this runner's task report"),
        None => "the server refused the task channel".into(),
    }
}

/// Every task this runner process holds.
pub struct TaskTable {
    instance: String,
    inner: Mutex<Inner>,
    changed: Condvar,
    /// The crash-cleanup state file, or why there is none (then starts are
    /// refused). `Ok(None)` only in tests.
    state: Result<Option<StateFile>, String>,
    grace: Duration,
    /// One report at a time (the channel thread, the shutdown report); it
    /// also holds what the exchanges so far mean ([`wire::Supervision`]: no
    /// lease, only a stop-all status stops the tasks).
    sending: Mutex<wire::Supervision>,
}

impl TaskTable {
    pub fn new(instance: String, state: Result<Option<StateFile>, String>) -> Arc<TaskTable> {
        Self::with_grace(instance, state, wire::STOP_GRACE)
    }

    /// With another stop grace (tests).
    pub fn with_grace(
        instance: String,
        state: Result<Option<StateFile>, String>,
        grace: Duration,
    ) -> Arc<TaskTable> {
        Arc::new(TaskTable {
            instance,
            inner: Mutex::new(Inner {
                // The first report is due at once (an empty report tells the
                // server a previous instance's tasks are gone).
                dirty: true,
                ..Inner::default()
            }),
            changed: Condvar::new(),
            state,
            grace,
            sending: Mutex::new(wire::Supervision::new()),
        })
    }

    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// Tasks still running (or being stopped).
    pub fn running(&self) -> usize {
        lock(&self.inner)
            .tasks
            .values()
            .filter(|e| e.end.is_none())
            .count()
    }

    fn write_state(&self, g: &Inner) {
        if let Ok(Some(f)) = &self.state {
            let tasks = g
                .tasks
                .iter()
                .filter(|(_, e)| !e.proc.exited)
                .filter_map(|(id, e)| {
                    Some(StateTask {
                        id: id.clone(),
                        pid: e.proc.pid,
                        pgid: e.proc.pid,
                        start_time: e.proc.start_time?,
                        container: e.proc.container.as_ref().map(|c| c.name.clone()),
                    })
                })
                .collect();
            if let Err(e) = f.write(&self.instance, tasks) {
                eprintln!("metro-runner: warning: could not write the task state file: {e}");
            }
        }
    }

    /// Whether the bare report (no tails, no reads) with one more task of
    /// `space_id` fits [`wire::MAX_REPORT_BYTES`].
    fn fits_one_more(&self, g: &Inner, space_id: &str) -> bool {
        let max = wire::MAX_SAFE_INT as i64;
        let entry =
            |id: &str, space_id: &str, e: Option<&Entry>| match e.and_then(|e| e.end.as_ref()) {
                Some(End { ended, .. }) => {
                    let mut t = ReportedTask::ended(
                        id,
                        space_id,
                        max,
                        wire::MAX_SAFE_INT,
                        String::new(),
                        *ended,
                        max,
                    );
                    // The bare list: an ended entry's final tail can be deferred.
                    t.tail = None;
                    t
                }
                None => ReportedTask::running(id, space_id, max, wire::MAX_SAFE_INT, None),
            };
        let mut tasks: Vec<ReportedTask> = g
            .tasks
            .iter()
            .filter(|(_, e)| !e.forgotten)
            .map(|(id, e)| entry(id, &e.space_id, Some(e)))
            .collect();
        tasks.push(entry(&wire::task_id(u64::MAX), space_id, None));
        let r = TaskReport {
            instance: self.instance.clone(),
            generation: wire::MAX_SAFE_INT,
            tasks,
            reads: vec![],
        };
        r.to_json().len() <= wire::MAX_REPORT_BYTES
    }

    /// Start a task (the `workspace.task_start` job). Answers after at most
    /// [`wire::START_WAIT`] (a little more if it exited and its output is
    /// still draining).
    pub fn start(
        self: &Arc<Self>,
        space_id: &str,
        args: &StartArgs,
        prepared: Prepared,
    ) -> Result<StartResult, String> {
        if !wire::valid_space_id(space_id) {
            return Err("refusing task: the job has no valid Space id".into());
        }
        if let Err(why) = &self.state {
            return Err(format!("this runner can't run background tasks: {why}"));
        }
        let id = args.task_id.clone();
        let mut g = lock(&self.inner);
        if g.closed || crate::shutdown_requested() {
            return Err("the runner is shutting down".into());
        }
        if g.tasks.contains_key(&id) {
            return Err(format!("this runner already holds task {id}"));
        }
        if !self.fits_one_more(&g, space_id) {
            // Ended tasks only keep their output readable: drop the oldest
            // of those before refusing.
            let mut ended: Vec<(Instant, String)> = g
                .tasks
                .iter()
                .filter_map(|(id, e)| e.end.as_ref().map(|end| (end.at, id.clone())))
                .collect();
            ended.sort();
            let mut fits = false;
            for (_, old) in ended {
                g.tasks.remove(&old);
                if self.fits_one_more(&g, space_id) {
                    fits = true;
                    break;
                }
            }
            if !fits {
                return Err(TOO_MANY_TASKS.into());
            }
        }
        let Prepared {
            mut command,
            container,
        } = prepared;
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own group, so a stop and the end reach every process it
            // started. No PR_SET_PDEATHSIG: if the runner crashes, the top
            // process survives so the next start finds the group by its
            // start time and kills all of it (see `sweep`).
            .process_group(0);
        let mut child = command
            .spawn()
            .map_err(|e| format!("workspace.task_start: failed to start process: {e}"))?;
        let pid = child.id() as i32;
        let ring = Arc::new(Mutex::new(Ring::new(wire::RING_BYTES)));
        lock(&ring).open = 2;
        let out = child.stdout.take().expect("piped");
        let err = child.stderr.take().expect("piped");
        g.generation += 1;
        let generation = g.generation;
        let started_at = now_ms();
        g.tasks.insert(
            id.clone(),
            Entry {
                space_id: space_id.to_owned(),
                generation,
                started_at,
                ring: ring.clone(),
                proc: Proc {
                    pid,
                    start_time: proc_start_time(pid),
                    container,
                    exited: false,
                },
                stop: None,
                forgotten: false,
                end: None,
                acked_seq: None,
                end_acked: false,
            },
        );
        // A start proves the server takes reports again.
        g.refused = false;
        g.dirty = true;
        self.write_state(&g);
        drop(g);
        self.changed.notify_all();

        spawn_reader(out, ring.clone(), self.clone());
        spawn_reader(err, ring.clone(), self.clone());
        let table = self.clone();
        let tid = id.clone();
        std::thread::spawn(move || table.wait_task(&tid, child, pid, ring));

        // Answer at once, unless it ends within START_WAIT.
        let deadline = Instant::now() + wire::START_WAIT;
        let mut g = lock(&self.inner);
        while let Some(e) = g.tasks.get(&id) {
            if e.end.is_some() {
                break;
            }
            let now = Instant::now();
            let limit = if e.proc.exited {
                deadline + DRAIN_WAIT + Duration::from_millis(500)
            } else {
                deadline
            };
            if now >= limit {
                break;
            }
            g = self
                .changed
                .wait_timeout(g, (limit - now).min(Duration::from_millis(100)))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        let e = g
            .tasks
            .get(&id)
            .ok_or_else(|| format!("task {id} was dropped while starting"))?;
        let r = lock(&e.ring);
        let (state, exit_code, signal) = match &e.end {
            Some(End { ended, .. }) => (StartState::Exited, ended.code, ended.signal),
            None => (StartState::Running, None, None),
        };
        // A start result's exit carries a code or a signal; a task that
        // ended without one (wait failure) is reported as signal-less exit
        // code -1 so the server learns it's no longer running.
        let exit_code = match (state, exit_code, signal) {
            (StartState::Exited, None, None) => Some(-1),
            _ => exit_code,
        };
        Ok(StartResult {
            task_id: id.clone(),
            instance: self.instance.clone(),
            generation: e.generation,
            state,
            exit_code,
            signal,
            tail: r.tail(),
            output_bytes: r.total(),
        })
    }

    /// The waiter thread of one task.
    fn wait_task(&self, id: &str, mut child: Child, pid: i32, ring: Arc<Mutex<Ring>>) {
        let seen = wait_exit_nowait(pid);
        let container = {
            let mut g = lock(&self.inner);
            g.tasks.get_mut(id).and_then(|e| {
                e.proc.exited = true;
                e.proc.container.clone()
            })
        };
        self.changed.notify_all();
        let status: Option<ExitStatus> = match seen {
            Ok(()) => {
                // The leader is a zombie: its pid (the group id) can't be
                // reused yet. Whatever the command left behind goes too.
                signal_group(pid, libc::SIGKILL);
                child.wait().ok()
            }
            Err(e) => {
                eprintln!("metro-runner: task {id}: waiting for the process failed: {e}");
                // Don't signal a group we can't vouch for; try a plain reap.
                let _ = child.kill();
                child.try_wait().ok().flatten()
            }
        };
        if let Some(c) = &container {
            exec::force_remove_container(c);
        }
        let until = Instant::now() + DRAIN_WAIT;
        while lock(&ring).open > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut g = lock(&self.inner);
        if let Some(e) = g.tasks.get_mut(id) {
            let (code, signal) = match status {
                Some(s) => (s.code().map(wire::exit_code_from), s.signal()),
                None => (None, None),
            };
            let ended = match (e.stop, status, code, signal) {
                (_, None, _, _) => Ended::wait_failed(),
                (Some(reason), _, code, signal) => Ended {
                    code,
                    signal: if code.is_some() { None } else { signal },
                    ..Ended::stopped(reason)
                },
                (None, _, Some(c), _) => Ended::exited_code(c),
                (None, _, None, Some(s)) => Ended::exited_signal(s),
                (None, _, None, None) => Ended::wait_failed(),
            };
            e.end = Some(End {
                ended,
                ended_at: now_ms().max(e.started_at),
                at: Instant::now(),
            });
            // Forgotten by the server, or reporting is refused: nothing
            // will ever read it.
            if e.forgotten || g.refused {
                g.tasks.remove(id);
            }
            g.dirty = true;
            self.write_state(&g);
        }
        drop(g);
        self.changed.notify_all();
    }

    /// Ask a task to stop (idempotent; returns at once).
    pub fn stop(self: &Arc<Self>, id: &str, reason: EndedReason) {
        let mut g = lock(&self.inner);
        if Self::mark_stop(&mut g, id, reason) {
            drop(g);
            let table = self.clone();
            let id = id.to_owned();
            std::thread::spawn(move || table.stop_task(&id));
        }
    }

    fn mark_stop(g: &mut Inner, id: &str, reason: EndedReason) -> bool {
        match g.tasks.get_mut(id) {
            Some(e) if e.end.is_none() && e.stop.is_none() => {
                e.stop = Some(reason);
                g.dirty = true;
                true
            }
            _ => false,
        }
    }

    /// The stopper thread of one task: TERM, grace, KILL.
    fn stop_task(&self, id: &str) {
        let container = {
            let g = lock(&self.inner);
            let Some(e) = g.tasks.get(id) else { return };
            if e.proc.exited {
                return;
            }
            signal_group(e.proc.pid, libc::SIGTERM);
            e.proc.container.clone()
        };
        let deadline = Instant::now() + self.grace;
        if let Some(c) = &container {
            exec::stop_container(c, self.grace);
            exec::force_remove_container(c);
        }
        let mut g = lock(&self.inner);
        loop {
            let Some(e) = g.tasks.get(id) else { return };
            if e.proc.exited {
                return;
            }
            let now = Instant::now();
            if now >= deadline {
                signal_group(e.proc.pid, libc::SIGKILL);
                return;
            }
            g = self
                .changed
                .wait_timeout(g, (deadline - now).min(Duration::from_millis(100)))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// Stop every task (returns at once).
    pub fn stop_all(self: &Arc<Self>, reason: EndedReason) {
        let ids: Vec<String> = {
            let mut g = lock(&self.inner);
            let ids: Vec<String> = g.tasks.keys().cloned().collect();
            ids.into_iter()
                .filter(|id| Self::mark_stop(&mut g, id, reason))
                .collect()
        };
        for id in ids {
            let table = self.clone();
            std::thread::spawn(move || table.stop_task(&id));
        }
    }

    /// Wait until no task runs, or `timeout`. True if none runs.
    pub fn wait_all_ended(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut g = lock(&self.inner);
        loop {
            if g.tasks.values().all(|e| e.end.is_some()) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            g = self
                .changed
                .wait_timeout(g, (deadline - now).min(Duration::from_millis(100)))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// The server refused the channel: stop everything, report nothing
    /// until a new start.
    fn refuse(self: &Arc<Self>, why: &str) {
        let n = self.running();
        eprintln!(
            "metro-runner: task channel refused ({why}); stopping {n} background task(s) and \
             no longer reporting"
        );
        {
            let mut g = lock(&self.inner);
            g.refused = true;
            g.reads.clear();
            g.tasks.retain(|_, e| e.end.is_none());
        }
        self.stop_all(EndedReason::ServerUnknown);
    }

    /// Take a report (and the tails it acknowledges once accepted), or
    /// `None` when there is nothing to report or the channel is refused.
    fn take_report(&self, g: &mut Inner) -> Option<(TaskReport, Vec<SentTail>)> {
        g.dirty = false;
        if g.refused {
            return None;
        }
        // Retention.
        g.tasks.retain(|_, e| match &e.end {
            Some(end) => !e.forgotten && end.at.elapsed() < wire::RETAIN_ENDED,
            None => true,
        });
        loop {
            let mut sent = Vec::new();
            let tasks: Vec<ReportedTask> = g
                .tasks
                .iter()
                .filter(|(_, e)| !e.forgotten)
                .map(|(id, e)| {
                    let r = lock(&e.ring);
                    match &e.end {
                        Some(end) => {
                            // An ended entry carries its final tail until a
                            // report holding it was acknowledged.
                            let mut t = ReportedTask::ended(
                                id,
                                &e.space_id,
                                e.started_at,
                                r.total(),
                                r.tail(),
                                end.ended,
                                end.ended_at,
                            );
                            if e.end_acked {
                                t.tail = None;
                            } else {
                                sent.push(SentTail {
                                    id: id.clone(),
                                    seq: r.seq(),
                                    ended: true,
                                });
                            }
                            t
                        }
                        None => {
                            let changed = e.acked_seq != Some(r.seq());
                            if changed {
                                sent.push(SentTail {
                                    id: id.clone(),
                                    seq: r.seq(),
                                    ended: false,
                                });
                            }
                            ReportedTask::running(
                                id,
                                &e.space_id,
                                e.started_at,
                                r.total(),
                                changed.then(|| r.tail()),
                            )
                        }
                    }
                })
                .collect();
            let mut report = TaskReport {
                instance: self.instance.clone(),
                generation: g.generation,
                tasks,
                reads: std::mem::take(&mut g.reads),
            };
            match report.shrink_to_fit() {
                Ok(deferred) => {
                    sent.retain(|s| !deferred.tails.contains(&s.id));
                    g.reads.extend(deferred.reads);
                    if !g.reads.is_empty() {
                        g.dirty = true;
                    }
                    return Some((report, sent));
                }
                Err(e) => {
                    g.reads = report.reads;
                    // Ended tasks only keep output readable: drop the oldest.
                    let oldest = g
                        .tasks
                        .iter()
                        .filter_map(|(id, e)| e.end.as_ref().map(|end| (end.at, id.clone())))
                        .min();
                    match oldest {
                        Some((_, id)) => {
                            g.tasks.remove(&id);
                        }
                        None => {
                            eprintln!("metro-runner: warning: task report not sent: {e}");
                            return None;
                        }
                    }
                }
            }
        }
    }

    /// Apply a `200` answer.
    fn apply(self: &Arc<Self>, orders: TaskOrders, sent: Vec<SentTail>) {
        let mut to_stop = Vec::new();
        {
            let mut g = lock(&self.inner);
            for s in sent {
                if let Some(e) = g.tasks.get_mut(&s.id) {
                    if s.ended {
                        e.end_acked = true;
                    } else {
                        e.acked_seq = Some(s.seq);
                    }
                }
            }
            let forget: BTreeSet<&String> = orders.forget.iter().collect();
            for id in &orders.stop {
                let reason = if forget.contains(id) {
                    EndedReason::ServerUnknown
                } else {
                    EndedReason::Requested
                };
                if Self::mark_stop(&mut g, id, reason) {
                    to_stop.push(id.clone());
                }
            }
            for id in &orders.forget {
                let ended = match g.tasks.get_mut(id) {
                    Some(e) => {
                        e.forgotten = true;
                        e.end.is_some()
                    }
                    None => continue,
                };
                if ended {
                    g.tasks.remove(id);
                } else if Self::mark_stop(&mut g, id, EndedReason::ServerUnknown) {
                    // A task the server forgot never runs unaccounted for.
                    to_stop.push(id.clone());
                }
            }
            for order in &orders.reads {
                let answer = match g.tasks.get(&order.task_id) {
                    Some(e) if !e.forgotten => lock(&e.ring).answer(order),
                    _ => ReadAnswer::failed(order, wire::read_error::UNKNOWN_TASK),
                };
                g.reads.push(answer);
            }
            if !orders.reads.is_empty() {
                g.dirty = true;
            }
            if !orders.forget.is_empty() {
                self.write_state(&g);
            }
        }
        for id in to_stop {
            let table = self.clone();
            std::thread::spawn(move || table.stop_task(&id));
        }
        self.changed.notify_all();
    }

    /// Send one report now, if there is one. Returns what happened, `None`
    /// when nothing was sent.
    pub fn report_once(
        self: &Arc<Self>,
        post: &dyn Fn(&str) -> Exchange,
    ) -> Option<Result<(), String>> {
        let mut sup = lock(&self.sending);
        let (report, sent) = {
            let mut g = lock(&self.inner);
            self.take_report(&mut g)?
        };
        let now = Instant::now();
        if sup.must_stop_all(now) {
            // Reporting was refused and a new start reopened it.
            *sup = wire::Supervision::new();
        }
        let reads = report.reads.clone();
        let ex = post(&report.to_json());
        let outcome = sup.record(ex.status, now);
        if sup.must_stop_all(now) {
            let why = stop_all_reason(ex.status);
            drop(sup);
            self.refuse(&why);
            return Some(Err(why));
        }
        let orders = match outcome {
            wire::ReportOutcome::Orders => TaskOrders::parse(&ex.body),
            _ => Err(match (ex.status, ex.error) {
                (Some(s), _) => format!("HTTP {s}"),
                (None, e) => e.unwrap_or_else(|| "transport failure".into()),
            }),
        };
        match orders {
            Ok(o) => {
                // Still holding `sending`: acknowledgements land before the
                // next report is taken.
                self.apply(o, sent);
                Some(Ok(()))
            }
            // Retry (an unusable 200 body too); never stops a task.
            Err(why) => {
                let mut g = lock(&self.inner);
                // Answers go again with the next report.
                let mut back = reads;
                back.append(&mut g.reads);
                g.reads = back;
                g.dirty = true;
                Some(Err(why))
            }
        }
    }

    /// The task channel loop (its own thread). Reports once at start, every
    /// [`wire::REPORT_EVERY`] while holding a task, and at once on a change.
    /// Returns when shutdown is requested.
    pub fn run_channel(self: &Arc<Self>, post: &dyn Fn(&str) -> Exchange) {
        let mut backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(30));
        let mut next_at = Instant::now();
        let mut retry_at = Instant::now();
        loop {
            {
                let mut g = lock(&self.inner);
                loop {
                    if crate::shutdown_requested() {
                        return;
                    }
                    let now = Instant::now();
                    let due = !g.closed
                        && !g.refused
                        && ((g.dirty && now >= retry_at)
                            || (!g.tasks.is_empty() && now >= next_at));
                    if due {
                        break;
                    }
                    g = self
                        .changed
                        .wait_timeout(g, Duration::from_millis(100))
                        .unwrap_or_else(|p| p.into_inner())
                        .0;
                }
            }
            match self.report_once(post) {
                Some(Ok(())) | None => {
                    backoff.reset();
                    retry_at = Instant::now();
                    next_at = Instant::now() + wire::REPORT_EVERY;
                }
                Some(Err(why)) => {
                    let d = backoff.next_delay();
                    eprintln!("metro-runner: task report failed ({why}); retrying in {d:?}");
                    retry_at = Instant::now() + d;
                    next_at = retry_at;
                }
            }
        }
    }

    /// Graceful stop: no new starts, stop every task with `runner_shutdown`,
    /// wait for them to end, send one last report. Used at shutdown and
    /// before a self-update replaces the process ([`TaskTable::reopen`]
    /// undoes the `closed` part if the update doesn't happen).
    pub fn shut_down(self: &Arc<Self>, post: &dyn Fn(&str) -> Exchange) {
        let n = {
            let mut g = lock(&self.inner);
            g.closed = true;
            g.tasks.values().filter(|e| e.end.is_none()).count()
        };
        if n > 0 {
            eprintln!("metro-runner: stopping {n} background task(s)");
        }
        self.stop_all(EndedReason::RunnerShutdown);
        if !self.wait_all_ended(self.grace + SHUTDOWN_EXTRA) {
            eprintln!("metro-runner: warning: some background tasks did not end in time");
        }
        if let Some(Err(e)) = self.report_once(post) {
            eprintln!("metro-runner: the last task report failed: {e}");
        }
    }

    /// Take starts and report again (a self-update didn't happen).
    pub fn reopen(&self) {
        lock(&self.inner).closed = false;
        self.changed.notify_all();
    }
}

fn spawn_reader<R: Read + Send + 'static>(mut r: R, ring: Arc<Mutex<Ring>>, table: Arc<TaskTable>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => lock(&ring).push(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let mut g = lock(&ring);
        g.open = g.open.saturating_sub(1);
        drop(g);
        table.changed.notify_all();
    });
}

// ---------------------------------------------------------------------------
// Crash cleanup: the state file
// ---------------------------------------------------------------------------

/// Overrides where the task state file lives (an absolute folder).
pub const STATE_DIR_ENV: &str = "METRO_RUNNER_STATE_DIR";

/// Where the state file lives: [`STATE_DIR_ENV`] (absolute), else for a
/// reusable credential the workspace base (never a Space root: Spaces are
/// under `spaces/`), else `$XDG_STATE_HOME/metro-runner`, else
/// `$HOME/.local/state/metro-runner`. A dedicated credential's workspace is
/// the Space root, so it is never used.
pub fn state_dir(cfg: &Config, get: impl Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    let abs = |v: String, what: &str| {
        let p = PathBuf::from(v);
        if p.is_absolute() {
            Ok(p)
        } else {
            Err(format!("{what} must be an absolute path"))
        }
    };
    if let Some(v) = get(STATE_DIR_ENV).filter(|v| !v.is_empty()) {
        return abs(v, STATE_DIR_ENV);
    }
    if cfg.credential == Credential::Reusable {
        return Ok(cfg.workspace.clone());
    }
    if let Some(v) = get("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        return Ok(abs(v, "XDG_STATE_HOME")?.join("metro-runner"));
    }
    match get("HOME").filter(|v| !v.is_empty()) {
        Some(h) => Ok(abs(h, "HOME")?.join(".local/state/metro-runner")),
        None => Err(format!(
            "no state directory: set {STATE_DIR_ENV} (or HOME) to a writable folder"
        )),
    }
}

/// One file per runner identity (server and workspace), so two runner
/// processes on one host never share or sweep each other's tasks.
pub fn state_key(server_url: &str, workspace: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in server_url
        .bytes()
        .chain([0])
        .chain(workspace.as_os_str().as_encoded_bytes().iter().copied())
    {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateTask {
    pub id: String,
    pub pid: i32,
    pub pgid: i32,
    pub start_time: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateDoc {
    pub version: u32,
    pub instance: String,
    /// Earlier instances whose docker containers couldn't be swept yet.
    #[serde(default)]
    pub stale_instances: Vec<String>,
    pub tasks: Vec<StateTask>,
}

const STATE_VERSION: u32 = 1;
const MAX_STATE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_STALE: usize = 16;

/// The open state file, locked for this process's lifetime.
pub struct StateFile {
    path: PathBuf,
    /// Instances still to sweep (kept in every write).
    stale: Mutex<Vec<String>>,
    _lock: File,
}

impl std::fmt::Debug for StateFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StateFile")
            .field("path", &self.path)
            .finish()
    }
}

impl StateFile {
    /// Open (creating the folder, mode 700) and lock `tasks-state-<key>`,
    /// and read what a previous process left. Fails when another process
    /// holds the lock.
    pub fn open(dir: &Path, key: &str) -> Result<(StateFile, Option<StateDoc>), String> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        let lock_path = dir.join(format!("tasks-state-{key}.lock"));
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&lock_path)
            .map_err(|e| format!("can't open {}: {e}", lock_path.display()))?;
        lock.try_lock().map_err(|_| {
            format!(
                "another runner process uses {} (one process per server and workspace)",
                lock_path.display()
            )
        })?;
        let path = dir.join(format!("tasks-state-{key}.json"));
        let prev = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
        {
            Ok(f) => {
                let mut bytes = Vec::new();
                f.take(MAX_STATE_BYTES).read_to_end(&mut bytes).ok();
                match serde_json::from_slice::<StateDoc>(&bytes) {
                    Ok(d) if d.version == STATE_VERSION => Some(d),
                    _ => {
                        eprintln!(
                            "metro-runner: warning: ignoring an unreadable task state file {}",
                            path.display()
                        );
                        None
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("can't read {}: {e}", path.display())),
        };
        Ok((
            StateFile {
                path,
                stale: Mutex::new(Vec::new()),
                _lock: lock,
            },
            prev,
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn set_stale(&self, stale: Vec<String>) {
        *lock(&self.stale) = stale;
    }

    /// Replace the file atomically (mode 600).
    pub fn write(&self, instance: &str, tasks: Vec<StateTask>) -> io::Result<()> {
        let doc = StateDoc {
            version: STATE_VERSION,
            instance: instance.to_owned(),
            stale_instances: lock(&self.stale).clone(),
            tasks,
        };
        let tmp = self.path.with_extension("json.tmp");
        let _ = fs::remove_file(&tmp);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        f.write_all(&serde_json::to_vec(&doc).expect("json"))?;
        f.sync_all()?;
        fs::rename(&tmp, &self.path)
    }
}

/// Clean up after a previous process: kill each recorded task's group
/// whose leader still has the recorded start time (a reused pid never
/// matches), and with docker remove task containers of earlier instances
/// by label. Returns the instances whose containers couldn't be swept (to
/// try again next start).
pub fn sweep(prev: &StateDoc, docker_bin: Option<&str>) -> Vec<String> {
    let mut killed = 0;
    for t in &prev.tasks {
        if t.pgid != t.pid || t.pid <= 1 {
            continue;
        }
        if proc_start_time(t.pid) == Some(t.start_time) {
            signal_group(t.pgid, libc::SIGKILL);
            killed += 1;
        }
    }
    if killed > 0 {
        eprintln!("metro-runner: killed {killed} background task(s) left by a previous run");
    }
    let mut instances: Vec<String> = std::iter::once(prev.instance.clone())
        .chain(prev.stale_instances.iter().cloned())
        .filter(|i| wire::valid_instance(i))
        .collect();
    instances.dedup();
    let had_containers = prev.tasks.iter().any(|t| t.container.is_some());
    let Some(docker) = docker_bin else {
        // Without docker configured only instances known to have had
        // containers stay pending.
        let mut keep: Vec<String> = prev.stale_instances.clone();
        if had_containers {
            keep.insert(0, prev.instance.clone());
        }
        keep.retain(|i| wire::valid_instance(i));
        keep.truncate(MAX_STALE);
        return keep;
    };
    let mut left = Vec::new();
    for inst in instances {
        let filter = format!("label={}={inst}", exec::INSTANCE_LABEL);
        let task_filter = format!("label={}", exec::TASK_LABEL);
        let Some(out) = exec::docker_cli(
            docker,
            &[
                "ps",
                "-a",
                "-q",
                "--filter",
                &task_filter,
                "--filter",
                &filter,
            ],
            Duration::from_secs(30),
        ) else {
            left.push(inst);
            continue;
        };
        let ids: Vec<String> = String::from_utf8_lossy(&out)
            .split_whitespace()
            .filter(|s| s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned)
            .collect();
        if ids.is_empty() {
            continue;
        }
        let mut args = vec!["rm", "-f"];
        args.extend(ids.iter().map(String::as_str));
        if exec::docker_cli(docker, &args, Duration::from_secs(60)).is_none() {
            left.push(inst);
        } else {
            eprintln!(
                "metro-runner: removed {} task container(s) left by a previous run",
                ids.len()
            );
        }
    }
    left.truncate(MAX_STALE);
    left
}

// ---------------------------------------------------------------------------
// Platform
// ---------------------------------------------------------------------------

fn os_release_pretty(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let v = l.trim().strip_prefix("PRETTY_NAME=")?;
        let v = v.trim();
        let v = v
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(v);
        (!v.trim().is_empty()).then(|| v.to_owned())
    })
}

fn uname_release() -> Option<String> {
    // SAFETY: zeroed utsname is a valid out-parameter for uname.
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointer to a utsname.
    if unsafe { libc::uname(&mut u) } != 0 {
        return None;
    }
    // SAFETY: uname NUL-terminates release.
    let c = unsafe { std::ffi::CStr::from_ptr(u.release.as_ptr()) };
    Some(c.to_string_lossy().into_owned())
}

/// This host, as the claim presence reports it: `PRETTY_NAME` from
/// `/etc/os-release` (else `/usr/lib/os-release`), else the `uname`
/// release.
pub fn host_platform(cfg: &Config) -> Platform {
    let raw = ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|p| {
            let f = File::open(p).ok()?;
            let mut s = String::new();
            f.take(64 * 1024).read_to_string(&mut s).ok()?;
            os_release_pretty(&s)
        })
        .or_else(uname_release);
    let sandbox = match cfg.sandbox {
        crate::config::Sandbox::None => wire::Sandbox::None,
        crate::config::Sandbox::Docker(_) => wire::Sandbox::Docker,
    };
    Platform::this_host(raw.as_deref(), sandbox)
}

/// The features this runner sends.
pub const FEATURES: Features = Features::TASKS;

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use metro_runner_ext::tasks::ReportedState;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const RI: &str = "ri-00000000000000aa";

    fn table(grace: Duration) -> Arc<TaskTable> {
        TaskTable::with_grace(RI.into(), Ok(None), grace)
    }

    fn args(n: u64, command: &str) -> StartArgs {
        StartArgs {
            task_id: wire::task_id(n),
            command: command.into(),
            label: None,
        }
    }

    fn start(t: &Arc<TaskTable>, ws: &Path, n: u64, command: &str) -> StartResult {
        let p = exec::prepare_task(
            command,
            ws,
            &crate::config::Sandbox::None,
            &wire::task_id(n),
            RI,
        )
        .unwrap();
        t.start("s-1", &args(n, command), p).unwrap()
    }

    fn alive(pid: i32) -> bool {
        // SAFETY: probing with signal 0.
        let r = unsafe { libc::kill(pid, 0) } == 0;
        let zombie = fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|s| s[s.rfind(')').unwrap() + 1..].trim_start().starts_with('Z'))
            .unwrap_or(true);
        r && !zombie
    }

    fn wait_for(mut f: impl FnMut() -> bool, secs: u64) -> bool {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        f()
    }

    fn read_pid(path: &Path) -> i32 {
        assert!(wait_for(
            || fs::read_to_string(path).is_ok_and(|s| s.ends_with('\n')),
            5
        ));
        fs::read_to_string(path).unwrap().trim().parse().unwrap()
    }

    fn report(t: &Arc<TaskTable>) -> TaskReport {
        let mut g = lock(&t.inner);
        t.take_report(&mut g).unwrap().0
    }

    fn ended(t: &Arc<TaskTable>, n: u64) -> Option<Ended> {
        lock(&t.inner)
            .tasks
            .get(&wire::task_id(n))
            .and_then(|e| e.end.as_ref().map(|e| e.ended))
    }

    #[test]
    fn ring_bounds_and_offsets() {
        let mut r = Ring::new(8);
        r.push(b"abcde");
        assert_eq!((r.total(), r.dropped()), (5, 0));
        r.push(b"fghij");
        assert_eq!((r.total(), r.dropped()), (10, 2));
        assert_eq!(r.slice(0, 10), b"cdefghij");
        assert_eq!(r.slice(4, 6), b"ef");
        assert_eq!(r.slice(9, 100), b"j");
        assert_eq!(r.last(3), b"hij");
        r.push(&[b'x'; 20]);
        assert_eq!((r.total(), r.dropped()), (30, 22));
        assert_eq!(r.slice(0, 30), [b'x'; 8]);
        let seq = r.seq();
        r.push(b"");
        assert_eq!(r.seq(), seq, "an empty write changes nothing");

        // Read orders: the last `max`, or from an offset, clamped.
        let mut r = Ring::new(wire::RING_BYTES);
        r.push(&vec![b'a'; wire::RING_BYTES + 100]);
        r.push(b"\x1b[31mred\x1b[0m\n");
        let order = |offset: Option<u64>, max: u32| ReadOrder {
            id: wire::read_id(1),
            task_id: wire::task_id(1),
            offset,
            max,
        };
        let a = r.answer(&order(None, 13));
        a.validate().unwrap();
        assert_eq!(a.text.as_deref(), Some("red\n"));
        assert_eq!(a.to, Some(r.total()));
        let a = r.answer(&order(Some(0), 10));
        a.validate().unwrap();
        assert_eq!(
            a.from,
            Some(r.dropped()),
            "before what is held starts at dropped"
        );
        assert_eq!(a.dropped, Some(113));
        let a = r.answer(&order(Some(u64::MAX >> 12), 10));
        assert_eq!((a.from, a.to), (Some(r.total()), Some(r.total())));
        assert!(r.tail().len() <= wire::TAIL_BYTES);
        assert!(r.tail().ends_with("red\n"));
    }

    #[test]
    fn start_returns_at_once_with_the_first_output() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(500));
        let at = Instant::now();
        let r = start(&t, ws.path(), 1, "echo ready; sleep 30");
        assert!(at.elapsed() < Duration::from_secs(4), "{:?}", at.elapsed());
        assert_eq!(r.state, StartState::Running);
        assert_eq!(r.tail, "ready\n");
        assert_eq!(r.output_bytes, 6);
        assert_eq!(r.instance, RI);
        assert_eq!(r.generation, 1);
        r.validate().unwrap();
        // Holding the id: a second start is refused.
        let p =
            exec::prepare_task("true", ws.path(), &crate::config::Sandbox::None, "x", RI).unwrap();
        let e = t.start("s-1", &args(1, "true"), p).unwrap_err();
        assert!(e.contains("already holds"), "{e}");
        t.stop(&wire::task_id(1), EndedReason::Requested);
        assert!(t.wait_all_ended(Duration::from_secs(5)));
    }

    #[test]
    fn a_quick_exit_is_answered_as_exited() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(500));
        let r = start(&t, ws.path(), 2, "echo bye >&2; exit 3");
        assert_eq!(r.state, StartState::Exited);
        assert_eq!(r.exit_code, Some(3));
        assert_eq!(r.tail, "bye\n");
        r.validate().unwrap();
        let rep = report(&t);
        rep.validate().unwrap();
        let task = &rep.tasks[0];
        assert_eq!(task.state, ReportedState::Ended);
        assert_eq!(task.ended, Some(Ended::exited_code(3)));
        assert_eq!(
            task.tail.as_deref(),
            Some("bye\n"),
            "ended tasks carry their tail"
        );
    }

    #[test]
    fn env_has_no_metro_secrets() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        // SAFETY: test-only; the child must not see it.
        unsafe { std::env::set_var("METRO_RUNNER_TOKEN", "leak-me") };
        let t = table(Duration::from_millis(500));
        let r = start(&t, ws.path(), 3, "env");
        assert_eq!(r.state, StartState::Exited);
        assert!(!r.tail.contains("leak-me"), "{}", r.tail);
        let metro: Vec<&str> = r.tail.lines().filter(|l| l.contains("METRO_")).collect();
        assert_eq!(metro.len(), 1, "{}", r.tail);
        assert!(metro[0].starts_with("METRO_SPACE_ROOT="), "{}", r.tail);
        assert!(r.tail.contains("TERM=dumb"));
    }

    #[test]
    fn stop_kills_the_whole_group_term_then_kill() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(700));
        // Cooperative: ends on TERM, grandchild included.
        let pidf = ws.path().join("a.pid");
        let cmd = format!("sleep 60 & echo $! > {}; wait", pidf.display());
        start(&t, ws.path(), 4, &cmd);
        let grandchild = read_pid(&pidf);
        assert!(alive(grandchild));
        let at = Instant::now();
        t.stop(&wire::task_id(4), EndedReason::Requested);
        assert!(wait_for(|| ended(&t, 4).is_some(), 5));
        assert!(at.elapsed() < Duration::from_millis(650), "TERM was enough");
        assert!(
            wait_for(|| !alive(grandchild), 2),
            "grandchild {grandchild} survived"
        );
        let e = ended(&t, 4).unwrap();
        assert_eq!(e.how, wire::EndedHow::Stopped);
        assert_eq!(e.reason, Some(EndedReason::Requested));
        e.validate().unwrap();

        // Stubborn: ignores TERM, so KILL after the grace.
        let pidf = ws.path().join("b.pid");
        let cmd = format!(
            "trap '' TERM; sh -c 'trap \"\" TERM; sleep 60' & echo $! > {}; wait; wait",
            pidf.display()
        );
        start(&t, ws.path(), 5, &cmd);
        let grandchild = read_pid(&pidf);
        let at = Instant::now();
        t.stop(&wire::task_id(5), EndedReason::Requested);
        std::thread::sleep(Duration::from_millis(300));
        assert!(ended(&t, 5).is_none(), "TERM was ignored");
        assert!(wait_for(|| ended(&t, 5).is_some(), 5));
        assert!(at.elapsed() >= Duration::from_millis(650));
        assert!(
            wait_for(|| !alive(grandchild), 2),
            "grandchild {grandchild} survived"
        );
        assert_eq!(ended(&t, 5).unwrap().signal, Some(libc::SIGKILL));
    }

    #[test]
    fn the_shell_exit_kills_leftovers() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(500));
        let pidf = ws.path().join("c.pid");
        let cmd = format!(
            "sleep 60 >/dev/null 2>&1 & echo $! > {}; sleep 0.3; exit 0",
            pidf.display()
        );
        start(&t, ws.path(), 6, &cmd);
        let leftover = read_pid(&pidf);
        assert!(wait_for(|| ended(&t, 6).is_some(), 5));
        assert_eq!(ended(&t, 6), Some(Ended::exited_code(0)));
        assert!(
            wait_for(|| !alive(leftover), 2),
            "leftover {leftover} survived"
        );
    }

    fn orders(o: TaskOrders) -> Exchange {
        Exchange::answered(200, o.to_json().into_bytes())
    }

    fn posting(answers: Vec<Exchange>) -> (impl Fn(&str) -> Exchange, Arc<Mutex<Vec<TaskReport>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let answers = Mutex::new(VecDeque::from(answers));
        let s = seen.clone();
        let f = move |body: &str| {
            let r = TaskReport::parse(body.as_bytes()).unwrap();
            lock(&s).push(r);
            lock(&answers)
                .pop_front()
                .unwrap_or_else(|| orders(TaskOrders::default()))
        };
        (f, seen)
    }

    #[test]
    fn orders_stop_forget_and_read() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(500));
        start(&t, ws.path(), 7, "printf 'one\\ntwo\\n'; sleep 30");
        start(&t, ws.path(), 8, "sleep 30");
        let read = ReadOrder {
            id: wire::read_id(9),
            task_id: wire::task_id(7),
            offset: Some(4),
            max: 100,
        };
        let unknown = ReadOrder {
            id: wire::read_id(10),
            task_id: wire::task_id(99),
            offset: None,
            max: 100,
        };
        let (post, seen) = posting(vec![
            orders(TaskOrders {
                stop: vec![wire::task_id(8)],
                forget: vec![],
                reads: vec![read, unknown],
            }),
            orders(TaskOrders {
                stop: vec![wire::task_id(7)],
                forget: vec![wire::task_id(7)],
                reads: vec![],
            }),
        ]);
        assert_eq!(t.report_once(&post), Some(Ok(())));
        let first = lock(&seen)[0].clone();
        assert_eq!(first.generation, 2);
        assert_eq!(first.tasks.len(), 2);
        assert!(first.tasks.iter().all(|t| t.tail.is_some()));
        // The reads are answered in the next report, which also acks tails.
        assert_eq!(t.report_once(&post), Some(Ok(())));
        let second = lock(&seen)[1].clone();
        let a = &second.reads;
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].text.as_deref(), Some("two\n"));
        assert_eq!(
            (a[0].from, a[0].to, a[0].total),
            (Some(4), Some(8), Some(8))
        );
        assert_eq!(a[1].error.as_deref(), Some(wire::read_error::UNKNOWN_TASK));
        assert!(
            second
                .tasks
                .iter()
                .filter(|t| t.state == ReportedState::Running)
                .all(|t| t.tail.is_none()),
            "acknowledged tails aren't sent again"
        );
        assert!(wait_for(|| ended(&t, 8).is_some(), 5));
        assert_eq!(ended(&t, 8).unwrap().reason, Some(EndedReason::Requested));
        // 7 was stopped and forgotten: gone once it ended, never reported.
        assert!(wait_for(
            || !lock(&t.inner).tasks.contains_key(&wire::task_id(7)),
            5
        ));
        let third = report(&t);
        assert_eq!(third.tasks.len(), 1);
        assert_eq!(third.tasks[0].id, wire::task_id(8));
        assert_eq!(third.tasks[0].state, ReportedState::Ended);
    }

    #[test]
    fn a_refused_channel_stops_everything_until_a_new_start() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(500));
        let pidf = ws.path().join("d.pid");
        start(
            &t,
            ws.path(),
            11,
            &format!("sleep 60 & echo $! > {}; wait", pidf.display()),
        );
        start(&t, ws.path(), 12, "sleep 60");
        let grandchild = read_pid(&pidf);
        let (post, seen) = posting(vec![Exchange::answered(401, vec![])]);
        assert!(matches!(t.report_once(&post), Some(Err(_))));
        assert!(wait_for(|| lock(&t.inner).tasks.is_empty(), 5));
        assert!(wait_for(|| !alive(grandchild), 2));
        // No more reports...
        assert_eq!(t.report_once(&post), None);
        assert_eq!(lock(&seen).len(), 1);
        // ...until the server sends a start again.
        start(&t, ws.path(), 13, "sleep 60");
        assert_eq!(t.report_once(&post), Some(Ok(())));
        assert_eq!(lock(&seen).len(), 2);
        t.stop_all(EndedReason::Requested);
        assert!(t.wait_all_ended(Duration::from_secs(5)));
    }

    #[test]
    fn statuses_and_supervision() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        // Stop-all statuses stop every task and end reporting.
        for s in [401, 404, 405, 400, 413, 422] {
            let t = table(Duration::from_millis(300));
            start(&t, ws.path(), 40, "sleep 60");
            let (post, seen) = posting(vec![Exchange::answered(s, vec![])]);
            assert!(matches!(t.report_once(&post), Some(Err(_))), "{s}");
            assert!(wait_for(|| t.running() == 0, 5), "{s}");
            assert_eq!(t.report_once(&post), None, "{s}");
            assert_eq!(lock(&seen).len(), 1);
        }
        // No lease: transport failures, other statuses and unusable 200
        // bodies are retried and never stop a task, however many.
        let t = table(Duration::from_millis(300));
        start(&t, ws.path(), 41, "sleep 60");
        let mut answers: Vec<Exchange> = [409, 429, 500, 502, 503]
            .into_iter()
            .map(|s| Exchange::answered(s, vec![]))
            .collect();
        answers.extend((0..20).map(|_| Exchange::failed("connection refused")));
        for body in [&b"[]"[..], b"nope", b""] {
            answers.push(Exchange::answered(200, body.to_vec()));
        }
        let n = answers.len();
        let (post, seen) = posting(answers);
        for _ in 0..n {
            assert!(matches!(t.report_once(&post), Some(Err(_))));
        }
        assert_eq!(t.running(), 1);
        assert!(!lock(&t.inner).refused);
        assert_eq!(t.report_once(&post), Some(Ok(())));
        assert_eq!(lock(&seen).len(), n + 1);
        // Junk in a 200 body never hides a valid stop.
        let body = serde_json::json!({
            "stop": [wire::task_id(41), "bad", 7],
            "forget": "nope",
            "future": true,
            "reads": [{"id": "rd-x", "task_id": wire::task_id(41), "max": 10}]
        });
        let (post, _) = posting(vec![Exchange::answered(200, body.to_string().into_bytes())]);
        assert_eq!(t.report_once(&post), Some(Ok(())));
        assert!(wait_for(|| t.running() == 0, 5));
        assert_eq!(ended(&t, 41).unwrap().reason, Some(EndedReason::Requested));
    }

    #[test]
    fn ended_tails_are_sent_until_acknowledged() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(500));
        start(&t, ws.path(), 30, "echo done");
        assert!(wait_for(|| ended(&t, 30).is_some(), 5));
        let (post, seen) = posting(vec![Exchange::answered(503, vec![])]);
        assert!(matches!(t.report_once(&post), Some(Err(_))));
        assert_eq!(t.report_once(&post), Some(Ok(())));
        assert_eq!(t.report_once(&post), Some(Ok(())));
        let s = lock(&seen);
        assert_eq!(s[0].tasks[0].tail.as_deref(), Some("done\n"));
        assert_eq!(
            s[1].tasks[0].tail.as_deref(),
            Some("done\n"),
            "not acknowledged yet"
        );
        assert_eq!(s[2].tasks[0].tail, None, "acknowledged");
        assert_eq!(s[2].tasks[0].state, ReportedState::Ended);
    }

    #[test]
    fn shutdown_reports_runner_shutdown() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(500));
        start(&t, ws.path(), 14, "sleep 60");
        let (post, seen) = posting(vec![]);
        t.shut_down(&post);
        let last = lock(&seen).last().cloned().unwrap();
        assert_eq!(last.tasks.len(), 1);
        let e = last.tasks[0].ended.unwrap();
        assert_eq!(e.how, wire::EndedHow::Stopped);
        assert_eq!(e.reason, Some(EndedReason::RunnerShutdown));
        // Closed: no new starts.
        let p =
            exec::prepare_task("true", ws.path(), &crate::config::Sandbox::None, "x", RI).unwrap();
        assert!(
            t.start("s-1", &args(15, "true"), p)
                .unwrap_err()
                .contains("shutting down")
        );
        t.reopen();
        let r = start(&t, ws.path(), 16, "true");
        assert_eq!(r.state, StartState::Exited);
    }

    #[test]
    fn the_channel_reports_at_start_and_on_changes() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(500));
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let seen = Arc::new(Mutex::new(Vec::<TaskReport>::new()));
        let s = seen.clone();
        let tc = t.clone();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        let h = std::thread::spawn(move || {
            // The loop returns on shutdown only; this test ends it by
            // closing and dropping out through a refused answer.
            tc.run_channel(&|body: &str| {
                c.fetch_add(1, Ordering::SeqCst);
                lock(&s).push(TaskReport::parse(body.as_bytes()).unwrap());
                if stop2.load(Ordering::SeqCst) {
                    Exchange::answered(401, vec![])
                } else {
                    orders(TaskOrders::default())
                }
            });
        });
        assert!(
            wait_for(|| count.load(Ordering::SeqCst) >= 1, 5),
            "initial report"
        );
        assert!(lock(&seen)[0].tasks.is_empty());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(count.load(Ordering::SeqCst), 1, "idle: nothing more");
        let r = start(&t, ws.path(), 17, "sleep 3; exit 4");
        assert_eq!(r.state, StartState::Running);
        assert!(
            wait_for(
                || lock(&seen).iter().any(|r| r
                    .tasks
                    .iter()
                    .any(|t| t.ended == Some(Ended::exited_code(4)))),
                5
            ),
            "the end is reported at once"
        );
        stop.store(true, Ordering::SeqCst);
        lock(&t.inner).dirty = true;
        t.changed.notify_all();
        assert!(wait_for(|| lock(&t.inner).refused, 5));
        drop(h); // detached; it idles until the test process exits
    }

    #[test]
    fn too_many_tasks_are_refused_not_dropped() {
        let t = table(Duration::from_millis(500));
        {
            let mut g = lock(&t.inner);
            let mut n = 0u64;
            while t.fits_one_more(&g, "s-1") {
                n += 1;
                g.tasks.insert(
                    wire::task_id(n),
                    Entry {
                        space_id: "s-1".into(),
                        generation: n,
                        started_at: 1,
                        ring: Arc::new(Mutex::new(Ring::new(16))),
                        proc: Proc {
                            pid: 0,
                            start_time: None,
                            container: None,
                            exited: false,
                        },
                        stop: None,
                        forgotten: false,
                        end: None,
                        acked_seq: None,
                        end_acked: false,
                    },
                );
            }
            assert!(n > 1000, "{n}");
            let r = t.take_report(&mut g).unwrap().0;
            assert!(r.to_json().len() <= wire::MAX_REPORT_BYTES);
            assert_eq!(r.tasks.len() as u64, n);
        }
        let ws = tempfile::tempdir().unwrap();
        let p =
            exec::prepare_task("true", ws.path(), &crate::config::Sandbox::None, "x", RI).unwrap();
        let e = t.start("s-1", &args(u64::MAX - 1, "true"), p).unwrap_err();
        assert_eq!(e, TOO_MANY_TASKS);
        lock(&t.inner).tasks.clear();
    }

    #[test]
    fn no_state_file_means_no_tasks() {
        let t = TaskTable::new(RI.into(), Err("no state directory".into()));
        let ws = tempfile::tempdir().unwrap();
        let p =
            exec::prepare_task("true", ws.path(), &crate::config::Sandbox::None, "x", RI).unwrap();
        let e = t.start("s-1", &args(1, "true"), p).unwrap_err();
        assert!(e.contains("no state directory"), "{e}");
        let p =
            exec::prepare_task("true", ws.path(), &crate::config::Sandbox::None, "x", RI).unwrap();
        assert!(t.start("../x", &args(1, "true"), p).is_err());
    }

    #[test]
    fn state_file_records_and_sweep_kills_only_matching_start_times() {
        let _spawning = crate::test_gate::spawning();
        let dir = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("state");
        let (f, prev) = StateFile::open(&state_dir, "k1").unwrap();
        assert!(prev.is_none());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&state_dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // Only one process (here: one open) per key.
        assert!(
            StateFile::open(&state_dir, "k1")
                .unwrap_err()
                .contains("another runner")
        );
        let t = TaskTable::with_grace(RI.into(), Ok(Some(f)), Duration::from_millis(500));
        let pidf = ws.path().join("e.pid");
        start(
            &t,
            ws.path(),
            21,
            &format!("sleep 60 & echo $! > {}; wait", pidf.display()),
        );
        let grandchild = read_pid(&pidf);
        let path = state_dir.join("tasks-state-k1.json");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let doc: StateDoc = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(doc.instance, RI);
        assert_eq!(doc.tasks.len(), 1);
        let leader = doc.tasks[0].pid;
        assert_eq!(doc.tasks[0].pgid, leader);
        assert_eq!(Some(doc.tasks[0].start_time), proc_start_time(leader));

        // A "crash": the table is gone but the group lives on. A record
        // with a wrong start time is never signalled.
        let mut wrong = doc.clone();
        wrong.tasks[0].start_time += 1;
        assert!(sweep(&wrong, None).is_empty());
        std::thread::sleep(Duration::from_millis(100));
        assert!(alive(leader) && alive(grandchild));
        assert!(sweep(&doc, None).is_empty());
        assert!(
            wait_for(|| !alive(grandchild), 3),
            "grandchild survived the sweep"
        );
        assert!(wait_for(|| ended(&t, 21).is_some(), 3));
        // The ended task left the file.
        let doc: StateDoc = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(doc.tasks.is_empty());
        drop(t);
        // A later process takes the lock and reads what was left.
        let (_f, prev) = StateFile::open(&state_dir, "k1").unwrap();
        assert_eq!(prev.unwrap().instance, RI);
    }

    #[test]
    fn sweep_keeps_docker_instances_without_docker() {
        let doc = StateDoc {
            version: 1,
            instance: RI.into(),
            stale_instances: vec!["ri-00000000000000bb".into(), "bad".into()],
            tasks: vec![StateTask {
                id: wire::task_id(1),
                pid: i32::MAX,
                pgid: i32::MAX,
                start_time: 1,
                container: Some("metro-runner-1".into()),
            }],
        };
        assert_eq!(sweep(&doc, None), [RI, "ri-00000000000000bb"]);
        // A docker CLI that fails keeps them for the next start.
        assert_eq!(
            sweep(&doc, Some("/nonexistent/docker")),
            [RI, "ri-00000000000000bb"]
        );
    }

    #[test]
    fn state_dir_rules() {
        let cfg = |token: &str, ws: &str| {
            Config::from_lookup(|k| match k {
                "METRO_RUNNER_TOKEN" => Some(token.to_owned()),
                "METRO_WORKSPACE" => Some(ws.to_owned()),
                _ => None,
            })
            .unwrap()
        };
        let d = tempfile::tempdir().unwrap();
        let w = fs::canonicalize(d.path()).unwrap();
        let ws = w.to_str().unwrap();
        let dedicated = cfg("tok", ws);
        let reusable = cfg("metro_rt_v2_x", ws);
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            state_dir(&dedicated, env(&[(STATE_DIR_ENV, "/s"), ("HOME", "/h")])).unwrap(),
            Path::new("/s")
        );
        assert!(state_dir(&dedicated, env(&[(STATE_DIR_ENV, "rel")])).is_err());
        assert_eq!(state_dir(&reusable, env(&[("HOME", "/h")])).unwrap(), w);
        assert_eq!(
            state_dir(&dedicated, env(&[("HOME", "/h")])).unwrap(),
            Path::new("/h/.local/state/metro-runner"),
            "never the dedicated workspace (the Space root)"
        );
        assert_eq!(
            state_dir(&dedicated, env(&[("XDG_STATE_HOME", "/x"), ("HOME", "/h")])).unwrap(),
            Path::new("/x/metro-runner")
        );
        assert!(state_dir(&dedicated, env(&[])).is_err());
        assert_ne!(
            state_key("http://a", Path::new("/w")),
            state_key("http://b", Path::new("/w"))
        );
        assert_eq!(state_key("http://a", Path::new("/w")).len(), 16);
    }

    #[test]
    fn os_release_and_platform() {
        assert_eq!(
            os_release_pretty("NAME=x\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n").as_deref(),
            Some("Ubuntu 24.04.1 LTS")
        );
        assert_eq!(
            os_release_pretty("PRETTY_NAME=Arch\n").as_deref(),
            Some("Arch")
        );
        assert_eq!(os_release_pretty("PRETTY_NAME=\"\"\n"), None);
        assert_eq!(os_release_pretty("NAME=x"), None);
        let d = tempfile::tempdir().unwrap();
        let w = fs::canonicalize(d.path()).unwrap();
        let cfg = Config::from_lookup(|k| match k {
            "METRO_RUNNER_TOKEN" => Some("tok".into()),
            "METRO_WORKSPACE" => Some(w.to_string_lossy().into_owned()),
            _ => None,
        })
        .unwrap();
        let p = host_platform(&cfg);
        assert_eq!(p.os, wire::Os::Linux);
        assert_eq!(p.shell, Some(wire::Shell::Sh));
        assert_eq!(p.sandbox, Some(wire::Sandbox::None));
        assert!(p.os_version.is_some());
        assert_eq!(Platform::sanitize(&p.to_value()), Some(p));
    }
}
