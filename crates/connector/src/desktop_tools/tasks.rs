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
//! - **Crash cleanup** (Unix): bounded mode-600 files in the runner's
//!   identity folder record each running task's process group, pid and
//!   start time. Linux uses matching records from the current boot and only
//!   signals through a pidfd. Without a stable handle recovery does not
//!   signal; see design §3.5. Windows uses a job object.
//! - **Platform**: [`host_platform`] is what the claim presence reports
//!   (`platform`, with `features: ["tasks_v1"]`).

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

mod journal;
mod paging;
#[cfg(all(test, unix))]
pub(super) use journal::DIR as JOURNAL_DIR;
use std::fs::File;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use metro_runner_ext::tasks::{
    self as wire, Ended, EndedReason, Platform, ReadAnswer, ReadOrder, ReportOutcome,
    ReportedState, ReportedTask, Sandbox, StartArgs, StartResult, StartState, TaskOrders,
    TaskReport,
};
use wire::paging::{LegacyReply, SentTerminal};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Notify, watch};

use super::hosted::{Hosted, PagingOffer};
use super::shell::{TaskObservation, platform};
use crate::Secret;

/// How long output is still read after the process group was killed.
const DRAIN: Duration = Duration::from_secs(2);
/// How long a shutdown waits for its tasks to end.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(8);
/// How long a shutdown's last report may take.
const LAST_REPORT_WAIT: Duration = Duration::from_secs(5);
/// Request budget, not the control poll interval. Shutdown still has its
/// own outer deadline, and rotation can cancel either kind of exchange.
const PAGED_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(5);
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
    expired_tail: Option<String>,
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
        if let Some(tail) = &self.expired_tail {
            return tail.clone();
        }
        let n = self.buf.len().min(wire::TAIL_BYTES);
        let raw: Vec<u8> = self.buf.range(self.buf.len() - n..).copied().collect();
        wire::tail_from_raw(&raw)
    }

    fn expire(&mut self) {
        if self.expired_tail.is_none() {
            self.expired_tail = Some(self.tail());
            self.buf = VecDeque::new();
        }
    }

    fn answer(&self, order: &ReadOrder) -> ReadAnswer {
        self.answer_prefix(order, wire::READ_MAX)
    }

    fn answer_prefix(&self, order: &ReadOrder, max_bytes: u32) -> ReadAnswer {
        let (total, dropped) = (self.total, self.dropped());
        let (from, to) = order.range(total, dropped);
        // The original max determines where a null-offset tail begins.
        // Only shorten its end so the caller can resume at `to`.
        let to = to.min(from + u64::from(max_bytes));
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcRecord {
    pid: i64,
    pgid: i64,
    start_time: u64,
}

/// Instances whose table is alive in this process: never swept.
static LIVE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

#[cfg(target_os = "linux")]
fn boot_id() -> Option<&'static str> {
    static BOOT: OnceLock<Option<String>> = OnceLock::new();
    BOOT.get_or_init(|| {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    })
    .as_deref()
}

#[cfg(not(target_os = "linux"))]
fn boot_id() -> Option<&'static str> {
    None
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

/// Crash recovery cannot rely on parent ownership. Signal only through a
/// Linux pidfd, never a numeric pid or group id looked up separately.
fn kill_if_same(p: &ProcRecord) -> bool {
    #[cfg(target_os = "linux")]
    {
        if p.pid <= 1 || p.pgid <= 1 || p.pid != p.pgid {
            return false;
        }
        let Ok(pid) = libc::pid_t::try_from(p.pid) else {
            return false;
        };
        let Some(fd) = pidfd::open(pid) else {
            return false;
        };
        if proc_identity(p.pid) != Some((p.pgid, p.start_time)) || !fd.alive() {
            return false;
        }
        fd.kill()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = p;
        false
    }
}

/// `pidfd_open` and `pidfd_send_signal` (Linux 5.3+), by syscall number.
#[cfg(target_os = "linux")]
mod pidfd {
    pub struct Fd(libc::c_int);

    /// `None` when the kernel has no pidfds or the process is gone.
    pub fn open(pid: libc::pid_t) -> Option<Fd> {
        // SAFETY: plain syscall; the returned descriptor is owned by `Fd`.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        (fd >= 0).then_some(Fd(fd as libc::c_int))
    }

    impl Fd {
        fn send(&self, sig: libc::c_int, flags: libc::c_uint) -> bool {
            // SAFETY: plain syscall on a descriptor we own.
            let r = unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    self.0,
                    sig,
                    std::ptr::null::<libc::siginfo_t>(),
                    flags,
                )
            };
            r == 0
        }

        /// The process this pidfd was opened for is still alive.
        pub fn alive(&self) -> bool {
            self.send(0, 0)
        }

        pub fn kill(&self) -> bool {
            // Linux 6.9+: the kernel resolves the group through the pidfd,
            // not a reusable numeric pgid. Older kernels reject the flag:
            // stop only the verified leader.
            const PIDFD_SIGNAL_PROCESS_GROUP: libc::c_uint = 1 << 2;
            self.send(libc::SIGKILL, PIDFD_SIGNAL_PROCESS_GROUP) || self.send(libc::SIGKILL, 0)
        }
    }

    impl Drop for Fd {
        fn drop(&mut self) {
            // SAFETY: closing a descriptor we own.
            unsafe {
                libc::close(self.0);
            }
        }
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
    running_ack: Option<u64>,
    terminal_confirmed: bool,
    end: Option<TaskEnd>,
    stop: watch::Sender<Option<EndedReason>>,
    done: watch::Receiver<Option<bool>>,
    forget_on_end: bool,
    registration: Option<u64>,
}

