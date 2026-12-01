//! Background tasks for this computer's built-in runner (design:
//! `docs/design/background-tasks.md`, §3.2 to §3.5 and §3.7).
//!
//! - **Start** is the only job (`workspace.task_start`): the command runs
//!   through the same shell, cleared environment and folder rules as
//!   `workspace.shell` (`shell::platform`), in its own process group
//!   (Windows: a job object), and the job answers within
//!   [`wire::START_WAIT`]. The process then belongs to the [`TaskHost`], not
//!   to the job.
//! - **The table** ([`TaskHost`]) belongs to the runner record (server,
//!   account, runner id) for as long as the app runs. Reconnecting the same
//!   runner gives it the new token ([`TaskHost::pause`],
//!   [`TaskHost::resume`]); its tasks carry on. A new registration, Delete,
//!   sign-out, a server or account switch and app exit stop every task
//!   ([`TaskHost::shutdown`], reason `runner_shutdown`) and send one last
//!   report.
//! - **Output**: merged stdout and stderr in arrival order, at most
//!   [`wire::RING_BYTES`] per task with absolute offsets, read continuously
//!   so a chatty process never blocks. There is no limit on how many tasks
//!   run (owner decision); memory is bounded per task.
//! - **The task channel** (`POST /v1/runner/tasks`) is a separate async
//!   task, independent of the claim loop: one empty report when the table
//!   starts, at once on every state change, and every
//!   [`wire::REPORT_EVERY`] while it holds any task. Every exchange goes
//!   through [`wire::Supervision`]: `400`, `401`, `404`, `405`, `413` and
//!   `422` stop every task and stop reporting (fail closed); other statuses
//!   and transport failures are retried and never stop anything. There is
//!   no lease (owner decision): tasks keep running while the server can't
//!   be reached, and a Stop or a refusal takes effect at the next answer.
//! - **Crash cleanup** (Unix): `tasks-state.json` (mode 600) in the runner's
//!   identity folder records each running task's process group, pid and
//!   start time. When the next table starts there, it kills a recorded group
//!   only if that pid still runs with the same start time, so a reused pid
//!   is never signalled. On Windows the job object ends a task when the app
//!   dies.
//! - **Platform**: [`host_platform`] is what the claim presence reports
//!   (`platform`, with `features: ["tasks_v1"]`).

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fs::File;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use metro_runner_ext::tasks::{
    self as wire, Ended, EndedReason, Platform, ReadAnswer, ReadOrder, ReportOutcome,
    ReportedState, ReportedTask, Sandbox, StartArgs, StartResult, StartState, TaskOrders,
    TaskReport,
};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{Notify, watch};

use super::hosted::Hosted;
use super::shell::platform;
use crate::Secret;

/// How long output is still read after the process group was killed.
const DRAIN: Duration = Duration::from_secs(2);
/// How long a shutdown waits for its tasks to end.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(8);
/// How long a shutdown's last report may take.
const LAST_REPORT_WAIT: Duration = Duration::from_secs(5);
/// The crash state file in the runner's identity folder.
pub const STATE_FILE: &str = "tasks-state.json";
const STATE_TMP: &str = "tasks-state.json.tmp";
const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;

const SHUTTING_DOWN: &str = "this computer's runner is stopping, so it starts no new tasks";
const REFUSED: &str = "the Metro server no longer accepts this computer's runner for background \
     tasks, so it starts no new ones (its tasks were stopped)";
const CANT_REPORT: &str = "this runner can't report more running tasks";
const DUPLICATE: &str = "this computer's runner already holds a task with this id";

// ---------------------------------------------------------------------------
// Platform
// ---------------------------------------------------------------------------

/// This computer as the claim presence describes it (`sandbox: none`; the
/// built-in runner never uses Docker). Read once.
pub fn host_platform() -> &'static Platform {
    static P: OnceLock<Platform> = OnceLock::new();
    P.get_or_init(|| Platform::this_host(os_version().as_deref(), Sandbox::None))
}

/// `PRETTY_NAME` of an `os-release` file, without quotes.
pub fn pretty_name(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("PRETTY_NAME="))
        .next_back()
        .map(|v| {
            v.trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .replace('\\', "")
        })
        .filter(|v| !v.trim().is_empty())
}

#[cfg(target_os = "linux")]
fn os_version() -> Option<String> {
    ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|p| {
            std::fs::read_to_string(p)
                .ok()
                .and_then(|s| pretty_name(&s))
        })
        .or_else(uname_release)
}

