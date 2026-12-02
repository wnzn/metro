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
//! - **Stop**: `SIGTERM` to the group, `SIGKILL` after the grace. Docker
//!   creates before starting; Stop during create withholds start. After
//!   create, Docker uses `docker stop -t 5` and `docker rm -f`, and an end
//!   isn't reported until the daemon confirms absence.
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
//!   recorded groups only through a process-group pidfd signal (Linux 6.9+,
//!   same boot/PID namespace and matching leader start time). Missing or
//!   unverifiable leaders and unconfirmed Docker cleanup leave the journal
//!   unresolved and disable the task channel until recovery succeeds. A
//!   verified previous boot of the same machine clears host-only records
//!   without signaling.

mod legacy_report;
mod paging;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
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
/// How long the waiter tries to reap a child after a failed wait.
const REAP_WAIT: Duration = Duration::from_secs(5);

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
    frozen: bool,
}

impl Ring {
    pub fn new(cap: usize) -> Ring {
        Ring {
            buf: VecDeque::new(),
            cap: cap.max(1),
            total: 0,
            seq: 0,
            open: 0,
            frozen: false,
        }
    }

    pub fn push(&mut self, data: &[u8]) {
        if self.frozen || data.is_empty() {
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
    stat_start_time(&s)
}

fn stat_start_time(s: &str) -> Option<u64> {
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
    start_time: u64,
    container: Option<ContainerRef>,
    /// The top process exited (seen, maybe not yet reaped). Once true the
    /// group is never signalled again by a stop.
    exited: bool,
    /// A stop sent SIGTERM; SIGKILL is due at this time ([`TaskTable::tick`]).
    kill_at: Option<Instant>,
    docker_stop_in_flight: bool,
    /// The verified, durable ID. Without it a name is for discovery only.
    docker_id: Option<exec::ContainerId>,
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
    /// A receipt confirmed its exact terminal outcome and explicit final tail.
    end_acked: bool,
}

impl Entry {
    fn output_expired(&self) -> bool {
        self.end
            .as_ref()
            .is_some_and(|end| end.at.elapsed() >= wire::RETAIN_ENDED)
    }

    fn compact_expired_output(&self) {
        if self.output_expired() {
            let mut ring = lock(&self.ring);
            if ring.cap > wire::TAIL_BYTES {
                // Keep only the bytes needed to reproduce the exact final
                // wire tail, including the case of an empty final tail.
                ring.buf = ring.last(wire::TAIL_BYTES).into();
                ring.cap = wire::TAIL_BYTES;
            }
        }
    }

    fn read_output(&self, order: &ReadOrder, legacy: bool) -> (ReadAnswer, Option<Vec<u8>>) {
        let ring = lock(&self.ring);
        if self.output_expired() {
            // The compact final tail is reserved for terminal reporting.
            // A fresh read sees all output as dropped at expiry.
            let end = ring.total();
            (ReadAnswer::ok(order, end, &[], end, end), None)
        } else if legacy {
            let (from, to) = order.range(ring.total(), ring.dropped());
            let bytes = ring.slice(from, to);
            let answer = ReadAnswer::ok(order, from, &bytes, ring.total(), ring.dropped());
            (answer, Some(bytes))
        } else {
            (ring.answer(order), None)
        }
    }
}

/// A running tail a legacy report carried.
#[derive(Debug)]
struct SentTail {
    id: String,
    generation: u64,
    seq: u64,
}

#[derive(Debug, Default)]
struct Inner {
    tasks: BTreeMap<String, Entry>,
    // Walk snapshots by generation, so registrations after the cutoff
    // don't add unbounded work to any page.
    registrations: BTreeMap<u64, String>,
    /// Do not tie full-output expiry to page or receipt delivery.
    output_expiries: BTreeMap<(Instant, u64), String>,
    generation: u64,
    paging: paging::Mode,
    legacy_packing: legacy_report::Packing,
    /// Read answers for the next report.
    reads: BTreeMap<String, PendingRead>,
    /// Something changed: report now.
    dirty: bool,
    /// The server refused the task channel (401, 404, ...): every task was
    /// stopped and reporting is off until a new start.
    refused: bool,
    /// Shutting down (or about to replace the process): no new starts and
    /// no reports from the channel thread.
    closed: bool,
}

impl Inner {
    fn compact_due_output(&mut self, now: Instant) {
        // An outage or a slow page can leave many ended records. Bound
        // maintenance under the shared lock so control retains its lane.
        for _ in 0..wire::paging::MAX_PAGE_TASKS {
            let Some((&(deadline, generation), _)) = self.output_expiries.first_key_value() else {
                break;
            };
            if deadline > now {
                break;
            }
            let (_, id) = self.output_expiries.pop_first().unwrap();
            if let Some(entry) = self.tasks.get(&id).filter(|e| e.generation == generation) {
                entry.compact_expired_output();
            }
        }
    }

    fn confirm_terminals(&mut self, confirmed: Vec<&wire::paging::SentTerminal>) {
        for sent in confirmed {
            if let Some(e) = self
                .tasks
                .get_mut(sent.id())
                .filter(|e| e.generation == sent.registration_generation() && e.end.is_some())
            {
                e.end_acked = true;
            }
        }
    }

    fn insert(&mut self, id: String, entry: Entry) {
        self.registrations.insert(entry.generation, id.clone());
        self.tasks.insert(id, entry);
    }

    fn remove(&mut self, id: &str) {
        if let Some(e) = self.tasks.remove(id) {
            self.registrations.remove(&e.generation);
            if let Some(end) = e.end {
                self.output_expiries
                    .remove(&(end.at + wire::RETAIN_ENDED, e.generation));
            }
        }
    }

    fn retain(&mut self, keep: impl FnMut(&String, &mut Entry) -> bool) {
        self.tasks.retain(keep);
        self.registrations
            .retain(|_, id| self.tasks.contains_key(id));
        self.output_expiries
            .retain(|_, id| self.tasks.contains_key(id));
    }
}

#[derive(Debug)]
struct PendingRead {
    expires: Instant,
    // Keep an acknowledged ID until its expiry to suppress repeated orders.
    answer: Option<ReadAnswer>,
    /// Only a never-sent v1 answer may be shortened from these raw bytes.
    legacy_window: Option<Vec<u8>>,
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
    /// One legacy report or paged open/page at a time; it
    /// also holds what the exchanges so far mean ([`wire::Supervision`]: no
    /// lease, only a stop-all status stops the tasks).
    sending: Mutex<wire::Supervision>,
    control_sending: Mutex<()>,
    /// Set when the runner can't supervise tasks (the channel thread
    /// couldn't start): every start is refused with this reason.
    off: Mutex<Option<String>>,
    /// How a start reads its process's start time ([`proc_start_time`];
    /// replaced in tests).
    start_time_of: fn(i32) -> Option<u64>,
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
            control_sending: Mutex::new(()),
            off: Mutex::new(None),
            start_time_of: proc_start_time,
        })
    }

    /// Refuse every start from now on, with `why`.
    pub fn turn_off(&self, why: String) {
        *lock(&self.off) = Some(why);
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

    /// Persist the crash record of every running task.
    fn write_state(&self, g: &Inner) -> io::Result<()> {
        if let Ok(Some(f)) = &self.state {
            let tasks = g
                .tasks
                .iter()
                .filter(|(_, e)| e.end.is_none())
                .map(|(id, e)| StateTask {
                    id: id.clone(),
                    pid: e.proc.pid,
                    pgid: e.proc.pid,
                    start_time: e.proc.start_time,
                    container: e.proc.container.as_ref().map(|c| c.name.clone()),
                    docker_created: false,
                    docker_id: e.proc.docker_id.clone(),
                })
                .collect();
            f.write(&self.instance, tasks)?;
        }
        Ok(())
    }

    /// [`TaskTable::write_state`] where a failure can only be logged (a
    /// task ended or was forgotten: the file then lists one task too many,
    /// which the start-time check makes harmless).
    fn update_state(&self, g: &Inner) {
        if let Err(e) = self.write_state(g) {
            eprintln!("metro-runner: warning: could not write the task state file: {e}");
        }
    }

    /// Whether the bare report (no tails, no reads) with one more task of
    /// `space_id` fits [`wire::MAX_REPORT_BYTES`]. Measured from the real
    /// entries: an ended entry as it is (it no longer changes), a running
    /// one with the largest `output_bytes` it can reach (the only field that
    /// grows), and the new one likewise. Capacity comes back as soon as a
    /// task ends.
    fn fits_one_more(&self, g: &Inner, id: &str, space_id: &str) -> bool {
        let grows = wire::MAX_SAFE_INT;
        // A live entry can grow and end before the next report. Reserve its
        // largest reachable bare terminal encoding, not just its live row.
        let reserve = |id: &str, sid: &str, started| {
            let mut t = ReportedTask::ended(
                id,
                sid,
                started,
                grows,
                String::new(),
                Ended {
                    code: Some(i64::from(i32::MIN)),
                    ..Ended::stopped(EndedReason::RunnerShutdown)
                },
                grows as i64,
            );
            t.tail = None;
            t
        };
        let mut tasks: Vec<ReportedTask> = g
            .tasks
            .iter()
            .filter(|(_, e)| !e.forgotten)
            .map(|(id, e)| match &e.end {
                Some(end) => {
                    let mut t = ReportedTask::ended(
                        id,
                        &e.space_id,
                        e.started_at,
                        lock(&e.ring).total(),
                        String::new(),
                        end.ended,
                        end.ended_at,
                    );
                    // The bare list: a final tail can be deferred.
                    t.tail = None;
                    t
                }
                None => reserve(id, &e.space_id, e.started_at),
            })
            .collect();
        tasks.push(reserve(id, space_id, now_ms()));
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
        if let Some(why) = lock(&self.off).clone() {
            return Err(format!("this runner can't run background tasks: {why}"));
        }
        let id = args.task_id.clone();
        let mut g = lock(&self.inner);
        if g.closed || crate::shutdown_requested() {
            return Err("the runner is shutting down".into());
        }
        if !g.paging.is_legacy() && g.refused {
            return Err("the server refused this runner's paged task session".into());
        }
        if g.tasks.contains_key(&id) {
            return Err(format!("this runner already holds task {id}"));
        }
        if g.paging.is_legacy() && !self.fits_one_more(&g, &id, space_id) {
            // Ended tasks only keep their output readable: drop the oldest
            // of those the server has acknowledged as ended. An end it
            // hasn't seen yet is never dropped; then the start is refused.
            let mut ended: Vec<(Instant, String)> = g
                .tasks
                .iter()
                .filter(|(_, e)| e.end_acked)
                .filter_map(|(id, e)| e.end.as_ref().map(|end| (end.at, id.clone())))
                .collect();
            ended.sort();
            let mut fits = false;
            for (_, old) in ended {
                g.remove(&old);
                if self.fits_one_more(&g, &id, space_id) {
                    fits = true;
                    break;
                }
            }
            if !fits {
                return Err(TOO_MANY_TASKS.into());
            }
        }
        // The threads first: if one can't start, nothing has been spawned.
        // They wait for their pipe or the child (a dropped sender ends them).
        let ring = Arc::new(Mutex::new(Ring::new(wire::RING_BYTES)));
        let (out_tx, out_rx) = mpsc::channel();
        let (err_tx, err_rx) = mpsc::channel();
        let (child_tx, child_rx) = mpsc::channel::<Child>();
        let no_thread = |e: io::Error| format!("workspace.task_start: can't start a thread: {e}");
        spawn_reader(out_rx, ring.clone(), self.clone()).map_err(no_thread)?;
        spawn_reader(err_rx, ring.clone(), self.clone()).map_err(no_thread)?;
        let table = self.clone();
        let tid = id.clone();
        let wring = ring.clone();
        std::thread::Builder::new()
            .name("metro-task-wait".into())
            .spawn(move || {
                if let Ok(child) = child_rx.recv() {
                    let pid = child.id() as i32;
                    table.wait_task(&tid, child, pid, wring);
                }
            })
            .map_err(no_thread)?;
        let Prepared { command, container } = prepared;
        let docker = container.is_some();
        let mut child = if let Some(c) = &container {
            gated_docker(&command, c)
        } else {
            gated_command(&command)
        }
        .spawn()
        .map_err(|e| format!("workspace.task_start: failed to start process: {e}"))?;
        let pid = child.id() as i32;
        let mut gate = child.stdin.take().expect("piped");
        // Crash cleanup needs the start time: without it, don't run it.
        let Some(start_time) = (self.start_time_of)(pid) else {
            drop(g);
            eprintln!(
                "metro-runner: task {id}: can't read /proc/{pid}/stat (needed for crash \
                 cleanup); stopping it"
            );
            drop(gate);
            let _ = child.wait();
            return Err(
                "workspace.task_start: the runner can't read the process start time it needs \
                 for crash cleanup, so the task was not started"
                    .into(),
            );
        };
        lock(&ring).open = 2;
        let out = child.stdout.take().expect("piped");
        let err = child.stderr.take().expect("piped");
        g.generation += 1;
        let generation = g.generation;
        let started_at = now_ms();
        g.insert(
            id.clone(),
            Entry {
                space_id: space_id.to_owned(),
                generation,
                started_at,
                ring: ring.clone(),
                proc: Proc {
                    pid,
                    start_time,
                    container,
                    exited: false,
                    kill_at: None,
                    docker_stop_in_flight: false,
                    docker_id: None,
                },
                stop: None,
                forgotten: false,
                end: None,
                acked_seq: None,
                end_acked: false,
            },
        );
        // No start is answered without its crash record on disk.
        if let Err(e) = self.write_state(&g) {
            g.remove(&id);
            drop(g);
            eprintln!(
                "metro-runner: task {id}: can't write the task state file ({e}); stopping it"
            );
            drop(gate);
            let _ = child.wait();
            return Err(format!(
                "workspace.task_start: the runner can't record the task for crash cleanup ({e}), \
                 so it was not started"
            ));
        }
        if let Err(mpsc::SendError(mut child)) = child_tx.send(child) {
            g.remove(&id);
            self.update_state(&g);
            drop(g);
            drop(gate);
            let _ = child.wait();
            return Err("workspace.task_start: the task's waiter is gone; not started".into());
        }
        // The wrapper cannot execute the command on EOF or a partial write.
        // Keep the waiter out of the table until we know the release result.
        if let Err(e) = gate.write_all(b"go\n") {
            return Err(format!(
                "workspace.task_start: could not release start gate: {e}"
            ));
        }
        let docker_gate = docker.then_some((id.clone(), gate));
        for (tx, input) in [
            (
                out_tx,
                ReaderInput {
                    pipe: Box::new(out),
                    docker_gate,
                },
            ),
            (
                err_tx,
                ReaderInput {
                    pipe: Box::new(err),
                    docker_gate: None,
                },
            ),
        ] {
            if tx.send(input).is_err() {
                // It drops the unreleased second gate too.
                let mut r = lock(&ring);
                r.open = r.open.saturating_sub(1);
            }
        }
        // A start proves the server takes reports again.
        g.refused = false;
        g.dirty = true;
        drop(g);
        self.changed.notify_all();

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
        // An exit has a code or a signal. An end without either (a wait
        // failure) is answered as running: the next report carries
        // `failed` / `wait_failed`, which the server stores as lost.
        let (state, exit_code, signal) = match &e.end {
            Some(End { ended, .. }) if ended.code.is_some() || ended.signal.is_some() => {
                (StartState::Exited, ended.code, ended.signal)
            }
            _ => (StartState::Running, None, None),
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

    fn record_docker_id(&self, g: &mut Inner, id: &str, container_id: &exec::ContainerId) -> bool {
        let Some(e) = g.tasks.get_mut(id) else {
            return false;
        };
        if let Some(existing) = &e.proc.docker_id {
            return existing == container_id;
        }
        e.proc.docker_id = Some(container_id.clone());
        if let Err(e) = self.write_state(g) {
            g.tasks
                .get_mut(id)
                .expect("entry still locked")
                .proc
                .docker_id = None;
            eprintln!("metro-runner: task {id}: cannot persist Docker container ID: {e}");
            return false;
        }
        true
    }

    fn docker_created(&self, id: &str, container_id: exec::ContainerId, mut gate: ChildStdin) {
        let mut g = lock(&self.inner);
        let may_start = g
            .tasks
            .get(id)
            .is_some_and(|e| !e.proc.exited && e.stop.is_none())
            && !g.closed
            && !g.refused
            && !crate::shutdown_requested();
        if self.record_docker_id(&mut g, id, &container_id)
            && may_start
            && let Err(e) = writeln!(gate, "{}", container_id.as_str())
        {
            eprintln!("metro-runner: task {id}: cannot release Docker start gate: {e}");
        }
        // With Stop, or on a journal failure, EOF closes the gate without
        // starting the container. The waiter owns cleanup.
        self.changed.notify_all();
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
        if let Some(c) = &container {
            // Client exit does not establish container exit. Keep the entry
            // and crash record until creation is settled and absence can
            // be confirmed. Idempotent `rm -f` is not create evidence.
            loop {
                let mut docker_id = lock(&self.inner)
                    .tasks
                    .get(id)
                    .and_then(|e| e.proc.docker_id.clone());
                if docker_id.is_none()
                    && let Some(observed) = exec::discover_task_container(c, &self.instance, id)
                    && self.record_docker_id(&mut lock(&self.inner), id, &observed)
                {
                    docker_id = Some(observed);
                }
                if let Some(docker_id) = docker_id
                    && exec::remove_task_container(&c.docker_bin, &docker_id)
                {
                    break;
                }
                std::thread::sleep(wire::REPORT_EVERY);
            }
        }
        let status: Option<ExitStatus> = match seen {
            Ok(()) => {
                // The leader is a zombie: its pid (the group id) can't be
                // reused yet. Whatever the command left behind goes too.
                signal_group(pid, libc::SIGKILL);
                child.wait().ok()
            }
            Err(e) => {
                eprintln!("metro-runner: task {id}: waiting for the process failed: {e}");
                // Ownership is lost (for example ECHILD: something else
                // reaped it, and its pid may already be reused): never
                // signal it or its group. Only try to reap it, bounded, so
                // no zombie of ours stays behind.
                let until = Instant::now() + REAP_WAIT;
                loop {
                    match child.try_wait() {
                        Ok(None) if Instant::now() < until => {
                            std::thread::sleep(Duration::from_millis(20))
                        }
                        Ok(None) => {
                            eprintln!("metro-runner: task {id}: the process wasn't reaped");
                            break;
                        }
                        _ => break,
                    }
                }
                // Its status isn't trusted: the end is `wait_failed`.
                None
            }
        };
        self.finish_task(id, status, &ring);
    }

    fn finish_task(&self, id: &str, status: Option<ExitStatus>, ring: &Mutex<Ring>) {
        let until = Instant::now() + DRAIN_WAIT;
        while lock(ring).open > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut g = lock(&self.inner);
        if let Some(e) = g.tasks.get_mut(id) {
            // Readers can still be blocked in read after the drain deadline.
            // Freeze the contents and offsets before publishing the end.
            lock(ring).frozen = true;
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
            // Refusal stops tasks and reporting, but is not a terminal
            // receipt. Only an authoritative Forget can discard an owed end.
            if e.forgotten {
                g.remove(id);
            } else {
                let e = &g.tasks[id];
                let expiry = (
                    e.end.as_ref().unwrap().at + wire::RETAIN_ENDED,
                    e.generation,
                );
                g.output_expiries.insert(expiry, id.to_owned());
            }
            g.dirty = true;
            self.update_state(&g);
        }
        drop(g);
        self.changed.notify_all();
    }

    /// Ask a task to stop (idempotent; returns at once).
    pub fn stop(self: &Arc<Self>, id: &str, reason: EndedReason) {
        let started = {
            let mut g = lock(&self.inner);
            self.begin_stop(&mut g, id, reason)
        };
        if let Some(container) = started {
            self.spawn_stopper(id.to_owned(), container);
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

    /// Mark a stop and send SIGTERM to the group now, under the lock;
    /// SIGKILL is due after the grace ([`TaskTable::tick`]). Returns the
    /// task's container (for `docker stop`) when a stop began.
    fn begin_stop(
        &self,
        g: &mut Inner,
        id: &str,
        reason: EndedReason,
    ) -> Option<Option<ContainerRef>> {
        if !Self::mark_stop(g, id, reason) {
            return None;
        }
        let e = g.tasks.get_mut(id)?;
        if !e.proc.exited && e.proc.container.is_none() {
            signal_group(e.proc.pid, libc::SIGTERM);
            e.proc.kill_at = Some(Instant::now() + self.grace);
        }
        Some(e.proc.container.clone())
    }

    /// SIGKILL every stopping task whose grace is over. Runs on the
    /// stopper threads, the channel loop and the shutdown wait, so a stop
    /// completes even when its own thread couldn't start.
    fn tick(&self, g: &mut Inner) {
        let now = Instant::now();
        for e in g.tasks.values_mut() {
            if !e.proc.exited && e.proc.kill_at.is_some_and(|at| now >= at) {
                signal_group(e.proc.pid, libc::SIGKILL);
                e.proc.kill_at = None;
            }
        }
    }

    /// The rest of a stop on its own thread: `docker stop`/`rm` for a
    /// container, SIGKILL at the end of the grace. If the thread can't
    /// start, the next tick still sends SIGKILL (and the docker client's
    /// SIGTERM is forwarded to the container).
    fn spawn_stopper(self: &Arc<Self>, id: String, container: Option<ContainerRef>) {
        if container.is_some() {
            let mut g = lock(&self.inner);
            let Some(e) = g.tasks.get_mut(&id).filter(|e| {
                e.proc.docker_id.is_some() && !e.proc.exited && !e.proc.docker_stop_in_flight
            }) else {
                return;
            };
            e.proc.docker_stop_in_flight = true;
        }
        let table = self.clone();
        let tid = id.clone();
        let r = std::thread::Builder::new()
            .name("metro-task-stop".into())
            .spawn(move || table.stop_task(&tid, container));
        if let Err(e) = r {
            if let Some(e) = lock(&self.inner).tasks.get_mut(&id) {
                e.proc.docker_stop_in_flight = false;
            }
            eprintln!(
                "metro-runner: can't start a stop thread ({e}); the channel finishes the stop"
            );
        }
    }

    fn retry_docker_stops(self: &Arc<Self>) {
        let pending: Vec<_> = lock(&self.inner)
            .tasks
            .iter()
            .filter_map(|(id, e)| {
                if e.stop.is_some()
                    && e.proc.docker_id.is_some()
                    && !e.proc.exited
                    && !e.proc.docker_stop_in_flight
                {
                    Some((id.clone(), Some(e.proc.container.clone()?)))
                } else {
                    None
                }
            })
            .collect();
        for (id, container) in pending {
            self.spawn_stopper(id, container);
        }
    }

    fn stop_task(&self, id: &str, container: Option<ContainerRef>) {
        if let Some(c) = &container {
            loop {
                let docker_id = {
                    let g = lock(&self.inner);
                    let Some(docker_id) = g
                        .tasks
                        .get(id)
                        .filter(|e| !e.proc.exited)
                        .and_then(|e| e.proc.docker_id.clone())
                    else {
                        return;
                    };
                    docker_id
                };
                exec::stop_task_container(&c.docker_bin, &docker_id, self.grace);
                if exec::remove_task_container(&c.docker_bin, &docker_id) {
                    let g = lock(&self.inner);
                    if let Some(e) = g.tasks.get(id)
                        && !e.proc.exited
                    {
                        signal_group(e.proc.pid, libc::SIGKILL);
                    }
                    return;
                }
                std::thread::sleep(wire::REPORT_EVERY);
            }
        }
        let mut g = lock(&self.inner);
        loop {
            self.tick(&mut g);
            match g.tasks.get(id) {
                Some(e) if !e.proc.exited && e.proc.kill_at.is_some() => {}
                _ => return,
            }
            g = self
                .changed
                .wait_timeout(g, Duration::from_millis(50))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// Stop every task (returns at once).
    pub fn stop_all(self: &Arc<Self>, reason: EndedReason) {
        let started = {
            let mut g = lock(&self.inner);
            self.begin_stop_all(&mut g, reason)
        };
        for (id, container) in started {
            self.spawn_stopper(id, container);
        }
    }

    fn begin_stop_all(
        &self,
        g: &mut Inner,
        reason: EndedReason,
    ) -> Vec<(String, Option<ContainerRef>)> {
        let ids: Vec<String> = g.tasks.keys().cloned().collect();
        ids.into_iter()
            .filter_map(|id| {
                let c = self.begin_stop(g, &id, reason)?;
                Some((id, c))
            })
            .collect()
    }

    /// Wait until no task runs, or `timeout`. True if none runs.
    pub fn wait_all_ended(self: &Arc<Self>, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            self.retry_docker_stops();
            let mut g = lock(&self.inner);
            self.tick(&mut g);
            if g.tasks.values().all(|e| e.end.is_some()) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            drop(
                self.changed
                    .wait_timeout(g, (deadline - now).min(Duration::from_millis(100)))
                    .unwrap_or_else(|p| p.into_inner()),
            );
        }
    }

    /// The server refused the channel: stop everything, report nothing
    /// until a new start.
    fn refuse(self: &Arc<Self>, why: &str, legacy: bool) -> bool {
        // One lock: no start can slip in between refusing and stopping.
        let started = {
            let mut g = lock(&self.inner);
            if legacy != g.paging.is_legacy() || g.refused {
                return false;
            }
            eprintln!(
                "metro-runner: task channel refused ({why}); stopping background tasks and no longer reporting"
            );
            g.refused = true;
            g.reads.clear();
            self.begin_stop_all(&mut g, EndedReason::ServerUnknown)
        };
        for (id, container) in started {
            self.spawn_stopper(id, container);
        }
        true
    }

    /// Take a report (and the tails it acknowledges once accepted), or
    /// `None` when there is nothing to report or the channel is refused.
    fn take_report(
        &self,
        g: &mut Inner,
        final_report: bool,
    ) -> Option<(TaskReport, Vec<SentTail>)> {
        g.dirty = false;
        if g.refused || !g.paging.is_legacy() {
            return None;
        }
        // Retention.
        g.retain(|_, e| match &e.end {
            Some(end) => !e.forgotten && (!e.end_acked || end.at.elapsed() < wire::RETAIN_ENDED),
            None => true,
        });
        {
            let mut sent = Vec::new();
            let tasks: Vec<ReportedTask> = g
                .tasks
                .iter()
                .filter(|(_, e)| !e.forgotten)
                .map(|(id, e)| {
                    e.compact_expired_output();
                    let r = lock(&e.ring);
                    match &e.end {
                        Some(end) => {
                            // An ended entry carries its final tail until
                            // the server confirms it with a receipt.
                            let mut t = ReportedTask::ended(
                                id,
                                &e.space_id,
                                e.started_at,
                                r.total(),
                                if e.end_acked { String::new() } else { r.tail() },
                                end.ended,
                                end.ended_at,
                            );
                            if e.end_acked {
                                t.tail = None;
                            }
                            t
                        }
                        None => {
                            let changed = e.acked_seq != Some(r.seq());
                            if changed {
                                sent.push(SentTail {
                                    id: id.clone(),
                                    generation: e.generation,
                                    seq: r.seq(),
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
                reads: vec![],
            };
            match g
                .legacy_packing
                .fit(&mut report, &g.reads, wire::MAX_REPORT_BYTES, final_report)
            {
                Ok(()) => {
                    let with_tail: BTreeSet<_> = report
                        .tasks
                        .iter()
                        .filter(|entry| entry.tail.is_some())
                        .map(|entry| entry.id.as_str())
                        .collect();
                    sent.retain(|s| with_tail.contains(s.id.as_str()));
                    Some((report, sent))
                }
                Err(e) => {
                    eprintln!("metro-runner: warning: task report not sent: {e}");
                    None
                }
            }
        }
    }

    /// Apply a `200` answer.
    #[cfg(test)]
    fn apply(self: &Arc<Self>, orders: TaskOrders, sent: Vec<SentTail>) {
        self.apply_guarded(orders, sent, |_, _| true, |_| true);
    }

    fn apply_guarded(
        self: &Arc<Self>,
        mut orders: TaskOrders,
        sent: Vec<SentTail>,
        order_matches: impl Fn(&str, u64) -> bool,
        active: impl FnOnce(&mut Inner) -> bool,
    ) {
        let mut to_stop = Vec::new();
        {
            let mut g = lock(&self.inner);
            if !active(&mut g) {
                return;
            }
            let eligible = |id: &str| {
                g.tasks
                    .get(id)
                    .is_none_or(|e| order_matches(id, e.generation))
            };
            orders.stop.retain(|id| eligible(id));
            orders.forget.retain(|id| eligible(id));
            orders.reads.retain(|order| eligible(&order.task_id));
            for s in sent {
                if let Some(e) = g
                    .tasks
                    .get_mut(&s.id)
                    .filter(|e| e.generation == s.generation)
                {
                    e.acked_seq = Some(s.seq);
                }
            }
            let forget: BTreeSet<&String> = orders.forget.iter().collect();
            for id in &orders.stop {
                let reason = if forget.contains(id) {
                    EndedReason::ServerUnknown
                } else {
                    EndedReason::Requested
                };
                if let Some(c) = self.begin_stop(&mut g, id, reason) {
                    to_stop.push((id.clone(), c));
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
                    g.remove(id);
                } else if let Some(c) = self.begin_stop(&mut g, id, EndedReason::ServerUnknown) {
                    // A task the server forgot never runs unaccounted for.
                    to_stop.push((id.clone(), c));
                }
                // Keep a live task's process handle, but do not walk a
                // forgotten registration in subsequent pages.
                if let Some(generation) = g.tasks.get(id).map(|e| e.generation) {
                    g.registrations.remove(&generation);
                }
            }
            for order in &orders.reads {
                if g.reads.contains_key(&order.id) {
                    continue;
                }
                let (answer, legacy_window) = match g.tasks.get(&order.task_id) {
                    Some(e) if !e.forgotten => e.read_output(order, g.paging.is_legacy()),
                    _ => (
                        ReadAnswer::failed(order, wire::read_error::UNKNOWN_TASK),
                        None,
                    ),
                };
                g.reads.insert(
                    order.id.clone(),
                    PendingRead {
                        expires: Instant::now() + Duration::from_secs(10),
                        answer: Some(answer),
                        legacy_window,
                    },
                );
                g.dirty = true;
            }
            if !orders.forget.is_empty() {
                self.update_state(&g);
            }
        }
        for (id, container) in to_stop {
            self.spawn_stopper(id, container);
        }
        self.changed.notify_all();
    }

    /// Send one report now, if there is one. Returns what happened, `None`
    /// when nothing was sent.
    pub fn report_once(
        self: &Arc<Self>,
        post: &dyn Fn(&str) -> Exchange,
    ) -> Option<Result<(), String>> {
        self.report_legacy(post, false)
    }

    fn report_legacy(
        self: &Arc<Self>,
        post: &dyn Fn(&str) -> Exchange,
        final_report: bool,
    ) -> Option<Result<(), String>> {
        if lock(&self.off).is_some() {
            return None;
        }
        let mut sup = lock(&self.sending);
        let (report, sent, terminals) = {
            let mut g = lock(&self.inner);
            g.reads.retain(|_, r| r.expires > Instant::now());
            let (report, sent) = self.take_report(&mut g, final_report)?;
            for answer in &report.reads {
                let pending = g.reads.get_mut(&answer.id).expect("buffered read");
                if pending.legacy_window.take().is_some() {
                    // Freeze the answer before POST, including for an
                    // ambiguous delivery or failed response.
                    pending.answer = Some(answer.clone());
                }
            }
            let terminals: Vec<_> = report
                .tasks
                .iter()
                .filter_map(|entry| {
                    wire::paging::SentTerminal::from_entry(entry, g.tasks[&entry.id].generation)
                })
                .collect();
            (report, sent, terminals)
        };
        let now = Instant::now();
        if sup.must_stop_all(now) {
            // Reporting was refused and a new start reopened it.
            *sup = wire::Supervision::new();
        }
        let ex = post(&report.to_json());
        let outcome = sup.record(ex.status, Instant::now());
        if sup.must_stop_all(Instant::now()) {
            let why = stop_all_reason(ex.status);
            return self.refuse(&why, true).then_some(Err(why));
        }
        let orders = match outcome {
            wire::ReportOutcome::Orders => wire::paging::LegacyReply::parse(&ex.body),
            _ => Err(match (ex.status, ex.error) {
                (Some(s), _) => format!("HTTP {s}"),
                (None, e) => e.unwrap_or_else(|| "transport failure".into()),
            }),
        };
        match orders {
            Ok(mut reply) => {
                // Still holding `sending`: acknowledgements land before the
                // next report is taken.
                self.apply_guarded(
                    std::mem::take(&mut reply.orders),
                    sent,
                    |_, _| true,
                    |g| {
                        if !g.paging.is_legacy() {
                            return false;
                        }
                        g.confirm_terminals(reply.confirmed_terminals(&terminals));
                        for answer in report.reads {
                            if let Some(r) = g.reads.get_mut(&answer.id) {
                                r.answer = None;
                            }
                        }
                        true
                    },
                );
                Some(Ok(()))
            }
            // Retry (an unusable 200 body too); never stops a task.
            Err(why) => {
                let mut g = lock(&self.inner);
                if g.paging.is_legacy() {
                    g.dirty = true;
                    Some(Err(why))
                } else {
                    None
                }
            }
        }
    }

    /// The task channel loop (its own thread). Reports once at start, every
    /// [`wire::REPORT_EVERY`] while holding a task, and at once on a change.
    /// Returns when shutdown is requested. A panic inside is logged and the
    /// loop starts again.
    pub fn run_channel(self: &Arc<Self>, post: &dyn Fn(&str) -> Exchange) {
        self.run_channel_with(post, None);
    }

    pub(crate) fn run_server_channel(self: &Arc<Self>, client: &crate::client::ServerClient) {
        let table = Arc::clone(self);
        let control_client = client.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("metro-task-control".into())
            .spawn(move || table.run_paged_control(&control_client))
        {
            let why = format!("the task control thread can't start ({e})");
            self.turn_off(why.clone());
            self.refuse(&why, false);
        }
        self.run_channel_with(
            &|body| client.post_tasks(body),
            Some(&|open, body| client.post_paged_tasks(open, body, None)),
        );
    }

    fn run_channel_with(
        self: &Arc<Self>,
        post: &dyn Fn(&str) -> Exchange,
        paged: Option<&paging::Post<'_>>,
    ) {
        loop {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.channel_loop(post, paged)
            }));
            if r.is_ok() || !crate::util::sleep_interruptible(Duration::from_secs(1)) {
                return;
            }
            eprintln!("metro-runner: the task channel failed; restarting it");
        }
    }

    fn channel_loop(
        self: &Arc<Self>,
        post: &dyn Fn(&str) -> Exchange,
        paged: Option<&paging::Post<'_>>,
    ) {
        let mut backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(30));
        let mut next_at = Instant::now();
        let mut retry_at = Instant::now();
        loop {
            self.retry_docker_stops();
            let use_paged = {
                let mut g = lock(&self.inner);
                loop {
                    if crate::shutdown_requested() {
                        return;
                    }
                    self.tick(&mut g);
                    let now = Instant::now();
                    if !g.closed && !g.refused {
                        if g.paging.ready(now, paging::Lane::Page) && paged.is_some() {
                            break true;
                        }
                        if g.paging.is_legacy()
                            && ((g.dirty && now >= retry_at)
                                || ((!g.tasks.is_empty()
                                    || g.reads.values().any(|r| r.answer.is_some()))
                                    && now >= next_at))
                        {
                            break false;
                        }
                    }
                    g = self
                        .changed
                        .wait_timeout(g, Duration::from_millis(100))
                        .unwrap_or_else(|p| p.into_inner())
                        .0;
                    if g.tasks.values().any(|e| {
                        e.stop.is_some()
                            && e.proc.docker_id.is_some()
                            && !e.proc.exited
                            && e.proc.container.is_some()
                            && !e.proc.docker_stop_in_flight
                    }) {
                        drop(g);
                        self.retry_docker_stops();
                        g = lock(&self.inner);
                    }
                }
            };
            if use_paged {
                if let Some(Err(e)) = self.paged_on(
                    paging::Lane::Page,
                    paged.unwrap(),
                    wire::MAX_REPORT_BYTES,
                    false,
                ) {
                    eprintln!("metro-runner: task paging exchange failed: {e}");
                }
                continue;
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
        self.stop_for_shutdown();
        if let Some(Err(e)) = self.report_legacy(post, true) {
            eprintln!("metro-runner: the last task report failed: {e}");
        }
    }

    pub(crate) fn shut_down_server(self: &Arc<Self>, client: &crate::client::ServerClient) {
        self.stop_for_shutdown();
        if lock(&self.inner).paging.is_legacy() {
            if let Some(Err(e)) = self.report_legacy(&|body| client.post_tasks(body), true) {
                eprintln!("metro-runner: the last task report failed: {e}");
            }
        } else {
            self.flush_paged(client);
        }
    }

    fn stop_for_shutdown(self: &Arc<Self>) {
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
    }

    /// Take starts and report again (a self-update didn't happen).
    pub fn reopen(&self) {
        lock(&self.inner).closed = false;
        self.changed.notify_all();
    }
}

fn gated_command(command: &std::process::Command) -> std::process::Command {
    let mut gate = std::process::Command::new("/bin/sh");
    gate.args([
        "-c",
        "IFS= read -r release && [ \"$release\" = go ] || exit 125; exec \"$@\" </dev/null",
        "metro-task-gate",
    ]);
    gate.arg(command.get_program()).args(command.get_args());
    prepare_gate(gate, command)
}

fn gated_docker(command: &std::process::Command, c: &ContainerRef) -> std::process::Command {
    let mut gate = std::process::Command::new("/bin/sh");
    gate.args([
        "-c",
        concat!(
            "IFS= read -r release && [ \"$release\" = go ] || exit 125; ",
            "docker=$1; shift; ",
            "created=$(\"$docker\" \"$@\" </dev/null) || exit $?; ",
            "printf '%s\\n' \"$created\" || exit 125; ",
            "IFS= read -r approved && [ \"$approved\" = \"$created\" ] || exit 125; ",
            "exec \"$docker\" start --attach \"$approved\" </dev/null"
        ),
        "metro-docker-gate",
        &c.docker_bin,
    ]);
    gate.args(command.get_args());
    prepare_gate(gate, command)
}

fn prepare_gate(
    mut gate: std::process::Command,
    command: &std::process::Command,
) -> std::process::Command {
    gate.env_clear();
    for (key, value) in command.get_envs() {
        if let Some(value) = value {
            gate.env(key, value);
        }
    }
    if let Some(dir) = command.get_current_dir() {
        gate.current_dir(dir);
    }
    gate.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    gate
}

struct ReaderInput {
    pipe: Box<dyn Read + Send>,
    docker_gate: Option<(String, ChildStdin)>,
}

/// A reader thread: waits for its pipe, then drains it into `ring`.
fn spawn_reader(
    rx: mpsc::Receiver<ReaderInput>,
    ring: Arc<Mutex<Ring>>,
    table: Arc<TaskTable>,
) -> io::Result<()> {
    std::thread::Builder::new()
        .name("metro-task-read".into())
        .spawn(move || {
            let Ok(ReaderInput {
                pipe: mut r,
                docker_gate,
            }) = rx.recv()
            else {
                return;
            };
            if let Some((id, gate)) = docker_gate {
                let mut ack = [0; 65];
                if r.read_exact(&mut ack).is_ok()
                    && ack[64] == b'\n'
                    && let Ok(text) = std::str::from_utf8(&ack[..64])
                    && let Ok(container_id) = exec::ContainerId::try_from(text.to_owned())
                {
                    table.docker_created(&id, container_id, gate);
                }
            }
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
        })
        .map(|_| ())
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

/// Open the task state file for `cfg` with every check (design §3.5):
///
/// - the folder from [`state_dir`], with its existing part resolved
///   (symlinks followed) and no `..`;
/// - never in a folder agents can write: not the dedicated workspace (the
///   Space root) or anything inside it, not inside a reusable runner's
///   `spaces/`;
/// - the folder, the lock and the state file owned by this user and not
///   writable by group or others.
///
/// Any failure means background tasks are off, with the reason.
pub fn open_state(
    cfg: &Config,
    get: impl Fn(&str) -> Option<String>,
) -> Result<(StateFile, Option<StateDoc>), String> {
    let file = lock_state(cfg, get)?;
    let prev = file.read()?;
    Ok((file, prev))
}

pub fn lock_state(cfg: &Config, get: impl Fn(&str) -> Option<String>) -> Result<StateFile, String> {
    let dir = resolve(&state_dir(cfg, get)?)?;
    check_outside_spaces(cfg, &dir)?;
    let key = state_key(&cfg.server_url, &cfg.workspace);
    let opened = StateFile::lock(&dir, &key)?;
    // Created now: check the real path again.
    let real =
        fs::canonicalize(&dir).map_err(|e| format!("can't resolve {}: {e}", dir.display()))?;
    check_outside_spaces(cfg, &real)?;
    Ok(opened)
}

/// The process lock is deliberately separate from the configurable journal
/// path. Never unlink a lock file: doing so could split holders across inodes.
pub struct IdentityLock {
    _file: File,
    _directory: File,
}

pub fn lock_identity(cfg: &Config) -> Result<IdentityLock, String> {
    use std::os::unix::fs::MetadataExt;
    let tmp = Path::new("/tmp");
    let meta = fs::symlink_metadata(tmp).map_err(|e| format!("can't inspect /tmp: {e}"))?;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o1000 == 0 {
        return Err("the runner identity lock requires a root-owned sticky /tmp".into());
    }
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let dir = tmp.join(format!("metro-runner-identity-{uid}"));
    lock_anchor(cfg, &dir)
}

fn lock_anchor(cfg: &Config, dir: &Path) -> Result<IdentityLock, String> {
    use std::{os::fd::AsRawFd, os::unix::fs::MetadataExt};
    check_outside_spaces(cfg, dir)?;
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("can't create {}: {e}", dir.display())),
    }
    let anchor = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(dir)
        .map_err(|e| format!("can't open {}: {e}", dir.display()))?;
    let meta = anchor
        .metadata()
        .map_err(|e| format!("can't inspect {}: {e}", dir.display()))?;
    check_private(&meta, dir)?;
    // A shared directory flock tells lock-aware tmp cleaners not to sweep
    // it while any Metro process is using it.
    anchor
        .lock_shared()
        .map_err(|e| format!("can't lock {}: {e}", dir.display()))?;
    let current =
        fs::symlink_metadata(dir).map_err(|e| format!("can't inspect {}: {e}", dir.display()))?;
    if (meta.dev(), meta.ino()) != (current.dev(), current.ino()) {
        return Err(format!(
            "runner identity lock directory {} changed",
            dir.display()
        ));
    }
    let key = state_key(&cfg.server_url, &cfg.workspace);
    let path =
        PathBuf::from(format!("/proc/self/fd/{}", anchor.as_raw_fd())).join(format!("{key}.lock"));
    Ok(IdentityLock {
        _file: take_lock_file(&path)?,
        _directory: anchor,
    })
}

/// The durable identity anchor is based on the OS account, not HOME, XDG
/// or the journal setting. A separate /tmp lock still fences the claim
/// loop when tasks are disabled and this durable anchor is unavailable.
pub struct JournalBinding {
    anchor: IdentityLock,
    record: PathBuf,
}

pub enum JournalLocation {
    First,
    Current,
    Move { _old: StateFile },
}

impl JournalBinding {
    pub fn lock(cfg: &Config) -> Result<Self, String> {
        use std::os::fd::AsRawFd;
        let home =
            account_home().map_err(|e| format!("can't find the runner account home: {e}"))?;
        let home = fs::canonicalize(&home)
            .map_err(|e| format!("can't resolve {}: {e}", home.display()))?;
        let dir = home.join(".metro-runner-identity");
        let home = File::open(&home).map_err(|e| format!("can't open {}: {e}", home.display()))?;
        check_private(
            &home.metadata().map_err(|e| e.to_string())?,
            dir.parent().unwrap(),
        )?;
        let anchor = lock_anchor(cfg, &dir)?;
        // The identity directory itself must survive a crash or reboot.
        home.sync_all()
            .map_err(|e| format!("can't sync the runner account home: {e}"))?;
        let key = state_key(&cfg.server_url, &cfg.workspace);
        let record = PathBuf::from(format!("/proc/self/fd/{}", anchor._directory.as_raw_fd()))
            .join(format!("{key}.journal.json"));
        Ok(Self { anchor, record })
    }

    pub fn check_location(
        &self,
        cfg: &Config,
        file: &StateFile,
    ) -> Result<JournalLocation, String> {
        let Some(bytes) = read_private_file(&self.record, 32 * 1024)? else {
            return Ok(JournalLocation::First);
        };
        let old: PathBuf = serde_json::from_slice(&bytes)
            .map_err(|_| "the runner's journal-location binding is malformed".to_owned())?;
        let restore = |why: &str| {
            format!(
                "the runner is bound to task journal {} ({why}); restore it and restart with {STATE_DIR_ENV} pointing to its directory before changing journal locations",
                old.display(),
            )
        };
        if old == file.path() {
            return match fs::symlink_metadata(file.path()) {
                Ok(_) => Ok(JournalLocation::Current),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Err(restore("journal missing")),
                Err(e) => Err(restore(&e.to_string())),
            };
        }
        let dir = old
            .parent()
            .filter(|p| p.is_absolute())
            .ok_or_else(|| restore("invalid journal location"))?;
        if fs::canonicalize(dir).as_deref().ok() != Some(dir) {
            return Err(restore("previous journal directory is missing or moved"));
        }
        check_outside_spaces(cfg, dir).map_err(|e| restore(&e))?;
        let key = state_key(&cfg.server_url, &cfg.workspace);
        let old_file = StateFile::lock(dir, &key).map_err(|e| restore(&e))?;
        if old_file.path() != old {
            return Err(restore("invalid journal filename"));
        }
        match old_file.read().map_err(|e| restore(&e))? {
            Some(doc) if doc.tasks.is_empty() && doc.stale_instances.is_empty() => {
                Ok(JournalLocation::Move { _old: old_file })
            }
            Some(_) => Err(restore("cleanup is unresolved")),
            None => Err(restore("journal missing")),
        }
    }

    pub fn bind(&self, file: &StateFile) -> io::Result<()> {
        let bytes = serde_json::to_vec(file.path()).map_err(io::Error::other)?;
        write_atomic(&self.record, &bytes, &self.anchor._directory)
    }
}

fn account_home() -> io::Result<PathBuf> {
    use std::{
        ffi::{CStr, OsStr},
        os::unix::ffi::OsStrExt,
    };
    let mut buf = vec![0u8; 4096];
    loop {
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        // SAFETY: fixed valid outputs and scratch buffer for getpwuid_r.
        let rc = unsafe {
            libc::getpwuid_r(
                libc::geteuid(),
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf.len() < 1024 * 1024 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        if result.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no OS account record",
            ));
        }
        // SAFETY: libc returned a passwd entry and NUL-terminated strings
        // into the still-live scratch buffer.
        let home = unsafe { CStr::from_ptr((*result).pw_dir) };
        let home = PathBuf::from(OsStr::from_bytes(home.to_bytes()));
        return if home.is_absolute() {
            Ok(home)
        } else {
            Err(io::Error::other("account home is not absolute"))
        };
    }
}

/// `p` with its longest existing prefix canonicalized and the rest
/// appended. Refuses `..`.
fn resolve(p: &Path) -> Result<PathBuf, String> {
    use std::path::Component;
    if !p.is_absolute() || p.components().any(|c| c == Component::ParentDir) {
        return Err(format!(
            "the task state folder {} must be an absolute path without `..`",
            p.display()
        ));
    }
    let mut existing = p.to_path_buf();
    let mut rest = Vec::new();
    loop {
        if let Ok(real) = fs::canonicalize(&existing) {
            let mut out = real;
            out.extend(rest.iter().rev());
            return Ok(out);
        }
        match existing.file_name() {
            Some(name) => rest.push(name.to_owned()),
            None => return Err(format!("can't resolve {}", p.display())),
        }
        existing.pop();
    }
}

fn check_outside_spaces(cfg: &Config, dir: &Path) -> Result<(), String> {
    let ws = fs::canonicalize(&cfg.workspace).unwrap_or_else(|_| cfg.workspace.clone());
    let (inside, what) = match cfg.credential {
        Credential::Dedicated => (dir.starts_with(&ws), ws.clone()),
        Credential::Reusable => {
            let spaces = ws.join(crate::spaces::SPACES_DIR);
            (dir.starts_with(&spaces), spaces)
        }
    };
    if inside {
        return Err(format!(
            "the task state folder {} is inside {}, which agents can write; set {STATE_DIR_ENV} \
             to a folder outside it",
            dir.display(),
            what.display()
        ));
    }
    Ok(())
}

/// Owned by this user and not writable by group or others.
fn check_private(meta: &fs::Metadata, path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me {
        return Err(format!("{} is owned by another user", path.display()));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(format!("{} is writable by group or others", path.display()));
    }
    Ok(())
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
    /// Legacy acknowledgement, not identity evidence. Kept for decoding
    /// and preserving older journals, but never sufficient for cleanup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub docker_created: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker_id: Option<exec::ContainerId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateDoc {
    pub version: u32,
    pub instance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_scope: Option<String>,
    /// Earlier instances whose docker containers couldn't be swept yet.
    #[serde(default)]
    pub stale_instances: Vec<String>,
    pub tasks: Vec<StateTask>,
}

const STATE_VERSION: u32 = 1;
pub const LOCK_BUSY: &str = "another runner process uses ";

/// The open state file, locked for this process's lifetime.
pub struct StateFile {
    path: PathBuf,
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
        let file = Self::lock(dir, key)?;
        let prev = file.read()?;
        Ok((file, prev))
    }

    fn lock(dir: &Path, key: &str) -> Result<Self, String> {
        let created: Vec<_> = dir.ancestors().take_while(|p| !p.exists()).collect();
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        let meta =
            fs::symlink_metadata(dir).map_err(|e| format!("can't read {}: {e}", dir.display()))?;
        if !meta.is_dir() {
            return Err(format!("{} isn't a folder", dir.display()));
        }
        check_private(&meta, dir)?;
        // Persist newly created directory entries too, so a power loss
        // cannot unlink a journal whose own directory was synced.
        for path in created {
            if let Some(parent) = path.parent() {
                File::open(parent)
                    .and_then(|f| f.sync_all())
                    .map_err(|e| format!("can't sync {}: {e}", parent.display()))?;
            }
        }
        let lock_path = dir.join(format!("tasks-state-{key}.lock"));
        Ok(Self {
            path: dir.join(format!("tasks-state-{key}.json")),
            _lock: take_lock_file(&lock_path)?,
        })
    }
}

fn take_lock_file(lock_path: &Path) -> Result<File, String> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock_path)
        .map_err(|e| format!("can't open {}: {e}", lock_path.display()))?;
    let meta = lock
        .metadata()
        .map_err(|e| format!("can't read {}: {e}", lock_path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} isn't a file", lock_path.display()));
    }
    check_private(&meta, lock_path)?;
    lock.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => format!("{LOCK_BUSY}{}", lock_path.display()),
        std::fs::TryLockError::Error(e) => format!("can't lock {}: {e}", lock_path.display()),
    })?;
    Ok(lock)
}

impl StateFile {
    pub fn read(&self) -> Result<Option<StateDoc>, String> {
        let path = &self.path;
        let Some(file) = open_private_file(path)? else {
            return Ok(None);
        };
        // Unlike network requests, the operator-owned crash journal must
        // hold every process. An aggregate byte cap would make a journal
        // we durably wrote impossible to read after a crash.
        let doc: StateDoc = serde_json::from_reader(std::io::BufReader::new(file))
            .map_err(|_| format!("task journal {} is malformed", path.display()))?;
        if doc.version != STATE_VERSION
            || !wire::valid_instance(&doc.instance)
            || doc.stale_instances.iter().any(|i| !wire::valid_instance(i))
            || doc.tasks.iter().any(|t| {
                !wire::valid_task_id(&t.id)
                    || t.pid <= 1
                    || t.pid != t.pgid
                    || (t.docker_id.is_some() && t.container.is_none())
                    || t.container
                        .as_ref()
                        .is_some_and(|n| !valid_container_name(n))
            })
        {
            return Err(format!(
                "task journal {} has an unsupported format",
                path.display()
            ));
        }
        Ok(Some(doc))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Replace the file atomically (mode 600).
    pub fn write(&self, instance: &str, tasks: Vec<StateTask>) -> io::Result<()> {
        let scope = process_scope()
            .ok_or_else(|| io::Error::other("cannot identify this boot and PID namespace"))?;
        self.write_doc(&StateDoc {
            version: STATE_VERSION,
            instance: instance.to_owned(),
            process_scope: Some(scope),
            stale_instances: Vec::new(),
            tasks,
        })
    }

    pub fn write_doc(&self, doc: &StateDoc) -> io::Result<()> {
        write_atomic_with(
            &self.path,
            &File::open(self.path.parent().expect("journal parent"))?,
            |output| {
                let mut writer = std::io::BufWriter::new(output);
                serde_json::to_writer(&mut writer, doc)?;
                writer.flush()
            },
        )
    }
}

fn open_private_file(path: &Path) -> Result<Option<File>, String> {
    let f = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("can't read {}: {e}", path.display())),
    };
    let meta = f
        .metadata()
        .map_err(|e| format!("can't inspect {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} isn't a file", path.display()));
    }
    check_private(&meta, path)?;
    Ok(Some(f))
}