#[derive(Default)]
struct Table {
    generation: u64,
    paged: bool,
    scan: Option<paging::Scan>,
    legacy_payload: LegacyPayloadOrder,
    tasks: BTreeMap<String, Task>,
    /// Read answers for the next report.
    answers: Vec<ReadAnswer>,
    recent_read_acks: VecDeque<String>,
    /// Why new starts are refused, if they are.
    refuse: Option<&'static str>,
}

/// The most a report with no tasks can take.
fn report_base() -> usize {
    static B: OnceLock<usize> = OnceLock::new();
    *B.get_or_init(|| {
        TaskReport {
            instance: wire::instance_id(u64::MAX),
            generation: wire::MAX_SAFE_INT,
            tasks: Vec::new(),
            reads: Vec::new(),
        }
        .to_json()
        .len()
    })
}

/// The most this task's entry can take in a report without its tail (tails
/// and read answers can always be left for a later report): its id, Space
/// and start as they are, using the actual serialized end if available.
/// Live entries reserve space for their eventual end and byte counter so
/// the report still fits even if all running tasks end together.
fn entry_bound(id: &str, space_id: &str, started_at: i64, end: Option<(&TaskEnd, u64)>) -> usize {
    let max = wire::MAX_SAFE_INT as i64;
    let (ended, ended_at, output_bytes) = match end {
        Some((e, output_bytes)) => (e.ended, e.at, output_bytes),
        None => (
            Ended {
                how: wire::EndedHow::Stopped,
                code: Some(i64::from(i32::MIN)),
                signal: None,
                reason: Some(EndedReason::RunnerShutdown),
            },
            max,
            wire::MAX_SAFE_INT,
        ),
    };
    let entry = ReportedTask {
        id: id.to_owned(),
        space_id: space_id.to_owned(),
        state: ReportedState::Ended,
        started_at,
        output_bytes,
        tail: None,
        ended: Some(ended),
        ended_at: Some(ended_at.max(started_at)),
    };
    serde_json::to_string(&entry).expect("json").len() + 1
}

fn task_bound(id: &str, task: &Task) -> usize {
    entry_bound(
        id,
        &task.space_id,
        task.started_at,
        task.end.as_ref().map(|e| (e, lock(&task.out).total)),
    )
}

// Legacy reads are pageable by raw byte offset. A cleaned byte can expand
// to three UTF-8 bytes, or to two JSON bytes when escaped. Leave room for
// the answer metadata and the reads array as well.
const LEGACY_READ_MAX: u32 = 2048;
const LEGACY_READ_ENVELOPE: usize = 3 * LEGACY_READ_MAX as usize + 512;
const RECENT_READ_ACKS: usize = 4 * wire::MAX_READS_PER_ORDER;

// Room for at least one tail or legacy read even when all tasks end.
// Clean text can at most double when JSON escapes its quotes, slashes, LF
// and tabs. Without this slack, unacknowledged tails could never be sent.
const TAIL_ENVELOPE: usize = 2 * wire::TAIL_BYTES + 10;
const BARE_BUDGET: usize = wire::MAX_REPORT_BYTES
    - if TAIL_ENVELOPE > LEGACY_READ_ENVELOPE {
        TAIL_ENVELOPE
    } else {
        LEGACY_READ_ENVELOPE
    };

/// The bare report's size bound with every entry now held.
fn bound_now(t: &Table) -> usize {
    report_base()
        + t.tasks
            .iter()
            .map(|(id, x)| task_bound(id, x))
            .sum::<usize>()
}

/// Room for task `id` in Space `space_id`: refused while the table refuses
/// starts or already holds the id. The bare report (every entry, without
/// tails or read answers) must stay within [`wire::MAX_REPORT_BYTES`],
/// computed from the entries actually held; to make room, ended tasks whose
/// end the server already acknowledged are dropped, oldest first (only
/// their remaining output, kept for reads, goes with them).
fn admit(t: &mut Table, id: &str, space_id: &str) -> Result<(), String> {
    if let Some(why) = t.refuse {
        return Err(why.into());
    }
    if t.tasks.contains_key(id) {
        return Err(DUPLICATE.into());
    }
    if t.paged {
        return Ok(());
    }
    let new = entry_bound(id, space_id, now_ms(), None);
    let mut size = bound_now(t) + new;
    if size <= BARE_BUDGET {
        return Ok(());
    }
    let mut droppable: Vec<(Instant, String, usize)> = t
        .tasks
        .iter()
        .filter(|(_, x)| x.terminal_confirmed)
        .map(|(i, x)| {
            let e = x.end.as_ref().expect("ended");
            (e.since, i.clone(), task_bound(i, x))
        })
        .collect();
    droppable.sort();
    let mut drop = Vec::new();
    for (_, i, n) in droppable {
        if size <= BARE_BUDGET {
            break;
        }
        size -= n;
        drop.push(i);
    }
    if size > BARE_BUDGET {
        let running = t.tasks.values().filter(|x| x.end.is_none()).count();
        return Err(format!(
            "{CANT_REPORT}: one report cannot list its {} tasks ({running} running) plus a new \
             one. Nothing was started. Stop a running task or wait for the server to confirm \
             ended tasks, then try again.",
            t.tasks.len(),
        ));
    }
    for i in drop {
        t.tasks.remove(&i);
    }
    Ok(())
}