/// `kern.osproductversion` (such as `14.5`), else the kernel release.
#[cfg(target_os = "macos")]
fn os_version() -> Option<String> {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    // SAFETY: a NUL-terminated name, a buffer and its length.
    let r = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if r != 0 {
        return uname_release();
    }
    let raw = &buf[..len.min(buf.len())];
    let raw = raw.split(|b| *b == 0).next().unwrap_or_default();
    Some(String::from_utf8_lossy(raw).into_owned()).filter(|s| !s.trim().is_empty())
}

/// `major.minor.build` from `RtlGetVersion` (which, unlike
/// `GetVersionEx`, isn't capped by the app's manifest).
#[cfg(windows)]
fn os_version() -> Option<String> {
    #[repr(C)]
    struct OsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
    }
    // SAFETY: a zeroed plain struct with its size set, as the API requires.
    let mut info: OsVersionInfoW = unsafe { std::mem::zeroed() };
    info.size = std::mem::size_of::<OsVersionInfoW>() as u32;
    // SAFETY: a valid pointer to the struct above.
    if unsafe { RtlGetVersion(&mut info) } != 0 {
        return None;
    }
    Some(format!("{}.{}.{}", info.major, info.minor, info.build))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn os_version() -> Option<String> {
    None
}

#[cfg(unix)]
fn uname_release() -> Option<String> {
    // SAFETY: a zeroed utsname filled by uname; release is NUL-terminated.
    unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut u) != 0 {
            return None;
        }
        Some(
            std::ffi::CStr::from_ptr(u.release.as_ptr())
                .to_string_lossy()
                .into_owned(),
        )
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(1)
        .max(1)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Output ring
// ---------------------------------------------------------------------------

/// Raw merged output: the last [`wire::RING_BYTES`] bytes of `total` written.
#[derive(Default)]
struct Ring {
    buf: VecDeque<u8>,
    total: u64,
    /// Bumped on every write: the tail changed.
    version: u64,
}

impl Ring {
    fn push(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.total += data.len() as u64;
        self.version += 1;
        let data = &data[data.len().saturating_sub(wire::RING_BYTES)..];
        let over = (self.buf.len() + data.len()).saturating_sub(wire::RING_BYTES);
        self.buf.drain(..over);
        self.buf.extend(data);
    }

    fn dropped(&self) -> u64 {
        self.total - self.buf.len() as u64
    }

    fn bytes(&self, from: u64, to: u64) -> Vec<u8> {
        let d = self.dropped();
        let (a, b) = ((from - d) as usize, (to - d) as usize);
        self.buf.range(a..b).copied().collect()
    }

    fn tail(&self) -> String {
        let n = self.buf.len().min(wire::TAIL_BYTES);
        let raw: Vec<u8> = self.buf.range(self.buf.len() - n..).copied().collect();
        wire::tail_from_raw(&raw)
    }

    fn answer(&self, order: &ReadOrder) -> ReadAnswer {
        let (total, dropped) = (self.total, self.dropped());
        let (from, to) = order.range(total, dropped);
        ReadAnswer::ok(order, from, &self.bytes(from, to), total, dropped)
    }
}

async fn drain_into<R: AsyncRead + Unpin>(mut r: R, ring: Arc<Mutex<Ring>>) {
    let mut buf = [0u8; 8192];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => lock(&ring).push(&buf[..n]),
        }
    }
}

// ---------------------------------------------------------------------------
// Crash state file (Unix)
// ---------------------------------------------------------------------------

/// Opens the runner's identity folder (`create`: make it if missing).
pub type OpenDir = Arc<dyn Fn(bool) -> std::io::Result<File> + Send + Sync>;

/// Where a table keeps its crash state file, and the lock that guards the
/// runner's private folder.
#[derive(Clone)]
pub struct StateFile {
    pub open: OpenDir,
    pub store_lock: Arc<Mutex<()>>,
}

/// A running task's process group as recorded for crash cleanup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcRecord {
    pid: i64,
    pgid: i64,
    start_time: u64,
}

/// Every table's running tasks, by instance: `{"v": 2, "instances": {"ri-…":
/// [{"id", "pid", "pgid", "start_time"}]}}`. A table only ever replaces its
/// own entry, so a table still stopping its tasks (an earlier registration)
/// and the next one share the file safely.
type StateMap = BTreeMap<String, Vec<(String, ProcRecord)>>;