fn read_private_file(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let Some(f) = open_private_file(path)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    f.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("can't read {}: {e}", path.display()))?;
    if bytes.len() as u64 > max {
        return Err(format!("{} is oversized", path.display()));
    }
    Ok(Some(bytes))
}

fn write_atomic(path: &Path, bytes: &[u8], directory: &File) -> io::Result<()> {
    write_atomic_with(path, directory, |f| f.write_all(bytes))
}

fn write_atomic_with(
    path: &Path,
    directory: &File,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    write(&mut f)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    directory.sync_all()
}

fn process_scope() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    if fs::read_link("/proc/self")
        .ok()?
        .to_str()?
        .parse::<u32>()
        .ok()?
        != std::process::id()
    {
        return None; // This proc mount exposes a different PID namespace.
    }
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let ns = fs::metadata("/proc/self/ns/pid").ok()?;
    let scope = format!("{}:{}", boot.trim(), ns.ino());
    scope_parts(&scope)?;
    let machine = ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .into_iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .find(|s| valid_machine(s.trim()));
    Some(match machine {
        Some(machine) => format!("{}@{scope}", machine.trim()),
        None => scope,
    })
}

fn valid_machine(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()) && s.bytes().any(|b| b != b'0')
}

fn scope_parts(scope: &str) -> Option<(Option<&str>, &str, u64)> {
    let (machine, scope) = match scope.split_once('@') {
        Some((machine, scope)) if valid_machine(machine) => (Some(machine), scope),
        Some(_) => return None,
        None => (None, scope),
    };
    let (boot, namespace) = scope.split_once(':')?;
    if boot.len() != 36
        || !boot.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
        || !boot.bytes().any(|b| b.is_ascii_hexdigit() && b != b'0')
    {
        return None;
    }
    Some((
        machine,
        boot,
        namespace.parse::<u64>().ok().filter(|n| *n > 0)?,
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Same,
    PreviousBoot,
    Unverified,
}

fn compare_scopes(previous: Option<&str>, current: Option<&str>) -> Scope {
    let (Some((old_host, old_boot, old_ns)), Some((host, boot, ns))) = (
        previous.and_then(scope_parts),
        current.and_then(scope_parts),
    ) else {
        return Scope::Unverified;
    };
    if old_boot == boot
        && old_ns == ns
        && (old_host == host || old_host.is_none() || host.is_none())
    {
        Scope::Same
    } else if old_host.is_some() && old_host == host && old_boot != boot {
        Scope::PreviousBoot
    } else {
        Scope::Unverified
    }
}

fn valid_container_name(name: &str) -> bool {
    name.strip_prefix("metro-runner-").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
    })
}