/// A report on its way: what to count as acknowledged once it arrives, or
/// to put back if it doesn't.
struct Sent {
    body: String,
    /// `(task, registration, output version)` for each running tail sent.
    running: Vec<(String, u64, u64)>,
    terminals: Vec<SentTerminal>,
    answers: Vec<ReadAnswer>,
}

const LEGACY_GROUPS: usize = 3;

#[derive(Clone, Default)]
struct LegacyPayloadOrder {
    first: usize,
    after: [Option<String>; LEGACY_GROUPS],
}

enum LegacyPayload<'a> {
    Tail {
        entry: usize,
        text: String,
        running: Option<(u64, u64)>, // registration, output version
    },
    Read(&'a ReadAnswer),
}

struct LegacyItem<'a> {
    id: &'a str,
    bytes: usize,
    payload: LegacyPayload<'a>,
}

/// The token reports use (`None` while paused, or after the server refused
/// it) and the supervision of its exchanges.
#[derive(Default)]
struct Cred {
    token: Option<Secret>,
    supervision: wire::Supervision,
    revision: u64,
    legacy: bool,
    paging: Option<paging::Paging>,
    issue: Option<&'static str>,
}

struct Shared {
    instance: String,
    hosted: Hosted,
    table: Mutex<Table>,
    closing: AtomicBool,
    unconfirmed: AtomicBool,
    wake: Notify,
    /// Transport revisions bind callbacks across rotation and negotiation.
    cred: Mutex<Cred>,
    transport: watch::Sender<u64>,
    state: Option<StateFile>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        lock(&LIVE).remove(&self.instance);
    }
}

impl Shared {
    async fn journal(
        &self,
        id: &str,
        process: Option<ProcRecord>,
        save: bool,
    ) -> std::io::Result<()> {
        let (Some(sf), Some(process)) = (self.state.clone(), process) else {
            return Ok(());
        };
        let (instance, id) = (self.instance.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || {
            if save {
                sf.save(&instance, &id, process)
            } else {
                sf.forget(&instance, &id, process)
            }
        })
        .await
        .unwrap_or_else(|_| Err(std::io::Error::other("the task journal writer failed")))
    }