/// Instances whose table is alive in this process: never swept.
static LIVE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn records(list: &Value) -> Vec<(String, ProcRecord)> {
    list.as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|t| {
            let n = |k: &str| t.get(k).and_then(Value::as_i64);
            Some((
                t.get("id")?.as_str()?.to_owned(),
                ProcRecord {
                    pid: n("pid")?,
                    pgid: n("pgid")?,
                    start_time: t.get("start_time")?.as_u64()?,
                },
            ))
        })
        .collect()
}

impl StateFile {
    /// The file as stored (an unreadable one counts as empty). Call with
    /// `store_lock` held.
    fn load(dir: &File) -> StateMap {
        let Ok(Some(Some(bytes))) = super::store::read_capped(dir, STATE_FILE, MAX_STATE_BYTES)
        else {
            return StateMap::new();
        };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
            return StateMap::new();
        };
        if let Some(m) = v.get("instances").and_then(Value::as_object) {
            return m.iter().map(|(k, l)| (k.clone(), records(l))).collect();
        }
        // The first layout: one instance.
        match v.get("instance").and_then(Value::as_str) {
            Some(i) => StateMap::from([(i.to_owned(), records(&v["tasks"]))]),
            None => StateMap::new(),
        }
    }

    /// Call with `store_lock` held.
    fn store(dir: &File, map: &StateMap) {
        let instances: serde_json::Map<String, Value> = map
            .iter()
            .map(|(i, entries)| {
                let list: Vec<Value> = entries
                    .iter()
                    .map(|(id, p)| {
                        json!({"id": id, "pid": p.pid, "pgid": p.pgid, "start_time": p.start_time})
                    })
                    .collect();
                (i.clone(), Value::from(list))
            })
            .collect();
        let data =
            serde_json::to_vec(&json!({"v": 2, "instances": instances})).expect("serializable");
        if super::store::write_atomic(dir, STATE_FILE, STATE_TMP, &data).is_err() {
            eprintln!("metro-desktop: couldn't save the background tasks' state file");
        }
    }

    /// Replace `instance`'s entry with what `entries` returns, which is
    /// called with `store_lock` held, so a later snapshot is always written
    /// after an earlier one (never overwritten by it). Blocking.
    fn update(&self, instance: &str, entries: impl FnOnce() -> Vec<(String, ProcRecord)>) {
        let _g = lock(&self.store_lock);
        let entries = entries();
        let Ok(dir) = (self.open)(true) else { return };
        let mut map = Self::load(&dir);
        let before = map.get(instance).cloned();
        if entries.is_empty() {
            map.remove(instance);
        } else {
            map.insert(instance.to_owned(), entries.clone());
        }
        if before != map.get(instance).cloned() {
            Self::store(&dir, &map);
        }
    }

    #[cfg(test)]
    fn read(&self) -> StateMap {
        let _g = lock(&self.store_lock);
        (self.open)(false)
            .map(|d| Self::load(&d))
            .unwrap_or_default()
    }

    /// Kill what tables no longer alive in this process left running (the
    /// app crashed or was killed) and drop their entries. Blocking.
    fn sweep(&self) -> usize {
        let _g = lock(&self.store_lock);
        let Ok(dir) = (self.open)(false) else {
            return 0;
        };
        let mut map = Self::load(&dir);
        let live = lock(&LIVE).clone();
        let dead: Vec<String> = map.keys().filter(|i| !live.contains(*i)).cloned().collect();
        if dead.is_empty() {
            return 0;
        }
        let mut killed = 0;
        for i in dead {
            for (_, p) in map.remove(&i).unwrap_or_default() {
                killed += usize::from(kill_if_same(&p));
            }
        }
        Self::store(&dir, &map);
        killed
    }
}