/// Only signal an identity-bound process group. Linux 6.9 introduced
/// PIDFD_SIGNAL_PROCESS_GROUP. An old kernel, missing leader, unreadable
/// identity or mismatch leaves the record unresolved: none authorizes
/// signalling a numeric group ID.
fn kill_recorded_group(pid: i32, start_time: u64) -> bool {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    const PIDFD_SIGNAL_PROCESS_GROUP: libc::c_uint = 1 << 2;
    if pid <= 1 {
        return false;
    }
    // Anchor the proc lookup to a directory handle before opening the pidfd.
    // If that process vanishes before pidfd_open, stat through this handle
    // fails even if the same numeric PID now names a different process.
    let Ok(proc_dir) = File::open(format!("/proc/{pid}")) else {
        return false;
    };
    // SAFETY: pidfd_open takes a pid and flags; success returns an owned fd.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return false;
    }
    // SAFETY: fresh fd from pidfd_open.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    let Ok(stat) = fs::read_to_string(format!("/proc/self/fd/{}/stat", proc_dir.as_raw_fd()))
    else {
        return false;
    };
    if stat_start_time(&stat) != Some(start_time) {
        return false;
    }
    // SAFETY: the kernel resolves the group through this pidfd, not a
    // numeric PID lookup. EINVAL on an old kernel leaves the record intact.
    unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            PIDFD_SIGNAL_PROCESS_GROUP,
        ) == 0
    }
}