    /// Ask every running task to stop; `refuse` new starts from now on.
    fn stop_everything(&self, refuse: &'static str) -> Vec<watch::Receiver<Option<bool>>> {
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

    /// Release the full output at the retention deadline, even if the
    /// terminal report still needs its bounded tail and metadata.
    fn expire(&self) {
        let mut table = lock(&self.table);
        let scan = table.scan.clone();
        table.tasks.retain(|id, t| {
            !Self::expire_task(t) || scan.as_ref().is_some_and(|scan| scan.protects(id, t))
        });
    }

    fn expire_task(task: &Task) -> bool {
        if task
            .end
            .as_ref()
            .is_none_or(|e| e.since.elapsed() < wire::RETAIN_ENDED)
        {
            return false;
        }
        lock(&task.out).expire();
        task.terminal_confirmed
    }

    fn busy(&self) -> bool {
        let t = lock(&self.table);
        !t.tasks.is_empty() || !t.answers.is_empty()
    }

    /// The full report now. `None`: even the bare task list doesn't fit
    /// (starts are refused well before that).
    fn snapshot(&self) -> Option<Sent> {
        let mut t = lock(&self.table);
        if bound_now(&t) > wire::MAX_REPORT_BYTES {
            return None;
        }
        let mut groups: [Vec<LegacyItem<'_>>; LEGACY_GROUPS] = std::array::from_fn(|_| Vec::new());
        let tasks: Vec<ReportedTask> = t
            .tasks
            .iter()
            .filter_map(|(id, task)| Some((id, task, task.registration?)))
            .enumerate()
            .map(|(entry, (id, task, registration))| {
                let ring = lock(&task.out);
                let running = task.end.is_none();
                if if running {
                    task.running_ack != Some(ring.version)
                } else {
                    !task.terminal_confirmed
                } {
                    let text = ring.tail();
                    groups[usize::from(running)].push(LegacyItem {
                        id,
                        bytes: ",\"tail\":".len()
                            + serde_json::to_string(&text).expect("json").len(),
                        payload: LegacyPayload::Tail {
                            entry,
                            text,
                            running: running.then_some((registration, ring.version)),
                        },
                    });
                }
                let (state, ended, ended_at) = match &task.end {
                    Some(e) => (ReportedState::Ended, Some(e.ended), Some(e.at)),
                    None => (ReportedState::Running, None, None),
                };
                ReportedTask {
                    id: id.clone(),
                    space_id: task.space_id.clone(),
                    state,
                    started_at: task.started_at,
                    output_bytes: ring.total,
                    tail: None,
                    ended,
                    ended_at,
                }
            })
            .collect();
        let mut report = TaskReport {
            instance: self.instance.clone(),
            generation: t.generation,
            tasks,
            reads: Vec::new(),
        };
        let bare_room = wire::MAX_REPORT_BYTES.checked_sub(report.to_json().len())?;
        groups[2].extend(t.answers.iter().map(|answer| LegacyItem {
            id: &answer.id,
            bytes: serde_json::to_vec(answer).expect("json").len(),
            payload: LegacyPayload::Read(answer),
        }));
        groups[2].sort_unstable_by_key(|item| item.id);
        // Every group periodically sees the entire bare-snapshot budget.
        // Within a group resume after the last item packed, even if the
        // peer never sends terminal receipts or live tails keep changing.
        let mut order = t.legacy_payload.clone();
        groups.rotate_left(order.first);
        let mut room = bare_room;
        let mut running = Vec::new();
        let mut terminals = Vec::new();
        for (i, mut group) in groups.into_iter().enumerate() {
            let cursor = &mut order.after[(order.first + i) % LEGACY_GROUPS];
            let split = cursor
                .as_deref()
                .map_or(0, |id| group.partition_point(|item| item.id <= id));
            if split != group.len() {
                group.rotate_left(split);
            }
            for item in group {
                let is_read = matches!(item.payload, LegacyPayload::Read(_));
                let first_overhead = if is_read { ",\"reads\":[]".len() } else { 0 };
                if item.bytes + first_overhead > bare_room {
                    continue; // Not even the bare snapshot can carry this one.
                }
                let overhead = if is_read && !report.reads.is_empty() {
                    1
                } else {
                    first_overhead
                };
                let cost = item.bytes + overhead;
                if cost > room {
                    break; // Don't keep passing over a larger item for smaller ones.
                }
                room -= cost;
                *cursor = Some(item.id.into());
                match item.payload {
                    LegacyPayload::Tail {
                        entry,
                        text,
                        running: live,
                    } => {
                        let entry = &mut report.tasks[entry];
                        entry.tail = Some(text);
                        if let Some((registration, version)) = live {
                            running.push((entry.id.clone(), registration, version));
                        } else {
                            terminals.extend(SentTerminal::from_entry(
                                entry,
                                t.tasks[item.id].registration?,
                            ));
                        }
                    }
                    LegacyPayload::Read(answer) => report.reads.push(answer.clone()),
                }
            }
        }
        let body = report.to_json();
        if body.len() > wire::MAX_REPORT_BYTES {
            return None;
        }
        order.first = (order.first + 1) % LEGACY_GROUPS;
        t.legacy_payload = order;
        Some(Sent {
            body,
            running,
            terminals,
            answers: report.reads,
        })
    }

    fn apply(&self, reply: LegacyReply, sent: Sent) {
        {
            let mut t = lock(&self.table);
            Self::ack_reads(&mut t, sent.answers.into_iter().map(|answer| answer.id));
            for (id, registration, version) in sent.running {
                if let Some(task) = t.tasks.get_mut(&id)
                    && task.registration == Some(registration)
                    && task.end.is_none()
                {
                    task.running_ack = Some(version);
                }
            }
            Self::confirm_terminals(&mut t, reply.confirmed_terminals(&sent.terminals));
        }
        self.apply_orders(reply.orders);
    }

    fn confirm_terminals(t: &mut Table, confirmed: Vec<&SentTerminal>) {
        for terminal in confirmed {
            if let Some(task) = t.tasks.get_mut(terminal.id())
                && task.registration == Some(terminal.registration_generation())
                && task.end.is_some()
            {
                task.terminal_confirmed = true;
            }
        }
    }

    fn ack_reads(t: &mut Table, ids: impl IntoIterator<Item = String>) {
        for id in ids {
            t.answers.retain(|answer| answer.id != id);
            t.recent_read_acks.retain(|previous| previous != &id);
            if t.recent_read_acks.len() == RECENT_READ_ACKS {
                t.recent_read_acks.pop_front();
            }
            t.recent_read_acks.push_back(id);
        }
    }

    fn apply_orders(&self, orders: TaskOrders) {
        self.apply_orders_for(orders, &[]);
    }

    fn apply_orders_for(&self, orders: TaskOrders, registrations: &[(String, u64)]) {
        let mut t = lock(&self.table);
        let replaced = |t: &Table, id: &str| {
            registrations
                .binary_search_by(|(sent, _)| sent.as_str().cmp(id))
                .is_ok_and(|i| {
                    t.tasks
                        .get(id)
                        .is_some_and(|task| task.registration != Some(registrations[i].1))
                })
        };
        let forget: HashSet<&String> = orders.forget.iter().collect();
        for id in &orders.stop {
            if replaced(&t, id) {
                continue;
            }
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
            if replaced(&t, id) {
                continue;
            }
            match t.tasks.get_mut(id) {
                Some(task) if task.end.is_some() => {
                    t.tasks.remove(id);
                }
                Some(task) => task.forget_on_end = true,
                None => {}
            }
        }
        for order in &orders.reads {
            if t.answers.len() == wire::MAX_READS_PER_ORDER {
                break; // The server keeps asking for outstanding reads.
            }
            if replaced(&t, &order.task_id)
                || t.recent_read_acks.contains(&order.id)
                || t.answers.iter().any(|a| a.id == order.id)
            {
                continue;
            }
            let a = match t.tasks.get(&order.task_id) {
                Some(task) => {
                    Self::expire_task(task);
                    let ring = lock(&task.out);
                    if t.paged {
                        ring.answer(order)
                    } else {
                        ring.answer_prefix(order, LEGACY_READ_MAX)
                    }
                }
                None => ReadAnswer::failed(order, wire::read_error::UNKNOWN_TASK),
            };
            t.answers.push(a);
        }
        // The transport is already running. Use its normal cadence for
        // answers; even fresh IDs from a looping peer cannot self-wake it.
    }

    /// A task's process is gone and its output read: record how it ended.
    fn finish(self: &Arc<Self>, id: &str, ended: Ended) {
        {
            let mut t = lock(&self.table);
            if let Some(task) = t.tasks.get_mut(id) {
                task.end = Some(TaskEnd {
                    ended,
                    at: now_ms().max(task.started_at),
                    since: Instant::now(),
                });
                task.running_ack = None;
                if task.forget_on_end {
                    t.tasks.remove(id);
                }
            }
        }
        // Independent of the ordinary report loop, which can be offline or
        // waiting for HTTP. Do not keep the table alive just for the timer.
        let shared = Arc::downgrade(self);
        let id = id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(wire::RETAIN_ENDED).await;
            if let Some(shared) = shared.upgrade() {
                let mut table = lock(&shared.table);
                if table.tasks.get(&id).is_some_and(|task| {
                    Self::expire_task(task)
                        && !table
                            .scan
                            .as_ref()
                            .is_some_and(|scan| scan.protects(&id, task))
                }) {
                    table.tasks.remove(&id);
                }
            }
        });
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

const LEGACY_OVERFLOW: &str = "The server cannot accept a complete task report. Upgrade it to support task paging; existing tasks are still running.";
const INVALID_OFFER: &str =
    "The server sent an invalid task paging offer; task reporting has not switched protocols.";

enum Packet {
    Legacy(Sent),
    Paged(paging::Exchange),
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Idle,
    Sent,
    Retry,
}

impl Shared {
    fn invalidate(&self, cred: &mut Cred) {
        cred.revision += 1;
        self.transport.send_replace(cred.revision);
        self.wake.notify_one();
    }

    async fn exchange_once(&self, finalizing: bool, legacy_due: bool) -> Step {
        let (revision, token, packet, mut transport) = {
            let mut cred = lock(&self.cred);
            let Some(token) = cred.token.clone() else {
                return Step::Idle;
            };
            if !finalizing && self.closing.load(Ordering::Acquire) {
                return Step::Idle;
            }
            let packet = if let Some(paging) = &mut cred.paging {
                let Some(request) = paging.plan(&self.instance, &mut lock(&self.table), finalizing)
                else {
                    return Step::Idle;
                };
                Packet::Paged(request)
            } else if cred.legacy && legacy_due {
                self.expire();
                let Some(sent) = self.snapshot() else {
                    cred.issue = Some(LEGACY_OVERFLOW);
                    return Step::Idle;
                };
                if cred.issue == Some(LEGACY_OVERFLOW) {
                    cred.issue = None;
                }
                Packet::Legacy(sent)
            } else {
                return Step::Idle;
            };
            (cred.revision, token, packet, self.transport.subscribe())
        };
        let (path, body) = match &packet {
            Packet::Legacy(sent) => (wire::TASKS_PATH, sent.body.as_bytes().to_vec()),
            Packet::Paged(request) => (request.path, request.body.clone()),
        };
        let send = async {
            if matches!(packet, Packet::Paged(_)) {
                // A timed-out page keeps its exact bytes for the next turn.
                tokio::time::timeout(
                    PAGED_EXCHANGE_TIMEOUT,
                    self.hosted.task_exchange(&token, path, body),
                )
                .await
                .ok()
                .and_then(Result::ok)
            } else {
                self.hosted.task_exchange(&token, path, body).await.ok()
            }
        };
        let answer = tokio::select! {
            biased;
            _ = transport.changed() => return Step::Idle,
            answer = send => answer,
        };
        let mut cred = lock(&self.cred);
        if cred.revision != revision || (!finalizing && self.closing.load(Ordering::Acquire)) {
            return Step::Idle;
        }
        let outcome = cred.supervision.record(
            answer.as_ref().map(|a| {
                // `task_exchange` only recognizes a single fence on paged endpoints.
                if a.fenced { 401 } else { a.status }
            }),
            Instant::now(),
        );
        if cred.supervision.must_stop_all(Instant::now()) {
            cred.token = None;
            cred.issue = Some(REFUSED);
            self.invalidate(&mut cred);
            self.stop_everything(REFUSED);
            return Step::Sent;
        }
        let body = if outcome == ReportOutcome::Orders {
            answer.and_then(|answer| answer.body)
        } else {
            None
        };
        match packet {
            Packet::Legacy(sent) => {
                if let Some(reply) = body.as_deref().and_then(|b| LegacyReply::parse(b).ok()) {
                    self.apply(reply, sent);
                    return Step::Sent;
                }
            }
            Packet::Paged(request) => {
                let paging = cred.paging.as_mut().expect("same transport");
                if let Some(body) = body
                    && paging.reply(self, request.kind.clone(), &body)
                {
                    return Step::Sent;
                }
                paging.retry(&request.kind);
            }
        }
        Step::Retry
    }
}

async fn channel(shared: Arc<Shared>, gate: Gate) {
    pass(gate).await;
    let mut first = true;
    loop {
        if shared.closing.load(Ordering::Acquire) {
            return;
        }
        let (paged, legacy) = {
            let c = lock(&shared.cred);
            (
                c.paging.is_some() && c.token.is_some(),
                c.legacy && c.token.is_some(),
            )
        };
        let result = shared.exchange_once(false, first || shared.busy()).await;
        first &= !legacy;
        if paged {
            // Pace even if the server repeatedly returns read orders.
            tokio::time::sleep(Duration::from_millis(40)).await;
        } else if result == Step::Retry {
            tokio::time::sleep(wire::REPORT_EVERY).await;
        } else if legacy && shared.busy() {
            tokio::select! {
                _ = tokio::time::sleep(wire::REPORT_EVERY) => {},
                _ = shared.wake.notified() => {},
            }
        } else {
            shared.wake.notified().await;
        }
    }
}

/// Wait for the task's process, stop it when asked (`SIGTERM` to the group,
/// `SIGKILL` after [`wire::STOP_GRACE`]; Windows: end the job), kill what is
/// left in its group once the shell is gone, read the rest of its output,
/// and record how it ended.
/// What a task's supervisor owns.
struct Supervised {
    id: String,
    proc: Option<ProcRecord>,
    child: tokio::process::Child,
    tree: platform::Tree,
    observation: Arc<TaskObservation>,
    stop: watch::Receiver<Option<EndedReason>>,
    done: watch::Sender<Option<bool>>,
    readers: Vec<tokio::task::JoinHandle<()>>,
    /// The start job waiting for the task's record to be saved.
    ready: tokio::sync::oneshot::Sender<Result<u64, String>>,
}

/// Owns the task's process from the moment it is registered (a spawned
/// task, so aborting the start job can't leave a "running" entry with
/// nothing behind it). First saves the crash record, which the start job
/// waits for: if that fails the process is killed and reaped and the entry
/// removed. Then waits for the process, stops it when asked (`SIGTERM` to
/// the group, `SIGKILL` after [`wire::STOP_GRACE`]; Windows: end the job),
/// kills what is left in its group before reaping the shell, reads the rest
/// of its output, and records how it ended.
async fn supervise(shared: Arc<Shared>, sv: Supervised) {
    let Supervised {
        id,
        proc,
        mut child,
        tree,
        observation,
        mut stop,
        done,
        readers,
        ready,
    } = sv;
    let persisted = async {
        shared.journal(&id, proc, true).await?;
        if stop.borrow().is_some() {
            return Err(std::io::Error::other("the runner stopped before launch"));
        }
        if cfg!(unix) {
            let mut input = child
                .stdin
                .take()
                .ok_or_else(|| std::io::Error::other("missing task execution gate"))?;
            input.write_all(b"go\n").await?;
        }
        Ok::<(), std::io::Error>(())
    }
    .await;
    if let Err(e) = persisted {
        let confirmed = platform::kill_then_confirm_task(&mut child, &tree, &observation).await;
        if !confirmed {
            shared.unconfirmed.store(true, Ordering::Release);
        }
        for r in readers {
            r.abort();
        }
        lock(&shared.table).tasks.remove(&id);
        let _ = done.send(Some(confirmed));
        if confirmed {
            let _ = shared.journal(&id, proc, false).await;
        }
        shared.wake.notify_one();
        let _ = ready.send(Err(format!(
            "couldn't save the task's record for crash cleanup ({:?}); it was stopped",
            e.kind()
        )));
        return;
    }
    let generation = {
        let mut table = lock(&shared.table);
        table.generation += 1;
        let generation = table.generation;
        table
            .tasks
            .get_mut(&id)
            .expect("reserved task")
            .registration = Some(generation);
        table.generation
    };
    shared.wake.notify_one();
    let _ = ready.send(Ok(generation));
    // The group is only ever signalled while the shell is verified unreaped
    // (its pid keeps the group id from being reused). Task cleanup checks
    // for live group members while that identity remains pinned.
    let exited = tokio::select! {
        s = platform::wait_then_confirm_task(&mut child, &tree, &observation) => Some(s),
        _ = stop.wait_for(Option::is_some) => None,
    };
    let confirmed = match exited {
        Some(s) => s,
        None => {
            tree.terminate();
            let graceful = tokio::time::timeout(
                wire::STOP_GRACE,
                platform::wait_then_confirm_task(&mut child, &tree, &observation),
            )
            .await;
            match graceful {
                Ok(s) => s,
                Err(_) => platform::kill_then_confirm_task(&mut child, &tree, &observation).await,
            }
        }
    };
    let deadline = tokio::time::Instant::now() + DRAIN;
    for mut r in readers {
        if tokio::time::timeout_at(deadline, &mut r).await.is_err() {
            r.abort();
            let _ = r.await;
        }
    }
    let status = observation.status();
    drop(tree);
    // A stop asked for while it was ending still counts as a stop.
    let reason = *stop.borrow();
    if !confirmed {
        shared.unconfirmed.store(true, Ordering::Release);
    }
    let ended = match (confirmed, status) {
        (true, Some(s)) => {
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
        _ => Ended::wait_failed(),
    };
    shared.finish(&id, ended);
    let _ = done.send(Some(confirmed));
    if confirmed {
        let _ = shared.journal(&id, proc, false).await;
    }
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

fn start_exit(
    observation: &TaskObservation,
    running: bool,
) -> Result<(StartState, Option<i64>, Option<i32>), String> {
    if let Some(status) = observation.status() {
        let (code, signal) = exit_parts(&status);
        if code.is_some() != signal.is_some() {
            return Ok((StartState::Exited, code, signal));
        }
        return Err("the shell exited without a usable exit status".into());
    }
    if running {
        Ok((StartState::Running, None, None))
    } else {
        Err("the shell's exit status could not be observed".into())
    }
}

// ---------------------------------------------------------------------------
// The host
// ---------------------------------------------------------------------------

/// What a new table waits for before it reports (and its runner before it
/// claims): earlier tables of the same runner sending their last report.
/// Each returns a completion value, or closes, when its drain is done.
pub type Gate = Vec<watch::Receiver<Option<bool>>>;

/// Until every table in `gate` is done (each is bounded by its own drain
/// deadline).
pub async fn pass(gate: Gate) {
    for mut g in gate {
        let _ = g.wait_for(Option::is_some).await;
    }
}

/// The background tasks of one runner record (server, account, runner id),
/// with their task channel.
pub struct TaskHost {
    runner_id: String,
    key: String,
    shared: Arc<Shared>,
    channel: Mutex<Option<tokio::task::JoinHandle<()>>>,
    gate: Gate,
}

impl TaskHost {
    /// A new, empty table for `runner_id`, reporting with `token`. With a
    /// state file, first kills what an earlier table there left running.
    /// Call inside a Tokio runtime.
    /// `key` names the runner (server, account, runner id) for handoffs;
    /// the table sends nothing until `gate` is passed.
    pub fn new(
        runner_id: &str,
        key: &str,
        hosted: Hosted,
        token: Secret,
        state: Option<StateFile>,
        gate: Gate,
    ) -> Arc<TaskHost> {
        let instance = wire::instance_id(rand::random());
        lock(&LIVE).insert(instance.clone());
        if let Some(sf) = state.clone() {
            // Off the runtime; this table's own entries are never swept (it
            // is live), so its first writes may come before or after.
            tokio::task::spawn_blocking(move || {
                let killed = sf.sweep().unwrap_or(0);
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
            closing: AtomicBool::new(false),
            unconfirmed: AtomicBool::new(false),
            wake: Notify::new(),
            cred: Mutex::new(Cred {
                token: Some(token),
                ..Cred::default()
            }),
            transport: watch::channel(0).0,
            state,
        });
        let channel = tokio::spawn(channel(shared.clone(), gate.clone()));
        Arc::new(TaskHost {
            runner_id: runner_id.to_owned(),
            key: key.to_owned(),
            shared,
            channel: Mutex::new(Some(channel)),
            gate,
        })
    }

    pub fn runner_id(&self) -> &str {
        &self.runner_id
    }

    pub fn handoff_key(&self) -> &str {
        &self.key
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

    /// Stop reporting before rotating a token. Invalidate any in-flight
    /// callback and keep paging progress and exact bytes in the record.
    pub async fn pause(&self) -> Option<Secret> {
        let mut cred = lock(&self.shared.cred);
        let token = cred.token.take();
        self.shared.invalidate(&mut cred);
        token
    }

    pub async fn resume(&self, token: Secret) {
        let mut cred = lock(&self.shared.cred);
        cred.token = Some(token);
        cred.supervision = wire::Supervision::new();
        cred.issue = None;
        if let Some(paging) = &mut cred.paging {
            paging.reconnect();
        } else {
            cred.legacy = false;
        }
        lock(&self.shared.table).refuse = None;
        self.shared.invalidate(&mut cred);
    }

    pub(super) fn claim_stamp(&self, token: &Secret) -> Option<u64> {
        let cred = lock(&self.shared.cred);
        (cred.token.as_ref()?.expose() == token.expose()).then_some(cred.revision)
    }

    pub(super) fn advertise_claim(&self, stamp: Option<u64>) -> bool {
        let cred = lock(&self.shared.cred);
        stamp == Some(cred.revision)
            && cred.token.is_some()
            && cred.paging.as_ref().is_none_or(|p| !p.opening)
            && !self.shared.closing.load(Ordering::Acquire)
    }

    /// Returns whether a task-start job in this claim is bound to a mode we
    /// can actually report. A first offer is not an open acknowledgement.
    pub(super) fn observe_claim(&self, stamp: Option<u64>, offer: PagingOffer) -> bool {
        let mut cred = lock(&self.shared.cred);
        if stamp != Some(cred.revision)
            || cred.token.is_none()
            || self.shared.closing.load(Ordering::Acquire)
        {
            return false;
        }
        if let Some(paging) = &cred.paging {
            return !paging.opening
                && paging
                    .epoch
                    .is_some_and(|epoch| offer == PagingOffer::Epoch(epoch));
        }
        match offer {
            PagingOffer::Epoch(base) => {
                cred.legacy = false;
                cred.issue = None;
                cred.paging = Some(paging::Paging::new(&self.shared.instance, base));
                self.shared.invalidate(&mut cred);
                false
            }
            PagingOffer::Absent => {
                let new = !cred.legacy;
                cred.legacy = true;
                if cred.issue == Some(INVALID_OFFER) {
                    cred.issue = None;
                }
                if new {
                    self.shared.wake.notify_one();
                }
                true
            }
            PagingOffer::Invalid => {
                cred.issue = Some(INVALID_OFFER);
                if cred.legacy {
                    cred.legacy = false;
                    self.shared.invalidate(&mut cred);
                }
                false
            }
        }
    }

    pub(super) fn reporting_issue(&self) -> Option<&'static str> {
        let cred = lock(&self.shared.cred);
        cred.issue
            .or_else(|| cred.paging.as_ref().and_then(|p| p.issue))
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
        self.start_observed(space_id, args, dir, path, Arc::default())
            .await
    }

    async fn start_observed(
        &self,
        space_id: &str,
        args: &StartArgs,
        dir: &File,
        path: &Path,
        observation: Arc<TaskObservation>,
    ) -> Result<StartResult, String> {
        if !wire::valid_space_id(space_id) {
            return Err("the job doesn't name a valid Space".into());
        }
        admit(&mut lock(&self.shared.table), &args.task_id, space_id)?;
        let mut cmd = platform::task_command(&args.command, dir, path);
        cmd.stdin(if cfg!(unix) {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        // Spawned here, on a runtime worker thread (never a blocking-pool
        // thread that may exit). From here until the supervisor owns the
        // child there is no await: nothing can be cancelled in between.
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("couldn't start the shell ({:?})", e.kind()))?;
        let Ok(tree) = platform::Tree::new(&child) else {
            // Dropping it kills the shell (`kill_on_drop`); Tokio reaps it.
            let _ = child.start_kill();
            return Err("couldn't contain the command's processes; nothing was run".into());
        };
        let proc = proc_record(&tree);
        // Unix: without the group's identity a crash couldn't clean it up.
        if cfg!(unix) && proc.is_none() {
            platform::kill_before_wait(&mut child, &tree);
            let _ = child.wait().await;
            return Err(
                "couldn't record the command's process for crash cleanup; nothing was left \
                 running"
                    .into(),
            );
        }
        let out = Arc::new(Mutex::new(Ring::default()));
        let (stop_tx, stop_rx) = watch::channel(None);
        let (done_tx, mut done_rx) = watch::channel(None);
        let started_at = now_ms();
        let registered = {
            let mut t = lock(&self.shared.table);
            match admit(&mut t, &args.task_id, space_id) {
                Err(e) => Err(e),
                Ok(()) => {
                    t.tasks.insert(
                        args.task_id.clone(),
                        Task {
                            space_id: space_id.to_owned(),
                            started_at,
                            out: out.clone(),
                            running_ack: None,
                            terminal_confirmed: false,
                            end: None,
                            stop: stop_tx,
                            done: done_rx.clone(),
                            forget_on_end: false,
                            registration: None,
                        },
                    );
                    Ok(())
                }
            }
        };
        if let Err(e) = registered {
            platform::kill_before_wait(&mut child, &tree);
            let _ = child.wait().await;
            return Err(e);
        }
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
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(supervise(
            self.shared.clone(),
            Supervised {
                id: args.task_id.clone(),
                proc,
                child,
                tree,
                observation: observation.clone(),
                stop: stop_rx,
                done: done_tx,
                readers,
                ready: ready_tx,
            },
        ));
        self.shared.wake.notify_one();
        // Acknowledged only once its crash record is saved.
        let generation = match ready_rx.await {
            Ok(Ok(generation)) => generation,
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("lost track of the task while starting it".into()),
        };
        let _ = tokio::time::timeout(wire::START_WAIT, done_rx.wait_for(Option::is_some)).await;
        let t = lock(&self.shared.table);
        let ring = lock(&out);
        let running = t
            .tasks
            .get(&args.task_id)
            .is_some_and(|task| task.end.is_none())
            && done_rx.borrow().is_none()
            && done_rx.has_changed().is_ok();
        let (state, exit_code, signal) = start_exit(&observation, running)?;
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
        self.shared.closing.store(true, Ordering::Release);
        self.shared.stop_everything(SHUTTING_DOWN);
    }

    /// Stop every task (`runner_shutdown`), wait for their supervisors (at
    /// most about 8 s) and attempt the final report (at most 5 s).
    /// `true` confirms local process cleanup, not report delivery.
    pub async fn shutdown(&self) -> bool {
        self.shutdown_with(SHUTDOWN_WAIT, LAST_REPORT_WAIT).await
    }

    async fn shutdown_with(&self, wait: Duration, report_wait: Duration) -> bool {
        self.shared.closing.store(true, Ordering::Release);
        let dones = self.shared.stop_everything(SHUTTING_DOWN);
        let deadline = tokio::time::Instant::now() + wait;
        let final_deadline = deadline + report_wait;
        // Cancel the ordinary request before taking its credential lock.
        // A cancelled HTTP request may still reach the server; instance
        // fencing is the server's job, not this ordering.
        self.stop_channel().await;
        let mut confirmed = true;
        for mut d in dones {
            confirmed &= matches!(
                tokio::time::timeout_at(deadline, d.wait_for(Option::is_some)).await,
                Ok(Ok(result)) if *result == Some(true)
            );
        }
        confirmed &= !self.shared.unconfirmed.load(Ordering::Acquire);
        // A replacement may itself be stopped before activation. It must
        // not put even an empty final report ahead of its predecessor.
        if self
            .gate
            .iter()
            .any(|g| g.borrow().is_none() && g.has_changed().is_ok())
        {
            return confirmed;
        }
        let final_deadline = final_deadline.min(tokio::time::Instant::now() + report_wait);
        let _ = tokio::time::timeout_at(final_deadline, async {
            // Complete any outstanding exact page, then send a snapshot
            // whose cutoff was frozen after the stop. A failed report does
            // not change the separate local process confirmation.
            let target = {
                let cred = lock(&self.shared.cred);
                cred.paging.as_ref().map(|p| {
                    p.completed
                        + if lock(&self.shared.table).scan.is_some() {
                            2
                        } else {
                            1
                        }
                })
            };
            loop {
                let step = self.shared.exchange_once(true, true).await;
                let Some(target) = target else { break };
                let done = {
                    let cred = lock(&self.shared.cred);
                    cred.token.is_none()
                        || cred.paging.as_ref().is_none_or(|p| p.completed >= target)
                };
                if done {
                    break;
                }
                tokio::time::sleep(if step == Step::Retry {
                    wire::REPORT_EVERY
                } else {
                    Duration::from_millis(40)
                })
                .await;
            }
        })
        .await;
        confirmed
    }

    async fn stop_channel(&self) {
        let channel = lock(&self.channel).take();
        if let Some(c) = channel {
            c.abort();
            let _ = c.await;
        }
    }

    #[cfg(all(test, unix))]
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