/// `(process group, start time)` of a live process, for crash cleanup.
#[cfg(target_os = "linux")]
fn proc_identity(pid: i64) -> Option<(i64, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Fields after the command name (which may hold spaces and parens):
    // state (3), ppid (4), pgrp (5), ..., starttime (22).
    let rest = &stat[stat.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    Some((f.get(2)?.parse().ok()?, f.get(19)?.parse().ok()?))
}

#[cfg(target_os = "macos")]
fn proc_identity(pid: i64) -> Option<(i64, u64)> {
    let pid = libc::c_int::try_from(pid).ok()?;
    // SAFETY: a zeroed plain struct and its exact size.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: as above; the call writes at most `size` bytes.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    Some((
        i64::from(info.pbi_pgid),
        info.pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(info.pbi_start_tvusec),
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn proc_identity(_pid: i64) -> Option<(i64, u64)> {
    None
}

/// Kill the recorded group only if its leader still runs with the same
/// start time and group (a reused pid is never signalled).
fn kill_if_same(p: &ProcRecord) -> bool {
    #[cfg(unix)]
    {
        if p.pid <= 1 || p.pgid <= 1 || proc_identity(p.pid) != Some((p.pgid, p.start_time)) {
            return false;
        }
        let Ok(pg) = libc::pid_t::try_from(p.pgid) else {
            return false;
        };
        // SAFETY: signals a process group verified just above.
        unsafe { libc::kill(-pg, libc::SIGKILL) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        false
    }
}

#[cfg(unix)]
fn proc_record(tree: &platform::Tree) -> Option<ProcRecord> {
    let pg = i64::from(tree.group()?);
    let (pgid, start_time) = proc_identity(pg)?;
    (pgid == pg).then_some(ProcRecord {
        pid: pg,
        pgid,
        start_time,
    })
}

#[cfg(not(unix))]
fn proc_record(_tree: &platform::Tree) -> Option<ProcRecord> {
    None
}

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

struct TaskEnd {
    ended: Ended,
    at: i64,
    since: Instant,
}

struct Task {
    space_id: String,
    started_at: i64,
    out: Arc<Mutex<Ring>>,
    /// The tail version the server acknowledged.
    acked: Option<u64>,
    end: Option<TaskEnd>,
    stop: watch::Sender<Option<EndedReason>>,
    done: watch::Receiver<bool>,
    forget_on_end: bool,
    proc: Option<ProcRecord>,
}

#[derive(Default)]
struct Table {
    generation: u64,
    tasks: BTreeMap<String, Task>,
    /// Read answers for the next report.
    answers: Vec<ReadAnswer>,
    /// Why new starts are refused, if they are.
    refuse: Option<&'static str>,
}

/// `(base, per entry)`: the most a report with no tasks, and each bare task
/// entry, can take.
fn report_bounds() -> (usize, usize) {
    static B: OnceLock<(usize, usize)> = OnceLock::new();
    *B.get_or_init(|| {
        let max = wire::MAX_SAFE_INT;
        let base = TaskReport {
            instance: wire::instance_id(u64::MAX),
            generation: max,
            tasks: Vec::new(),
            reads: Vec::new(),
        };
        let entry = ReportedTask {
            id: wire::task_id(u64::MAX),
            space_id: "s".repeat(wire::MAX_SPACE_ID),
            state: ReportedState::Ended,
            started_at: max as i64,
            output_bytes: max,
            tail: None,
            ended: Some(Ended {
                how: wire::EndedHow::Stopped,
                code: Some(i64::from(i32::MIN)),
                signal: None,
                reason: Some(EndedReason::RunnerShutdown),
            }),
            ended_at: Some(max as i64),
        };
        (
            base.to_json().len(),
            serde_json::to_string(&entry).expect("json").len() + 1,
        )
    })
}

/// Whether a report listing `n` tasks always fits [`wire::MAX_REPORT_BYTES`]
/// without tails and read answers.
fn fits(n: usize) -> bool {
    let (base, entry) = report_bounds();
    base + n.saturating_mul(entry) <= wire::MAX_REPORT_BYTES
}

fn admit(t: &Table, id: &str) -> Result<(), String> {
    if let Some(why) = t.refuse {
        return Err(why.into());
    }
    if t.tasks.contains_key(id) {
        return Err(DUPLICATE.into());
    }
    if !fits(t.tasks.len() + 1) {
        let running = t.tasks.values().filter(|x| x.end.is_none()).count();
        return Err(format!(
            "{CANT_REPORT}: it already holds {} tasks ({running} running, the rest ended in the \
             last {} minutes), the most one report to the Metro server can list. Nothing was \
             started. Stop a running task, or wait for ended ones to be dropped, then try again.",
            t.tasks.len(),
            wire::RETAIN_ENDED.as_secs() / 60,
        ));
    }
    Ok(())
}

/// A report on its way: what to count as acknowledged once it arrives, or
/// to put back if it doesn't.
struct Sent {
    body: String,
    tails: Vec<(String, u64)>,
    answers: Vec<ReadAnswer>,
}

/// The token reports use (`None` while paused, or after the server refused
/// it) and the supervision of its exchanges.
#[derive(Default)]
struct Cred {
    token: Option<Secret>,
    supervision: wire::Supervision,
}

struct Shared {
    instance: String,
    hosted: Hosted,
    table: Mutex<Table>,
    wake: Notify,
    /// The runner token reports use and what its exchanges meant. Held for
    /// the whole of each report.
    cred: tokio::sync::Mutex<Cred>,
    state: Option<StateFile>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        lock(&LIVE).remove(&self.instance);
    }
}

impl Shared {
    /// Record the running tasks' process groups in the state file, on a
    /// blocking thread. The table is read with the file's lock held, so
    /// writes land in the order of the snapshots they hold.
    async fn save_state(self: &Arc<Self>) {
        if self.state.is_none() {
            return;
        }
        let me = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let Some(sf) = &me.state else { return };
            sf.update(&me.instance, || {
                lock(&me.table)
                    .tasks
                    .iter()
                    .filter(|(_, t)| t.end.is_none())
                    .filter_map(|(id, t)| t.proc.map(|p| (id.clone(), p)))
                    .collect()
            });
        })
        .await;
    }

    /// Ask every running task to stop; `refuse` new starts from now on.
    fn stop_everything(&self, refuse: &'static str) -> Vec<watch::Receiver<bool>> {
        let mut t = lock(&self.table);
        t.refuse = Some(refuse);
        let dones = t
            .tasks
            .values()
            .filter(|task| task.end.is_none())
            .map(|task| {
                request_stop(task, EndedReason::RunnerShutdown);
                task.done.clone()
            })
            .collect();
        drop(t);
        self.wake.notify_one();
        dones
    }

    /// Ended tasks past their retention.
    fn expire(&self) {
        lock(&self.table).tasks.retain(|_, t| {
            t.end
                .as_ref()
                .is_none_or(|e| e.since.elapsed() < wire::RETAIN_ENDED)
        });
    }

    fn busy(&self) -> bool {
        let t = lock(&self.table);
        !t.tasks.is_empty() || !t.answers.is_empty()
    }

    async fn wait_turn(&self) {
        if self.busy() {
            tokio::select! {
                _ = tokio::time::sleep(wire::REPORT_EVERY) => {}
                _ = self.wake.notified() => {}
            }
        } else {
            self.wake.notified().await;
        }
    }

    /// The full report now. `None`: even the bare task list doesn't fit
    /// (starts are refused well before that).
    fn snapshot(&self) -> Option<Sent> {
        let mut t = lock(&self.table);
        let mut tails = Vec::new();
        let tasks: Vec<ReportedTask> = t
            .tasks
            .iter()
            .map(|(id, task)| {
                let ring = lock(&task.out);
                // Only a changed tail; an ended task's final tail until a
                // report holding it was acknowledged (its end resets `acked`).
                let changed = task.acked != Some(ring.version);
                if changed {
                    tails.push((id.clone(), ring.version));
                }
                match &task.end {
                    None => ReportedTask::running(
                        id,
                        &task.space_id,
                        task.started_at,
                        ring.total,
                        changed.then(|| ring.tail()),
                    ),
                    Some(e) => {
                        let mut r = ReportedTask::ended(
                            id,
                            &task.space_id,
                            task.started_at,
                            ring.total,
                            ring.tail(),
                            e.ended,
                            e.at,
                        );
                        if !changed {
                            r.tail = None;
                        }
                        r
                    }
                }
            })
            .collect();
        let answers = std::mem::take(&mut t.answers);
        let mut report = TaskReport {
            instance: self.instance.clone(),
            generation: t.generation,
            tasks,
            reads: answers.clone(),
        };
        match report.shrink_to_fit() {
            Ok(deferred) => {
                tails.retain(|(id, _)| !deferred.tails.contains(id));
                t.answers = deferred.reads;
                Some(Sent {
                    body: report.to_json(),
                    tails,
                    answers: report.reads,
                })
            }
            Err(_) => {
                t.answers = answers;
                None
            }
        }
    }

    /// The report didn't arrive: its read answers go out next time.
    fn unsent(&self, sent: Sent) {
        let mut t = lock(&self.table);
        let mut answers = sent.answers;
        answers.append(&mut t.answers);
        t.answers = answers;
    }

    fn apply(&self, orders: TaskOrders, sent: Sent) {
        let mut t = lock(&self.table);
        for (id, version) in sent.tails {
            if let Some(task) = t.tasks.get_mut(&id) {
                task.acked = Some(version);
            }
        }
        let forget: HashSet<&String> = orders.forget.iter().collect();
        for id in &orders.stop {
            if let Some(task) = t.tasks.get(id).filter(|task| task.end.is_none()) {
                let reason = if forget.contains(id) {
                    EndedReason::ServerUnknown
                } else {
                    EndedReason::Requested
                };
                request_stop(task, reason);
            }
        }
        for id in &orders.forget {
            match t.tasks.get_mut(id) {
                Some(task) if task.end.is_some() => {
                    t.tasks.remove(id);
                }
                Some(task) => task.forget_on_end = true,
                None => {}
            }
        }
        let asked = !orders.reads.is_empty();
        for order in &orders.reads {
            if t.answers.iter().any(|a| a.id == order.id) {
                continue;
            }
            let a = match t.tasks.get(&order.task_id) {
                Some(task) => lock(&task.out).answer(order),
                None => ReadAnswer::failed(order, wire::read_error::UNKNOWN_TASK),
            };
            t.answers.push(a);
        }
        drop(t);
        if asked {
            self.wake.notify_one();
        }
    }

    /// A task's process is gone and its output read: record how it ended.
    fn finish(&self, id: &str, ended: Ended) {
        {
            let mut t = lock(&self.table);
            if let Some(task) = t.tasks.get_mut(id) {
                task.end = Some(TaskEnd {
                    ended,
                    at: now_ms().max(task.started_at),
                    since: Instant::now(),
                });
                task.proc = None;
                task.acked = None;
                if task.forget_on_end {
                    t.tasks.remove(id);
                }
            }
        }
        self.wake.notify_one();
    }
}