/// Try every recorded cleanup, leaving unresolved work in the same journal.
/// Docker must confirm absence; a transport or daemon failure proves nothing.
pub fn sweep(prev: StateDoc, docker_bin: Option<&str>, file: &StateFile) -> io::Result<StateDoc> {
    let scope = process_scope();
    sweep_in_scope(prev, docker_bin, scope.as_deref(), |doc| {
        file.write_doc(doc)
    })
}

fn sweep_in_scope(
    mut prev: StateDoc,
    docker_bin: Option<&str>,
    current: Option<&str>,
    persist: impl FnOnce(&StateDoc) -> io::Result<()>,
) -> io::Result<StateDoc> {
    let scope = compare_scopes(prev.process_scope.as_deref(), current);
    if let Some(docker) = docker_bin {
        let mut acquired = false;
        for t in &mut prev.tasks {
            if let Some(name) = &t.container
                && t.docker_id.is_none()
            {
                let c = ContainerRef {
                    docker_bin: docker.into(),
                    name: name.clone(),
                };
                t.docker_id = exec::discover_task_container(&c, &prev.instance, &t.id);
                acquired |= t.docker_id.is_some();
            }
        }
        // Never remove newly discovered IDs before the journal survives a
        // crash. Keep them there even when the following absence check fails.
        if acquired {
            persist(&prev)?;
        }
    }
    prev.tasks.retain(|t| {
        if t.container.is_none() {
            return match scope {
                Scope::PreviousBoot => false, // Only host processes are covered.
                Scope::Same => !kill_recorded_group(t.pid, t.start_time),
                Scope::Unverified => true,
            };
        }
        let (Some(docker), Some(id)) = (docker_bin, &t.docker_id) else {
            // No ID (even with a legacy create acknowledgement), or no
            // daemon configured to confirm absence.
            return true;
        };
        if !exec::remove_task_container(docker, id) {
            return true;
        }
        if scope == Scope::Same {
            kill_recorded_group(t.pid, t.start_time);
        }
        false
    });
    // Legacy instance-only records have no task ID to verify ownership
    // against. Preserve them without acting on any matching name or label.
    Ok(prev)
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
pub const FEATURES: Features = Features::CURRENT;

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
        t.take_report(&mut g, false).unwrap().0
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
        assert!(wait_for(|| t.running() == 0, 5));
        assert!(lock(&t.inner).tasks.values().all(|e| !e.end_acked));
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
    fn ended_tails_are_sent_until_a_legacy_receipt() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(500));
        start(&t, ws.path(), 30, "echo done");
        assert!(wait_for(|| ended(&t, 30).is_some(), 5));
        let id = wire::task_id(30);
        let receipt = serde_json::json!({"terminal_ids": [&id]});
        let (post, seen) = posting(vec![
            Exchange::answered(503, vec![]),
            Exchange::answered(200, b"{}".to_vec()),
            Exchange::answered(200, receipt.to_string().into_bytes()),
        ]);
        assert!(matches!(t.report_once(&post), Some(Err(_))));
        assert_eq!(t.report_once(&post), Some(Ok(())));
        assert_eq!(t.report_once(&post), Some(Ok(())));
        assert_eq!(t.report_once(&post), Some(Ok(())));
        let s = lock(&seen);
        assert_eq!(s[0].tasks[0].tail.as_deref(), Some("done\n"));
        assert_eq!(
            s[1].tasks[0].tail.as_deref(),
            Some("done\n"),
            "not acknowledged yet"
        );
        assert_eq!(s[2].tasks[0].tail.as_deref(), Some("done\n"), "bare 200");
        assert_eq!(s[3].tasks[0].tail, None, "confirmed by receipt");
        assert_eq!(s[3].tasks[0].state, ReportedState::Ended);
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
    fn saturated_legacy_reports_rotate_reads_and_tails_and_freeze_attempted_answers() {
        let t = table(Duration::from_millis(100));
        let mut raw = b"\xff\n\"\\\x1b[33mhello".repeat(8000);
        raw.truncate(100_000);
        let total = raw.len() as u64;
        let source = wire::task_id(1);
        let live = wire::task_id(2);
        let end = wire::task_id(3);
        let n = {
            let mut g = lock(&t.inner);
            for (n, bytes) in [(1, raw.as_slice()), (2, &[b'l'; 750]), (3, &[b't'; 750])] {
                let mut e = fake_running(n);
                let mut ring = Ring::new(wire::RING_BYTES);
                ring.push(bytes);
                e.ring = Arc::new(Mutex::new(ring));
                if n == 3 {
                    end_fake(&mut e);
                }
                g.insert(wire::task_id(n), e);
            }
            let bare: Vec<_> = g
                .tasks
                .iter()
                .map(|(id, e)| {
                    let bytes = lock(&e.ring).total();
                    match &e.end {
                        Some(end) => {
                            let mut task = ReportedTask::ended(
                                id,
                                &e.space_id,
                                e.started_at,
                                bytes,
                                String::new(),
                                end.ended,
                                end.ended_at,
                            );
                            task.tail = None;
                            task
                        }
                        None => ReportedTask::running(id, &e.space_id, e.started_at, bytes, None),
                    }
                })
                .collect();
            let size = TaskReport {
                instance: RI.into(),
                generation: 0,
                tasks: bare,
                reads: vec![],
            }
            .to_json()
            .len();
            let filler = ReportedTask::running(&wire::task_id(4), "s-1", 1, 4, None);
            let per_task = serde_json::to_vec(&filler).unwrap().len() + 1;
            let count = (wire::MAX_REPORT_BYTES - size - 1100) / per_task;
            for n in 4..(4 + count as u64) {
                let mut e = fake_running(n);
                e.acked_seq = Some(lock(&e.ring).seq());
                g.insert(wire::task_id(n), e);
            }
            g.tasks.len()
        };
        let orders = TaskOrders {
            reads: (1..=4)
                .map(|n| ReadOrder {
                    id: wire::read_id(n),
                    task_id: source.clone(),
                    offset: (n % 2 == 1).then_some(5),
                    max: wire::READ_MAX,
                })
                .collect(),
            ..TaskOrders::default()
        };
        t.apply(orders.clone(), vec![]);
        let first = std::cell::OnceCell::new();
        assert!(
            t.report_once(&|body| {
                let report = TaskReport::parse(body.as_bytes()).unwrap();
                assert_eq!(report.tasks.len(), n);
                assert_eq!(report.reads.len(), 4);
                first.set(report.reads).unwrap();
                Exchange::failed("may already have reached peer")
            })
            .unwrap()
            .is_err()
        );
        {
            let mut g = lock(&t.inner);
            for answer in first.get().unwrap() {
                assert!(g.reads[&answer.id].legacy_window.is_none());
                assert_eq!(g.reads[&answer.id].answer.as_ref(), Some(answer));
            }
            lock(&g.tasks[&source].ring).push(b"new bytes");
            g.remove(&wire::task_id(4)); // Different budget on the retry.
        }
        let mut seen = BTreeMap::new();
        let mut live_seen = false;
        let mut end_seen = false;
        for _ in 0..9 {
            let captured = std::cell::OnceCell::new();
            t.report_once(&|body| {
                let report = TaskReport::parse(body.as_bytes()).unwrap();
                let has_end = report
                    .tasks
                    .iter()
                    .any(|entry| entry.id == end && entry.tail.is_some());
                let reply = if has_end {
                    orders.to_json()
                } else {
                    // Receipts for a terminal tail not in this report must
                    // not be accepted even when reads consumed the budget.
                    let mut reply = serde_json::to_value(&orders).unwrap();
                    reply["terminal_ids"] = serde_json::json!([&end]);
                    reply.to_string()
                };
                captured.set(report).unwrap();
                Exchange::answered(200, reply.into_bytes())
            })
            .unwrap()
            .unwrap();
            let report = captured.into_inner().unwrap();
            assert_eq!(report.tasks.len(), n - 1);
            live_seen |= report.tasks.iter().any(|entry| {
                entry.id == live && entry.tail.as_deref() == Some(&"l".repeat(750)[..])
            });
            end_seen |= report.tasks.iter().any(|entry| {
                entry.id == end && entry.tail.as_deref() == Some(&"t".repeat(750)[..])
            });
            for answer in report.reads {
                let order = orders
                    .reads
                    .iter()
                    .find(|order| order.id == answer.id)
                    .unwrap();
                let from = answer.from.unwrap();
                let to = answer.to.unwrap();
                assert!((1..u64::from(order.max)).contains(&(to - from)));
                assert_eq!(from, order.offset.unwrap_or(total - u64::from(order.max)));
                assert!(to < from + u64::from(order.max));
                assert_eq!(
                    answer,
                    ReadAnswer::ok(order, from, &raw[from as usize..to as usize], total, 0)
                );
                assert!(
                    seen.insert(answer.id.clone(), answer).is_none(),
                    "an acknowledged ID was resent"
                );
            }
            let g = lock(&t.inner);
            assert!(
                !g.dirty,
                "neither deferral nor repeated IDs should request an immediate report"
            );
            assert!(!g.tasks[&end].end_acked);
            if seen.len() == 4 && live_seen && end_seen {
                break;
            }
        }
        assert_eq!(seen.len(), 4, "every read got a useful range");
        assert!(live_seen && end_seen, "both tail classes got a turn");
        for answer in first.into_inner().unwrap() {
            assert_eq!(seen[&answer.id], answer, "retry keeps the first answer");
        }
        let from = seen[&wire::read_id(2)].to.unwrap();
        let continuation = ReadOrder {
            id: wire::read_id(5),
            task_id: source,
            offset: Some(from),
            max: wire::READ_MAX,
        };
        lock(&t.inner).retain(|_, e| e.generation <= 3);
        t.apply(
            TaskOrders {
                reads: vec![continuation.clone()],
                ..TaskOrders::default()
            },
            vec![],
        );
        raw.extend_from_slice(b"new bytes");
        t.report_once(&|body| {
            let report = TaskReport::parse(body.as_bytes()).unwrap();
            assert_eq!(
                report.reads,
                &[ReadAnswer::ok(
                    &continuation,
                    from,
                    &raw[from as usize..],
                    raw.len() as u64,
                    0
                )]
            );
            Exchange::answered(200, b"{}".to_vec())
        })
        .unwrap()
        .unwrap();
    }

    #[test]
    fn too_many_tasks_are_refused_not_dropped() {
        let t = table(Duration::from_millis(500));
        {
            let mut g = lock(&t.inner);
            let mut n = 0u64;
            while t.fits_one_more(&g, &wire::task_id(u64::MAX), "s-1") {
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
                            start_time: 0,
                            container: None,
                            exited: false,
                            kill_at: None,
                            docker_stop_in_flight: false,
                            docker_id: None,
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
            let r = t.take_report(&mut g, false).unwrap().0;
            assert!(r.to_json().len() <= wire::MAX_REPORT_BYTES);
            assert_eq!(r.tasks.len() as u64, n);
            for e in g.tasks.values_mut() {
                end_fake(e);
                let end = e.end.as_mut().unwrap();
                end.ended = Ended {
                    code: Some(i64::from(i32::MIN)),
                    ..Ended::stopped(EndedReason::RunnerShutdown)
                };
                end.ended_at = wire::MAX_SAFE_INT as i64;
                lock(&e.ring).total = wire::MAX_SAFE_INT;
            }
            let report = t.take_report(&mut g, false).unwrap().0;
            assert_eq!(report.tasks.len() as u64, n);
            assert!(report.tasks.iter().all(ReportedTask::is_ended));
            assert!(report.to_json().len() <= wire::MAX_REPORT_BYTES);

            // This answer cannot coexist with the saturated bare list.
            let order = ReadOrder {
                id: wire::read_id(1),
                task_id: wire::task_id(1),
                offset: None,
                max: wire::READ_MAX,
            };
            g.reads.insert(
                order.id.clone(),
                PendingRead {
                    expires: Instant::now() + Duration::from_secs(10),
                    answer: Some(ReadAnswer::ok(
                        &order,
                        0,
                        &vec![0xff; wire::READ_MAX as usize],
                        u64::from(wire::READ_MAX),
                        0,
                    )),
                    legacy_window: None,
                },
            );
            let report = t.take_report(&mut g, false).unwrap().0;
            assert!(report.reads.is_empty());
            assert!(!g.dirty, "deferrals wait for the normal report cadence");
            g.reads.get_mut(&order.id).unwrap().expires = Instant::now();
            drop(g);
            let (post, _) = posting(vec![]);
            t.report_once(&post).unwrap().unwrap();
            let mut g = lock(&t.inner);
            assert!(g.reads.is_empty());
            // Keep the saturated fixture unacknowledged for start refusal.
            for e in g.tasks.values_mut() {
                e.end_acked = false;
            }
        }
        let ws = tempfile::tempdir().unwrap();
        let p =
            exec::prepare_task("true", ws.path(), &crate::config::Sandbox::None, "x", RI).unwrap();
        let e = t.start("s-1", &args(u64::MAX - 1, "true"), p).unwrap_err();
        assert_eq!(e, TOO_MANY_TASKS);
        lock(&t.inner).tasks.clear();
    }

    #[test]
    fn an_unreadable_start_time_refuses_the_start_and_kills_it() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let mut t = TaskTable::with_grace(RI.into(), Ok(None), Duration::from_millis(300));
        Arc::get_mut(&mut t).unwrap().start_time_of = |_| None;
        let cmd = "sleep 61.4321 & sleep 61.4321";
        let p = exec::prepare_task(cmd, ws.path(), &crate::config::Sandbox::None, "x", RI).unwrap();
        let e = t.start("s-1", &args(50, cmd), p).unwrap_err();
        assert!(e.contains("crash cleanup"), "{e}");
        assert_eq!(t.running(), 0);
        assert!(lock(&t.inner).tasks.is_empty());
        let mine = || {
            fs::read_dir("/proc")
                .unwrap()
                .filter_map(|d| d.ok())
                .any(|d| {
                    fs::read(d.path().join("cmdline"))
                        .is_ok_and(|c| String::from_utf8_lossy(&c).contains("61.4321"))
                })
        };
        assert!(
            wait_for(|| !mine(), 3),
            "the refused task's processes survived"
        );
    }

    #[test]
    fn making_room_drops_only_acknowledged_ends() {
        let t = table(Duration::from_millis(500));
        let fake = |n: u64, acked: bool| Entry {
            space_id: "s-1".into(),
            generation: n,
            started_at: 1,
            ring: Arc::new(Mutex::new(Ring::new(16))),
            proc: Proc {
                pid: 0,
                start_time: 0,
                container: None,
                exited: true,
                kill_at: None,
                docker_stop_in_flight: false,
                docker_id: None,
            },
            stop: None,
            forgotten: false,
            end: Some(End {
                ended: Ended::exited_code(0),
                ended_at: 2,
                at: Instant::now(),
            }),
            acked_seq: None,
            end_acked: acked,
        };
        let mut n = 0u64;
        {
            let mut g = lock(&t.inner);
            while t.fits_one_more(&g, &wire::task_id(u64::MAX), "s-1") {
                n += 1;
                g.tasks.insert(wire::task_id(n), fake(n, false));
            }
        }
        let ws = tempfile::tempdir().unwrap();
        let try_start = || {
            let p = exec::prepare_task("true", ws.path(), &crate::config::Sandbox::None, "x", RI)
                .unwrap();
            t.start("s-1", &args(u64::MAX - 1, "true"), p)
        };
        assert_eq!(
            try_start().unwrap_err(),
            TOO_MANY_TASKS,
            "unacknowledged ends are kept"
        );
        assert_eq!(lock(&t.inner).tasks.len() as u64, n);
        // Once the server acknowledged the first end, it may go.
        lock(&t.inner)
            .tasks
            .get_mut(&wire::task_id(1))
            .unwrap()
            .end_acked = true;
        let _spawning = crate::test_gate::spawning();
        assert!(try_start().is_ok());
        let g = lock(&t.inner);
        assert!(!g.tasks.contains_key(&wire::task_id(1)));
        assert!(g.tasks.contains_key(&wire::task_id(2)));
    }

    #[test]
    fn a_stop_finishes_without_its_thread() {
        // The SIGTERM is sent inline; the channel's tick sends SIGKILL.
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = table(Duration::from_millis(300));
        start(&t, ws.path(), 51, "trap '' TERM; sleep 60 & wait; wait");
        {
            let mut g = lock(&t.inner);
            assert!(
                t.begin_stop(&mut g, &wire::task_id(51), EndedReason::Requested)
                    .is_some()
            );
        }
        std::thread::sleep(Duration::from_millis(400));
        assert!(ended(&t, 51).is_none(), "TERM ignored, no thread killed it");
        assert!(t.wait_all_ended(Duration::from_secs(5)), "the tick did");
        assert_eq!(ended(&t, 51).unwrap().signal, Some(libc::SIGKILL));
    }

    fn cfg_for(token: &str, ws: &Path) -> Config {
        let w = ws.to_string_lossy().into_owned();
        let token = token.to_owned();
        Config::from_lookup(move |k| match k {
            "METRO_RUNNER_TOKEN" => Some(token.clone()),
            "METRO_WORKSPACE" => Some(w.clone()),
            _ => None,
        })
        .unwrap()
    }

    #[test]
    fn the_state_folder_is_never_where_agents_write() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(d.path()).unwrap();
        let h = home.to_string_lossy().into_owned();
        // A dedicated runner started in $HOME without METRO_WORKSPACE: the
        // Space root is $HOME, and so would ~/.local/state be.
        let dedicated = cfg_for("tok", &home);
        let e = open_state(&dedicated, |k| (k == "HOME").then(|| h.clone())).unwrap_err();
        assert!(e.contains("inside"), "{e}");
        assert!(!home.join(".local").exists(), "nothing was created there");
        // Through a symlink too.
        let other = tempfile::tempdir().unwrap();
        let link = other.path().join("link");
        std::os::unix::fs::symlink(&home, &link).unwrap();
        let l = link.join("state").to_string_lossy().into_owned();
        assert!(open_state(&dedicated, |k| (k == STATE_DIR_ENV).then(|| l.clone())).is_err());
        // Outside the workspace it opens.
        let outside = other.path().join("state").to_string_lossy().into_owned();
        assert!(
            open_state(&dedicated, |k| (k == STATE_DIR_ENV)
                .then(|| outside.clone()))
            .is_ok()
        );

        // A registered runner: the base is fine, `spaces/` isn't.
        let base = tempfile::tempdir().unwrap();
        let b = fs::canonicalize(base.path()).unwrap();
        fs::set_permissions(&b, fs::Permissions::from_mode(0o700)).unwrap();
        let reusable = cfg_for("metro_rt_v2_x", &b);
        let inside = b.join("spaces/x").to_string_lossy().into_owned();
        let e =
            open_state(&reusable, |k| (k == STATE_DIR_ENV).then(|| inside.clone())).unwrap_err();
        assert!(e.contains("spaces"), "{e}");
        let (_f, _) = open_state(&reusable, |_| None).unwrap();
        assert!(
            b.join(format!(
                "tasks-state-{}.lock",
                state_key(&reusable.server_url, &b)
            ))
            .exists()
        );

        // Shared folders and files are refused.
        let shared = tempfile::tempdir().unwrap();
        fs::set_permissions(shared.path(), fs::Permissions::from_mode(0o777)).unwrap();
        let e = StateFile::open(shared.path(), "k").unwrap_err();
        assert!(e.contains("writable by group or others"), "{e}");
        let private = tempfile::tempdir().unwrap();
        fs::set_permissions(private.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let lockf = private.path().join("tasks-state-k.lock");
        fs::write(&lockf, b"").unwrap();
        fs::set_permissions(&lockf, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(
            StateFile::open(private.path(), "k")
                .unwrap_err()
                .contains("writable")
        );
        fs::set_permissions(&lockf, fs::Permissions::from_mode(0o600)).unwrap();
        let json = private.path().join("tasks-state-k.json");
        fs::write(&json, b"{}").unwrap();
        fs::set_permissions(&json, fs::Permissions::from_mode(0o620)).unwrap();
        assert!(
            StateFile::open(private.path(), "k")
                .unwrap_err()
                .contains("writable")
        );
        fs::set_permissions(&json, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            StateFile::open(private.path(), "k")
                .unwrap_err()
                .contains("malformed")
        );
        assert_eq!(fs::read(&json).unwrap(), b"{}");
    }

    fn fake_running(n: u64) -> Entry {
        let ring = Arc::new(Mutex::new(Ring::new(64)));
        lock(&ring).push(b"out\n");
        Entry {
            space_id: "s-1".into(),
            generation: n,
            started_at: 1,
            ring,
            proc: Proc {
                pid: 0,
                start_time: 0,
                container: None,
                exited: false,
                kill_at: None,
                docker_stop_in_flight: false,
                docker_id: None,
            },
            stop: None,
            forgotten: false,
            end: None,
            acked_seq: None,
            end_acked: false,
        }
    }

    fn end_fake(e: &mut Entry) {
        e.proc.exited = true;
        e.end = Some(End {
            ended: Ended::exited_code(0),
            ended_at: 2,
            at: Instant::now(),
        });
    }

    #[test]
    fn an_ack_for_a_running_report_never_hides_the_final_tail() {
        let t = table(Duration::from_millis(300));
        let id = wire::task_id(60);
        let sent = {
            let mut g = lock(&t.inner);
            g.tasks.insert(id.clone(), fake_running(60));
            let (r, sent) = t.take_report(&mut g, false).unwrap();
            assert_eq!(r.tasks[0].tail.as_deref(), Some("out\n"));
            // While that report is in flight, the task ends.
            end_fake(g.tasks.get_mut(&id).unwrap());
            sent
        };
        // The running report's acknowledgement arrives.
        t.apply(TaskOrders::default(), sent);
        let mut g = lock(&t.inner);
        let (r, _) = t.take_report(&mut g, false).unwrap();
        assert_eq!(r.tasks[0].state, ReportedState::Ended);
        assert_eq!(
            r.tasks[0].tail.as_deref(),
            Some("out\n"),
            "the final tail is still sent"
        );
    }

    #[test]
    fn repeated_read_orders_do_not_requeue_a_pending_or_delivered_answer() {
        let t = table(Duration::from_millis(300));
        let order = ReadOrder {
            id: wire::read_id(1),
            task_id: wire::task_id(1),
            offset: None,
            max: 10,
        };
        let repeat = TaskOrders {
            reads: vec![order.clone()],
            ..TaskOrders::default()
        };
        t.apply(repeat.clone(), vec![]);
        t.apply(repeat.clone(), vec![]);
        let (post, seen) = posting(vec![orders(repeat)]);
        t.report_once(&post).unwrap().unwrap();
        t.report_once(&post).unwrap().unwrap();
        let reports = lock(&seen);
        assert_eq!(reports[0].reads.len(), 1);
        assert!(reports[1].reads.is_empty());
        assert!(lock(&t.inner).reads[&order.id].answer.is_none());
    }

    #[test]
    fn admission_uses_real_sizes() {
        let t = table(Duration::from_millis(300));
        let mut g = lock(&t.inner);
        // Real sizes: 1,500 running tasks still leave room (a worst case
        // counting every field at its maximum allowed far fewer).
        for n in 1..=1500 {
            g.tasks.insert(wire::task_id(n), fake_running(n));
        }
        assert!(t.fits_one_more(&g, &wire::task_id(u64::MAX), "s-1"));
        let mut n = 1500;
        while t.fits_one_more(&g, &wire::task_id(u64::MAX), "s-1") {
            for _ in 0..50 {
                n += 1;
                g.tasks.insert(wire::task_id(n), fake_running(n));
            }
        }
        assert!(!t.fits_one_more(&g, &wire::task_id(u64::MAX), "s-1"));
        // (Ended entries are listed until acknowledged and retained; room
        // comes from dropping acknowledged ends at the next start, see
        // `making_room_drops_only_acknowledged_ends`.)
        g.tasks.clear();
    }

    #[test]
    fn a_start_without_its_crash_record_is_refused() {
        let _spawning = crate::test_gate::spawning();
        let dir = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let (f, _) = StateFile::open(&state, "k9").unwrap();
        let t = TaskTable::with_grace(RI.into(), Ok(Some(f)), Duration::from_millis(300));
        // The state file can no longer be replaced.
        let json = state.join("tasks-state-k9.json");
        fs::create_dir(&json).unwrap();
        let cmd = "echo ran > executed; sleep 61.9876";
        let p = exec::prepare_task(cmd, ws.path(), &crate::config::Sandbox::None, "x", RI).unwrap();
        let e = t.start("s-1", &args(61, cmd), p).unwrap_err();
        assert!(e.contains("crash cleanup"), "{e}");
        assert!(lock(&t.inner).tasks.is_empty());
        let alive = || {
            fs::read_dir("/proc")
                .unwrap()
                .filter_map(|d| d.ok())
                .any(|d| {
                    fs::read(d.path().join("cmdline"))
                        .is_ok_and(|c| String::from_utf8_lossy(&c).contains("61.9876"))
                })
        };
        assert!(wait_for(|| !alive(), 3));
        assert!(!ws.path().join("executed").exists());
    }

    #[test]
    fn start_gate_requires_release_and_eof_never_executes() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let marker = ws.path().join("executed");
        let p = exec::prepare_task(
            "echo ran > executed",
            ws.path(),
            &crate::config::Sandbox::None,
            "unused",
            RI,
        )
        .unwrap();
        for release in [false, true] {
            let mut child = gated_command(&p.command).spawn().unwrap();
            let mut gate = child.stdin.take().unwrap();
            assert!(child.try_wait().unwrap().is_none());
            assert!(!marker.exists());
            if release {
                gate.write_all(b"go\n").unwrap();
            }
            drop(gate);
            assert_eq!(child.wait().unwrap().success(), release);
            assert_eq!(marker.exists(), release);
        }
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
        let state = t.state.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(sweep(wrong.clone(), None, state).unwrap(), wrong);
        std::thread::sleep(Duration::from_millis(100));
        assert!(alive(leader) && alive(grandchild));
        if !sweep(doc.clone(), None, state).unwrap().tasks.is_empty() {
            // Old kernels cannot signal a group by pidfd; do not fall back
            // to numeric signalling in recovery.
            assert!(alive(leader));
            t.stop(&wire::task_id(21), EndedReason::Requested);
        }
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
    fn docker_recovery_keeps_unresolved_records_over_restarts() {
        use std::os::unix::fs::PermissionsExt;
        let _exclusive = crate::test_gate::exclusive();
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let docker = dir.path().join("docker");
        let doc = StateDoc {
            version: STATE_VERSION,
            instance: RI.into(),
            process_scope: process_scope(),
            stale_instances: (10..35).map(wire::instance_id).collect(),
            tasks: vec![StateTask {
                id: wire::task_id(1),
                pid: i32::MAX,
                pgid: i32::MAX,
                start_time: 1,
                container: Some("metro-runner-1".into()),
                docker_created: true,
                docker_id: Some("a".repeat(64).try_into().unwrap()),
            }],
        };
        for healthy in [false, false, true] {
            fs::write(
                &docker,
                if healthy {
                    "#!/bin/sh\nexit 0\n"
                } else {
                    "#!/bin/sh\nexit 1\n"
                },
            )
            .unwrap();
            fs::set_permissions(&docker, fs::Permissions::from_mode(0o700)).unwrap();
            let (file, previous) = StateFile::open(dir.path(), "sweep").unwrap();
            let previous = previous.unwrap_or_else(|| {
                file.write_doc(&doc).unwrap();
                doc.clone()
            });
            assert_eq!(previous, doc);
            let remaining = sweep(previous, docker.to_str(), &file).unwrap();
            if healthy {
                assert!(remaining.tasks.is_empty());
                assert_eq!(remaining.stale_instances, doc.stale_instances);
            } else {
                assert_eq!(remaining, doc);
            }
            file.write_doc(&remaining).unwrap();
        }
    }

    #[test]
    fn docker_stop_waits_for_daemon_confirmation() {
        use std::os::unix::fs::PermissionsExt;
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let cli = ws.path().join("docker");
        let healthy = ws.path().join("healthy");
        let present = ws.path().join("present");
        let attempted = ws.path().join("attempted");
        fs::write(&present, "").unwrap();
        fs::write(&cli, format!(
            "#!/bin/sh\ncase \"$1\" in\n\
             create) printf '%064d\\n' 1;;\n\
             start) [ \"$3\" = \"$(printf '%064d' 1)\" ] || exit 2; while :; do sleep 1; done;;\n\
             stop) [ \"$4\" = \"$(printf '%064d' 1)\" ] || exit 2; : > '{attempted}'; [ -f '{healthy}' ];;\n\
             rm) [ \"$3\" = \"$(printf '%064d' 1)\" ] && [ -f '{healthy}' ] && rm -f '{present}';;\n\
             ps) [ -f '{healthy}' ] || exit 1; if [ -f '{present}' ]; then echo abcdefabcdef; fi;;\n\
             esac\n",
            attempted = attempted.display(), healthy = healthy.display(), present = present.display(),
        )).unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        let table = table(Duration::from_millis(100));
        let mut command = std::process::Command::new(&cli);
        command.arg("create");
        let id = wire::task_id(42);
        let result = table
            .start(
                "s-1",
                &args(42, "unused"),
                Prepared {
                    command,
                    container: Some(ContainerRef {
                        docker_bin: cli.to_string_lossy().into_owned(),
                        name: "metro-runner-1".into(),
                    }),
                },
            )
            .unwrap();
        assert_eq!(result.state, StartState::Running);
        table.stop(&id, EndedReason::Requested);
        assert!(wait_for(|| attempted.exists(), 5));
        {
            let g = lock(&table.inner);
            assert!(alive(g.tasks[&id].proc.pid));
        }
        assert!(ended(&table, 42).is_none());
        assert!(present.exists());
        fs::write(healthy, "").unwrap();
        assert!(table.wait_all_ended(Duration::from_secs(10)));
        assert!(!present.exists());
        assert_eq!(
            ended(&table, 42).unwrap().reason,
            Some(EndedReason::Requested)
        );
    }

    #[test]
    fn docker_recovery_persists_legacy_id_before_removing_and_retries_confirmation_by_id() {
        use std::os::unix::fs::PermissionsExt;
        let _exclusive = crate::test_gate::exclusive();
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let cli = dir.path().join("docker");
        let tid = wire::task_id(48);
        let cid = "a".repeat(64);
        let replacement = "b".repeat(64);
        let (file, _) = StateFile::open(dir.path(), "legacy").unwrap();
        let journal = file.path().to_owned();
        file.write(
            RI,
            vec![StateTask {
                id: tid.clone(),
                pid: i32::MAX,
                pgid: i32::MAX,
                start_time: 1,
                container: Some("metro-runner-5".into()),
                docker_created: true,
                docker_id: None,
            }],
        )
        .unwrap();
        fs::write(&cli, format!(
            "#!/bin/sh\ncd '{}'\ncase \"$1\" in\n\
             inspect) if [ -f owned ]; then echo '{cid} /metro-runner-5 {RI} {tid}'; \
                  elif [ -f replacement ]; then echo '{replacement} /metro-runner-5 {RI} tk-00000000000000ff'; \
                  else exit 1; fi;;\n\
             ps) [ \"$4\" = 'id={cid}' ] || {{ : > wrong_target; exit 2; }}; \
                  [ ! -f blind ] || exit 1; if [ -f owned ]; then echo '{cid}'; fi;;\n\
             rm) [ \"$3\" = '{cid}' ] || {{ : > wrong_target; exit 2; }}; \
                  grep -Fq '{cid}' '{}' || {{ : > unjournalled; exit 2; }}; \
                  rm -f owned; : > replacement; : > blind; : > removed;;\n\
             esac\n",
            dir.path().display(), journal.display(),
        )).unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        let touch = |n| fs::write(dir.path().join(n), "").unwrap();
        let original = file.read().unwrap().unwrap();
        // A legacy acknowledgement cannot authorize deletion by name.
        touch("replacement");
        assert_eq!(
            sweep(original.clone(), cli.to_str(), &file).unwrap(),
            original
        );
        assert!(!dir.path().join("removed").exists());
        assert!(dir.path().join("replacement").exists());
        fs::remove_file(dir.path().join("replacement")).unwrap();
        touch("owned");
        // The daemon returns the right ID, but the journal cannot commit.
        let obstruction = journal.with_extension("json.tmp");
        fs::create_dir(&obstruction).unwrap();
        assert!(sweep(original.clone(), cli.to_str(), &file).is_err());
        assert_eq!(file.read().unwrap().unwrap(), original);
        assert!(dir.path().join("owned").exists());
        assert!(!dir.path().join("removed").exists());
        fs::remove_dir(obstruction).unwrap();

        // The verified ID is present on disk before rm. The daemon removes
        // it, then the first post-rm listing fails and a replacement exists.
        let unresolved = sweep(original, cli.to_str(), &file).unwrap();
        assert!(dir.path().join("removed").exists());
        assert!(dir.path().join("blind").exists());
        assert!(!dir.path().join("owned").exists());
        assert_eq!(
            unresolved.tasks[0].docker_id.as_ref().unwrap().as_str(),
            cid
        );
        assert_eq!(file.read().unwrap().unwrap(), unresolved);
        drop(file); // Interrupt before committing the sweep result.

        fs::remove_file(dir.path().join("blind")).unwrap();
        let (file, recovered) = StateFile::open(dir.path(), "legacy").unwrap();
        let recovered = sweep(recovered.unwrap(), cli.to_str(), &file).unwrap();
        assert!(recovered.tasks.is_empty());
        assert!(dir.path().join("replacement").exists());
        assert!(!dir.path().join("wrong_target").exists());
        assert!(!dir.path().join("unjournalled").exists());
    }

    #[test]
    fn docker_create_id_write_failure_releases_neither_start_nor_remove() {
        use std::os::unix::fs::PermissionsExt;
        let _exclusive = crate::test_gate::exclusive();
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let (file, _) = StateFile::open(dir.path(), "live-write").unwrap();
        let journal = file.path().to_owned();
        let t = TaskTable::with_grace(RI.into(), Ok(Some(file)), Duration::from_millis(100));
        let cli = dir.path().join("docker");
        let tid = wire::task_id(49);
        let cid = "d".repeat(64);
        fs::write(&cli, format!(
            "#!/bin/sh\ncd '{}'\ncase \"$1\" in\n\
             create) for i in $(seq 1 100); do if [ -f release ]; then : > owned; echo '{cid}'; exit 0; fi; sleep .1; done; exit 1;;\n\
             start) : > started;;\n\
             inspect) : > inspected; [ -f owned ] || exit 1; echo '{cid} /metro-runner-6 {RI} {tid}';;\n\
             rm) [ \"$3\" = '{cid}' ] && grep -Fq '{cid}' '{}' || {{ : > unjournalled; exit 2; }}; rm -f owned; : > removed;;\n\
             ps) if [ -f owned ]; then echo '{cid}'; fi;;\n\
             esac\n",
            dir.path().display(), journal.display(),
        )).unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = std::process::Command::new(&cli);
        command.arg("create");
        let r = t
            .start(
                "s-1",
                &args(49, "unused"),
                Prepared {
                    command,
                    container: Some(ContainerRef {
                        docker_bin: cli.to_string_lossy().into_owned(),
                        name: "metro-runner-6".into(),
                    }),
                },
            )
            .unwrap();
        assert_eq!(r.state, StartState::Running);
        let obstruction = journal.with_extension("json.tmp");
        fs::create_dir(&obstruction).unwrap();
        fs::write(dir.path().join("release"), "").unwrap();
        assert!(wait_for(|| dir.path().join("inspected").exists(), 5));
        let doc: StateDoc = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        assert!(doc.tasks[0].docker_id.is_none());
        assert!(dir.path().join("owned").exists());
        assert!(!dir.path().join("removed").exists());
        assert!(!dir.path().join("started").exists());
        fs::remove_dir(obstruction).unwrap();
        assert!(t.wait_all_ended(Duration::from_secs(8)));
        assert!(dir.path().join("removed").exists());
        assert!(!dir.path().join("unjournalled").exists());
        assert!(!dir.path().join("started").exists());
    }

    #[test]
    fn docker_stop_during_delayed_create_never_releases_start() {
        use std::os::unix::fs::PermissionsExt;
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let (file, _) = StateFile::open(state.path(), "late").unwrap();
        let journal = file.path().to_owned();
        let table = TaskTable::with_grace(RI.into(), Ok(Some(file)), Duration::from_millis(100));
        let cli = ws.path().join("docker");
        fs::write(
            &cli,
            format!(
                "#!/bin/sh\ncd '{}'\ncase \"$1\" in\n\
             create) : > pending; for i in $(seq 1 100); do \
                 if [ -f release ]; then : > present; printf '%064d\\n' 2; exit 0; fi; sleep .1; done; exit 1;;\n\
             start) : > started;;\n\
             stop) : > stopped;;\n\
             rm) : > removed; [ -e present ] && rm present;;\n\
             ps) if [ -e present ]; then echo abcdefabcdef; fi;;\n\
             esac\n",
                ws.path().display(),
            ),
        )
        .unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = std::process::Command::new(&cli);
        command.arg("create");
        let result = table
            .start(
                "s-1",
                &args(43, "unused"),
                Prepared {
                    command,
                    container: Some(ContainerRef {
                        docker_bin: cli.to_string_lossy().into_owned(),
                        name: "metro-runner-2".into(),
                    }),
                },
            )
            .unwrap();
        assert_eq!(result.state, StartState::Running);
        let doc: StateDoc = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        assert!(ws.path().join("pending").exists());
        assert!(doc.tasks[0].docker_id.is_none());
        table.stop(&result.task_id, EndedReason::Requested);
        assert!(!table.wait_all_ended(Duration::from_millis(200)));
        assert!(!ws.path().join("removed").exists());
        assert!(!ws.path().join("stopped").exists());
        fs::write(ws.path().join("release"), "").unwrap();
        assert!(table.wait_all_ended(Duration::from_secs(10)));
        assert!(ws.path().join("removed").exists());
        assert!(!ws.path().join("present").exists());
        assert!(!ws.path().join("started").exists());
        assert_eq!(
            ended(&table, 43).unwrap().reason,
            Some(EndedReason::Requested)
        );
    }

    #[test]
    fn crash_recovery_keeps_pending_create_until_the_daemon_witnesses_it() {
        use std::os::unix::fs::PermissionsExt;
        let _exclusive = crate::test_gate::exclusive();
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let cli = dir.path().join("docker");
        fs::write(
            &cli,
            format!(
                "#!/bin/sh\ncd '{}'\ncase \"$1\" in\n\
             rm) rm -f present;;\n\
             inspect) [ -e present ] || exit 1; echo '{} /metro-runner-3 {} {}';;\n\
             ps) if [ -e present ]; then echo abcdefabcdef; fi;;\n\
             start) : > started;;\n\
             esac\n",
                dir.path().display(),
                "a".repeat(64),
                RI,
                wire::task_id(44),
            ),
        )
        .unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        // The original process and its create client are already gone, but
        // the fake daemon has a create request that hasn't committed yet.
        {
            let (file, _) = StateFile::open(dir.path(), "crash").unwrap();
            file.write(
                RI,
                vec![StateTask {
                    id: wire::task_id(44),
                    pid: i32::MAX,
                    pgid: i32::MAX,
                    start_time: 1,
                    container: Some("metro-runner-3".into()),
                    docker_created: false,
                    docker_id: None,
                }],
            )
            .unwrap();
        }
        for late in [false, false, true] {
            if late {
                fs::write(dir.path().join("present"), "").unwrap();
            }
            let (file, doc) = StateFile::open(dir.path(), "crash").unwrap();
            let doc = doc.unwrap();
            let recovered = sweep(doc.clone(), cli.to_str(), &file).unwrap();
            if late {
                assert!(recovered.tasks.is_empty());
                assert!(!dir.path().join("present").exists());
                assert!(!dir.path().join("started").exists());
            } else {
                assert_eq!(recovered, doc);
            }
            file.write_doc(&recovered).unwrap();
        }
    }

    #[test]
    fn live_cleanup_does_not_count_empty_successful_rm_as_create_evidence() {
        use std::os::unix::fs::PermissionsExt;
        let _exclusive = crate::test_gate::exclusive();
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let (file, _) = StateFile::open(dir.path(), "pending-live").unwrap();
        let journal = file.path().to_owned();
        let t = TaskTable::with_grace(RI.into(), Ok(Some(file)), Duration::from_millis(100));
        let cli = dir.path().join("docker");
        let tid = wire::task_id(47);
        fs::write(
            &cli,
            format!(
                "#!/bin/sh\ncd '{}'\ncase \"$1\" in\n\
             create) exit 1;;\n\
             start) : > started;;\n\
             inspect) : > inspected; [ -e present ] || exit 1; echo '{} /metro-runner-4 {} {}';;\n\
             rm) : > removed; rm -f present;;\n\
             ps) if [ -e present ]; then echo abcdefabcdef; fi;;\n\
             esac\n",
                dir.path().display(),
                "b".repeat(64),
                RI,
                tid,
            ),
        )
        .unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = std::process::Command::new(&cli);
        command.arg("create");
        let r = t
            .start(
                "s-1",
                &args(47, "unused"),
                Prepared {
                    command,
                    container: Some(ContainerRef {
                        docker_bin: cli.to_string_lossy().into_owned(),
                        name: "metro-runner-4".into(),
                    }),
                },
            )
            .unwrap();
        assert_eq!(r.state, StartState::Running);
        t.stop(&tid, EndedReason::Requested);
        assert!(wait_for(|| dir.path().join("inspected").exists(), 3));
        assert!(ended(&t, 47).is_none());
        assert!(!dir.path().join("removed").exists());
        let doc: StateDoc = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        assert!(doc.tasks[0].docker_id.is_none());
        fs::write(dir.path().join("present"), "").unwrap();
        assert!(t.wait_all_ended(Duration::from_secs(8)));
        assert!(dir.path().join("removed").exists());
        assert!(!dir.path().join("present").exists());
        assert!(!dir.path().join("started").exists());
        assert_eq!(ended(&t, 47).unwrap().reason, Some(EndedReason::Requested));
    }

    #[test]
    fn only_verified_previous_boot_clears_host_records_without_signalling() {
        let host = "22".repeat(16);
        let old = "11111111-1111-1111-1111-111111111111";
        let now = "33333333-3333-3333-3333-333333333333";
        let doc = StateDoc {
            version: STATE_VERSION,
            instance: RI.into(),
            process_scope: Some(format!("{host}@{old}:10")),
            stale_instances: vec![],
            tasks: vec![StateTask {
                id: wire::task_id(45),
                pid: i32::MAX,
                pgid: i32::MAX,
                start_time: 1,
                container: None,
                docker_created: false,
                docker_id: None,
            }],
        };
        let other_boot = format!("{host}@{now}:20");
        assert!(
            sweep_in_scope(doc.clone(), None, Some(&other_boot), |_| unreachable!())
                .unwrap()
                .tasks
                .is_empty()
        );
        for ambiguous in [
            format!("{host}@{old}:20"),
            format!("{now}:20"),
            "corrupt".into(),
        ] {
            assert_eq!(
                sweep_in_scope(doc.clone(), None, Some(&ambiguous), |_| unreachable!()).unwrap(),
                doc
            );
        }
        assert_eq!(
            sweep_in_scope(doc.clone(), None, None, |_| unreachable!()).unwrap(),
            doc
        );
    }

    #[test]
    fn a_late_reader_cannot_change_the_first_terminal_snapshot() {
        use std::os::unix::net::UnixStream;
        let t = table(Duration::from_millis(100));
        let id = wire::task_id(46);
        let entry = fake_running(46);
        let ring = entry.ring.clone();
        lock(&ring).open = 1;
        lock(&t.inner).tasks.insert(id.clone(), entry);
        let (reader, mut writer) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::channel();
        spawn_reader(rx, ring.clone(), t.clone()).unwrap();
        tx.send(ReaderInput {
            pipe: Box::new(reader),
            docker_gate: None,
        })
        .ok()
        .unwrap();
        t.finish_task(&id, Some(ExitStatus::from_raw(0)), &ring);
        let (post, seen) = posting(vec![]);
        t.report_once(&post).unwrap().unwrap();
        assert_eq!(lock(&seen)[0].tasks[0].tail.as_deref(), Some("out\n"));
        assert_eq!(lock(&ring).open, 1, "the reader has not finished yet");
        writer.write_all(b"late\n").unwrap();
        drop(writer);
        assert!(wait_for(|| lock(&ring).open == 0, 3));
        assert_eq!(lock(&ring).tail(), "out\n");
        t.report_once(&post).unwrap().unwrap();
        let reports = lock(&seen);
        assert_eq!(
            reports[0].tasks[0].output_bytes,
            reports[1].tasks[0].output_bytes
        );
        assert_eq!(reports[1].tasks[0].tail.as_deref(), Some("out\n"));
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