fn request_stop(task: &Task, reason: EndedReason) {
    task.stop.send_if_modified(|r| {
        if r.is_none() {
            *r = Some(reason);
            true
        } else {
            false
        }
    });
}

async fn channel(shared: Arc<Shared>) {
    let mut first = true;
    loop {
        if !first {
            shared.wait_turn().await;
        }
        first = false;
        shared.expire();
        let mut cred = shared.cred.lock().await;
        let Some(token) = cred.token.clone() else {
            continue;
        };
        let Some(sent) = shared.snapshot() else {
            cred.token = None;
            shared.stop_everything(CANT_REPORT);
            continue;
        };
        let answer = shared.hosted.post_tasks(&token, &sent.body).await;
        // No lease (owner decision): only an answered stop-all status
        // stops the tasks; an outage, however long, never does.
        let outcome = cred
            .supervision
            .record(answer.as_ref().ok().map(|(s, _)| *s), Instant::now());
        if cred.supervision.must_stop_all(Instant::now()) {
            // The credential was refused, the server doesn't know tasks,
            // or it can't use what this runner sends: fail closed.
            cred.token = None;
            shared.unsent(sent);
            shared.stop_everything(REFUSED);
            continue;
        }
        match (outcome, answer) {
            // An unusable body is like a transport failure: retry.
            (ReportOutcome::Orders, Ok((_, body))) => match TaskOrders::parse(&body) {
                Ok(orders) => shared.apply(orders, sent),
                Err(_) => shared.unsent(sent),
            },
            _ => shared.unsent(sent),
        }
    }
}

/// Wait for the task's process, stop it when asked (`SIGTERM` to the group,
/// `SIGKILL` after [`wire::STOP_GRACE`]; Windows: end the job), kill what is
/// left in its group once the shell is gone, read the rest of its output,
/// and record how it ended.
async fn supervise(
    shared: Arc<Shared>,
    id: String,
    mut child: tokio::process::Child,
    mut tree: platform::Tree,
    mut stop: watch::Receiver<Option<EndedReason>>,
    done: watch::Sender<bool>,
    readers: Vec<tokio::task::JoinHandle<()>>,
) {
    // The group is only ever signalled while the shell is unreaped (its pid
    // keeps the group id from being reused); `wait_then_kill_group` kills
    // what the shell left behind before reaping it and then disarms the
    // tree.
    let exited = tokio::select! {
        s = platform::wait_then_kill_group(&mut child, &mut tree) => Some(s),
        _ = stop.wait_for(Option::is_some) => None,
    };
    let status = match exited {
        Some(s) => s,
        None => {
            tree.terminate();
            let graceful = tokio::time::timeout(
                wire::STOP_GRACE,
                platform::wait_then_kill_group(&mut child, &mut tree),
            )
            .await;
            match graceful {
                Ok(s) => s,
                Err(_) => {
                    tree.kill();
                    tree.disarm();
                    let _ = child.start_kill();
                    child.wait().await
                }
            }
        }
    };
    for r in readers {
        let abort = r.abort_handle();
        if tokio::time::timeout(DRAIN, r).await.is_err() {
            abort.abort();
        }
    }
    drop(tree);
    // A stop asked for while it was ending still counts as a stop.
    let reason = *stop.borrow();
    let ended = match status {
        Err(_) => Ended::wait_failed(),
        Ok(s) => {
            let (code, signal) = exit_parts(&s);
            match reason {
                Some(r) => Ended {
                    how: wire::EndedHow::Stopped,
                    code,
                    signal,
                    reason: Some(r),
                },
                None => match (code, signal) {
                    (Some(c), _) => Ended::exited_code(c),
                    (None, Some(sig)) => Ended::exited_signal(sig),
                    (None, None) => Ended::wait_failed(),
                },
            }
        }
    };
    shared.finish(&id, ended);
    shared.save_state().await;
    let _ = done.send(true);
}

fn exit_parts(s: &std::process::ExitStatus) -> (Option<i64>, Option<i32>) {
    if let Some(c) = s.code() {
        return (Some(wire::exit_code_from(c)), None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = s.signal().filter(|s| (1..=255).contains(s)) {
            return (None, Some(sig));
        }
    }
    (None, None)
}

// ---------------------------------------------------------------------------
// The host
// ---------------------------------------------------------------------------

/// The background tasks of one runner record (server, account, runner id),
/// with their task channel.
pub struct TaskHost {
    runner_id: String,
    shared: Arc<Shared>,
    channel: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl TaskHost {
    /// A new, empty table for `runner_id`, reporting with `token`. With a
    /// state file, first kills what an earlier table there left running.
    /// Call inside a Tokio runtime.
    pub fn new(
        runner_id: &str,
        hosted: Hosted,
        token: Secret,
        state: Option<StateFile>,
    ) -> Arc<TaskHost> {
        let instance = wire::instance_id(rand::random());
        lock(&LIVE).insert(instance.clone());
        if let Some(sf) = state.clone() {
            // Off the runtime; this table's own entries are never swept (it
            // is live), so its first writes may come before or after.
            tokio::task::spawn_blocking(move || {
                let killed = sf.sweep();
                if killed > 0 {
                    eprintln!(
                        "metro-desktop: stopped {killed} background task(s) left running by an \
                         earlier run of Metro"
                    );
                }
            });
        }
        let shared = Arc::new(Shared {
            instance,
            hosted,
            table: Mutex::new(Table::default()),
            wake: Notify::new(),
            cred: tokio::sync::Mutex::new(Cred {
                token: Some(token),
                supervision: wire::Supervision::new(),
            }),
            state,
        });
        let channel = tokio::spawn(channel(shared.clone()));
        Arc::new(TaskHost {
            runner_id: runner_id.to_owned(),
            shared,
            channel: Mutex::new(Some(channel)),
        })
    }

    pub fn runner_id(&self) -> &str {
        &self.runner_id
    }

    pub fn instance(&self) -> &str {
        &self.shared.instance
    }

    /// Tasks still running (or stopping).
    pub fn running(&self) -> usize {
        lock(&self.shared.table)
            .tasks
            .values()
            .filter(|t| t.end.is_none())
            .count()
    }

    /// Stop reporting before this runner's token is rotated, so the old
    /// token isn't sent once it no longer works. Waits for a report on its
    /// way. Returns the token in use.
    pub async fn pause(&self) -> Option<Secret> {
        self.shared.cred.lock().await.token.take()
    }

    /// Report with `token` from now on (the same runner reconnected): its
    /// tasks carry on, and new starts are accepted again.
    pub async fn resume(&self, token: Secret) {
        let mut cred = self.shared.cred.lock().await;
        // A new credential starts a new supervision.
        *cred = Cred {
            token: Some(token),
            supervision: wire::Supervision::new(),
        };
        lock(&self.shared.table).refuse = None;
        drop(cred);
        self.shared.wake.notify_one();
    }

    /// The `workspace.task_start` job in the Space's folder (`dir`, at
    /// `path`): start it and answer within [`wire::START_WAIT`].
    pub async fn start(
        &self,
        space_id: &str,
        args: &StartArgs,
        dir: &File,
        path: &Path,
    ) -> Result<StartResult, String> {
        if !wire::valid_space_id(space_id) {
            return Err("the job doesn't name a valid Space".into());
        }
        admit(&lock(&self.shared.table), &args.task_id)?;
        let mut cmd = platform::task_command(&args.command, dir, path);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Spawned here, on a runtime worker thread (never a blocking-pool
        // thread that may exit).
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("couldn't start the shell ({:?})", e.kind()))?;
        let tree = match platform::Tree::new(&child) {
            Ok(t) => t,
            Err(_) => {
                let _ = child.kill().await;
                return Err("couldn't contain the command's processes; nothing was run".into());
            }
        };
        let proc = proc_record(&tree);
        let out = Arc::new(Mutex::new(Ring::default()));
        let (stop_tx, stop_rx) = watch::channel(None);
        let (done_tx, mut done_rx) = watch::channel(false);
        let started_at = now_ms();
        let registered = {
            let mut t = lock(&self.shared.table);
            match admit(&t, &args.task_id) {
                Err(e) => Err(e),
                Ok(()) => {
                    t.generation += 1;
                    t.tasks.insert(
                        args.task_id.clone(),
                        Task {
                            space_id: space_id.to_owned(),
                            started_at,
                            out: out.clone(),
                            acked: None,
                            end: None,
                            stop: stop_tx,
                            done: done_rx.clone(),
                            forget_on_end: false,
                            proc,
                        },
                    );
                    Ok(t.generation)
                }
            }
        };
        let generation = match registered {
            Ok(g) => g,
            Err(e) => {
                tree.kill();
                let _ = child.kill().await;
                return Err(e);
            }
        };
        self.shared.save_state().await;
        let readers = [
            child
                .stdout
                .take()
                .map(|s| tokio::spawn(drain_into(s, out.clone()))),
            child
                .stderr
                .take()
                .map(|s| tokio::spawn(drain_into(s, out.clone()))),
        ]
        .into_iter()
        .flatten()
        .collect();
        tokio::spawn(supervise(
            self.shared.clone(),
            args.task_id.clone(),
            child,
            tree,
            stop_rx,
            done_tx,
            readers,
        ));
        self.shared.wake.notify_one();
        let _ = tokio::time::timeout(wire::START_WAIT, done_rx.wait_for(|d| *d)).await;
        let t = lock(&self.shared.table);
        let ring = lock(&out);
        let (state, exit_code, signal) = match t.tasks.get(&args.task_id).map(|x| &x.end) {
            Some(None) => (StartState::Running, None, None),
            Some(Some(e)) => (StartState::Exited, e.ended.code, e.ended.signal),
            // Forgotten at the server's request while starting.
            None => (StartState::Exited, None, None),
        };
        Ok(StartResult {
            task_id: args.task_id.clone(),
            instance: self.shared.instance.clone(),
            generation,
            state,
            exit_code,
            signal,
            tail: ring.tail(),
            output_bytes: ring.total,
        })
    }

    /// Ask every task to stop (`runner_shutdown`) and refuse new starts, at
    /// once; [`TaskHost::shutdown`] then waits and sends the last report.
    pub fn begin_shutdown(&self) {
        self.shared.stop_everything(SHUTTING_DOWN);
    }

    /// Stop every task (`runner_shutdown`), wait for them to end (at most
    /// about 8 s), send one last report (at most 5 s) and stop reporting.
    pub async fn shutdown(&self) {
        let dones = self.shared.stop_everything(SHUTTING_DOWN);
        let deadline = tokio::time::Instant::now() + SHUTDOWN_WAIT;
        for mut d in dones {
            let _ = tokio::time::timeout_at(deadline, d.wait_for(|x| *x)).await;
        }
        let channel = lock(&self.channel).take();
        if let Some(c) = channel {
            c.abort();
            let _ = c.await;
        }
        let Ok(mut cred) =
            tokio::time::timeout(Duration::from_secs(1), self.shared.cred.lock()).await
        else {
            return;
        };
        let Some(token) = cred.token.take() else {
            return;
        };
        if let Some(sent) = self.shared.snapshot() {
            let _ = tokio::time::timeout(
                LAST_REPORT_WAIT,
                self.shared.hosted.post_tasks(&token, &sent.body),
            )
            .await;
        }
    }

    #[cfg(test)]
    fn read_now(&self, id: &str, offset: Option<u64>, max: u32) -> Option<ReadAnswer> {
        let t = lock(&self.shared.table);
        let order = ReadOrder {
            id: wire::read_id(1),
            task_id: id.to_owned(),
            offset,
            max,
        };
        t.tasks.get(id).map(|task| lock(&task.out).answer(&order))
    }

    #[cfg(test)]
    fn ended(&self, id: &str) -> Option<Ended> {
        lock(&self.shared.table)
            .tasks
            .get(id)
            .and_then(|t| t.end.as_ref().map(|e| e.ended))
    }
}

impl Drop for TaskHost {
    fn drop(&mut self) {
        // Normally after `shutdown`; otherwise nothing keeps running unseen.
        self.shared.stop_everything(SHUTTING_DOWN);
        if let Some(c) = lock(&self.channel).take() {
            c.abort();
        }
    }
}

#[cfg(test)]
mod tests;
