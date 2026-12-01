//! `workspace.shell` for this computer's runner: one command through the
//! platform shell (`/bin/sh -c` on Unix, `cmd.exe /d /s /c` on Windows) in
//! the Space's folder.
//!
//! - The environment is cleared except `PATH`, `HOME` (Windows:
//!   `USERPROFILE`), `LANG`, `TERM=dumb` and `METRO_SPACE_ROOT`. Windows also
//!   keeps `SystemRoot`, `windir`, `ComSpec`, `PATHEXT`, `TEMP` and `TMP`,
//!   without which `cmd.exe` and most programs don't start. No Metro token
//!   is ever passed.
//! - stdout and stderr are each kept up to [`MAX_STREAM_BYTES`], with a note
//!   giving the full size.
//! - The command runs in its own process group (Windows: a job object).
//!   The whole group is killed on timeout, when the server says the job is
//!   over (the run stopped, or the Space's runner changed), when the runner
//!   stops, and once the shell itself exits (so nothing it started keeps
//!   running).
//!
//! The server decides whether a command may run before it queues the job;
//! this module only runs it. Background tasks ([`super::tasks`]) start
//! through the same `platform` shell and process tree.

use std::fs::File;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::watch;

pub const DEFAULT_TIMEOUT_SECS: u64 = 120;
pub const MAX_TIMEOUT_SECS: u64 = 600;
pub const MAX_STREAM_BYTES: usize = 64 * 1024;
/// The server's limit too.
pub const MAX_COMMAND_BYTES: usize = 16 * 1024;
/// How long output is still read after the process group was killed.
const DRAIN: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub command: String,
    pub timeout: Duration,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    command: String,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

/// `{command, timeout_secs?}`.
pub fn parse(args: &Value) -> Result<Request, String> {
    let Some(m) = args.as_object() else {
        return Err("arguments must be a JSON object".into());
    };
    let a: Args = serde_json::from_value(Value::Object(Map::clone(m)))
        .map_err(|e| format!("invalid arguments: {e}"))?;
    if a.command.trim().is_empty() {
        return Err("invalid arguments: `command` is empty".into());
    }
    if a.command.len() > MAX_COMMAND_BYTES {
        return Err(format!(
            "invalid arguments: `command` is longer than {MAX_COMMAND_BYTES} bytes"
        ));
    }
    if a.command.contains('\0') {
        return Err("invalid arguments: `command` contains a NUL character".into());
    }
    let secs = a.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
    if !(1..=MAX_TIMEOUT_SECS).contains(&secs) {
        return Err(format!(
            "invalid arguments: `timeout_secs` must be 1 to {MAX_TIMEOUT_SECS}"
        ));
    }
    Ok(Request {
        command: a.command,
        timeout: Duration::from_secs(secs),
    })
}

#[derive(Default)]
struct Capture {
    kept: Vec<u8>,
    total: u64,
}

/// Read to EOF, keeping at most `cap` bytes in `into`.
async fn capture<R: AsyncRead + Unpin>(mut r: R, cap: usize, into: Arc<Mutex<Capture>>) {
    let mut buf = [0u8; 8192];
    loop {
        let n = match r.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let Ok(mut c) = into.lock() else { return };
        c.total += n as u64;
        let room = cap.saturating_sub(c.kept.len()).min(n);
        c.kept.extend_from_slice(&buf[..room]);
    }
}

fn section(out: &mut String, name: &str, c: &Mutex<Capture>) {
    let c = c.lock().map(|c| {
        (
            String::from_utf8_lossy(&c.kept).into_owned(),
            c.total,
            c.kept.len(),
        )
    });
    let (text, total, kept) = c.unwrap_or_default();
    out.push_str(&format!("--- {name} ---\n"));
    out.push_str(&text);
    if total > kept as u64 {
        out.push_str(&format!(
            "\n[metro-desktop: {name} truncated, {total} bytes total]"
        ));
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
}

enum End {
    Exited(std::process::ExitStatus),
    TimedOut,
    Cancelled,
    Stopped,
    Failed,
}

/// Run `req` in `dir` (its path is `dir_path`). `stop` turning true (or
/// its sender going away) or `cancelled` finishing ends the command.
/// `(ok, output)`: ok when the command ran and exited with 0.
pub async fn run(
    req: &Request,
    dir: &File,
    dir_path: &Path,
    mut stop: watch::Receiver<bool>,
    cancelled: impl std::future::Future<Output = ()>,
) -> (bool, String) {
    let mut cmd = platform::command(&req.command, dir, dir_path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                false,
                format!("workspace.shell: couldn't start the shell ({:?})", e.kind()),
            );
        }
    };
    let tree = match platform::Tree::new(&child) {
        Ok(t) => t,
        Err(_) => {
            let _ = child.kill().await;
            return (
                false,
                "workspace.shell: couldn't contain the command's processes; nothing was run".into(),
            );
        }
    };
    let (out, err) = (
        Arc::<Mutex<Capture>>::default(),
        Arc::<Mutex<Capture>>::default(),
    );
    let readers = [
        child
            .stdout
            .take()
            .map(|s| tokio::spawn(capture(s, MAX_STREAM_BYTES, out.clone()))),
        child
            .stderr
            .take()
            .map(|s| tokio::spawn(capture(s, MAX_STREAM_BYTES, err.clone()))),
    ];
    let end = if *stop.borrow() {
        End::Stopped
    } else {
        tokio::select! {
            s = platform::wait_then_kill_group(&mut child, &tree) => {
                s.map(End::Exited).unwrap_or(End::Failed)
            }
            _ = tokio::time::sleep(req.timeout) => End::TimedOut,
            _ = stop.changed() => End::Stopped,
            _ = cancelled => End::Cancelled,
        }
    };
    // Whatever is still running in the group goes, in every case, while the
    // shell isn't reaped yet (its pid keeps the group id from being reused);
    // then the tree is disarmed so nothing signals that id again.
    let _ = platform::kill_before_wait(&mut child, &tree);
    let _ = child.wait().await;
    for r in readers.into_iter().flatten() {
        let abort = r.abort_handle();
        if tokio::time::timeout(DRAIN, r).await.is_err() {
            abort.abort();
        }
    }
    drop(tree);
    let secs = req.timeout.as_secs();
    let (ok, mut text) = match end {
        End::Exited(s) => (s.success(), format!("exit: {}\n", exit_text(&s))),
        End::TimedOut => (
            false,
            format!("workspace.shell: timed out after {secs}s and was killed\n"),
        ),
        End::Cancelled => (
            false,
            "workspace.shell: the job ended on the server (the run stopped or the Space's \
             runner changed) and the command was killed\n"
                .into(),
        ),
        End::Stopped => (
            false,
            "workspace.shell: stopped because this computer's runner stopped\n".into(),
        ),
        End::Failed => (false, "workspace.shell: lost track of the command\n".into()),
    };
    section(&mut text, "stdout", &out);
    section(&mut text, "stderr", &err);
    (ok, text)
}

fn exit_text(s: &std::process::ExitStatus) -> String {
    if let Some(c) = s.code() {
        return c.to_string();
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = s.signal() {
            return format!("signal {sig}");
        }
    }
    "unknown".into()
}

pub(super) fn keep(cmd: &mut tokio::process::Command, name: &str) {
    if let Some(v) = std::env::var_os(name).filter(|v| !v.is_empty()) {
        cmd.env(name, v);
    }
}

#[cfg(unix)]
pub(super) mod platform {
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::path::Path;

    /// `workspace.shell`: the shell also dies with this runner's thread
    /// (Linux `PR_SET_PDEATHSIG`).
    pub fn command(command: &str, dir: &File, dir_path: &Path) -> tokio::process::Command {
        build(command, dir, dir_path, true)
    }

    /// A background task ([`super::super::tasks`]): the same shell,
    /// environment and process group, without the parent-death signal. A
    /// task must not die with whichever runtime thread spawned it, and after
    /// a crash its group leader has to stay alive so that the next start can
    /// recognise the group (pid and start time) and kill all of it.
    pub fn task_command(command: &str, dir: &File, dir_path: &Path) -> tokio::process::Command {
        // Only the fixed wrapper runs before the runner persists the process
        // identity. EOF (including a runner crash) leaves the command unrun.
        let mut cmd = build(
            "IFS= read -r go && [ \"$go\" = go ] && exec /bin/sh -c \"$1\" </dev/null",
            dir,
            dir_path,
            false,
        );
        cmd.arg("/bin/sh").arg(command);
        cmd
    }

    fn build(
        command: &str,
        dir: &File,
        dir_path: &Path,
        death_signal: bool,
    ) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.arg("-c").arg(command).env_clear();
        match std::env::var_os("PATH").filter(|v| !v.is_empty()) {
            Some(p) => cmd.env("PATH", p),
            None => cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin"),
        };
        super::keep(&mut cmd, "HOME");
        super::keep(&mut cmd, "LANG");
        cmd.env("TERM", "dumb")
            .env("METRO_SPACE_ROOT", dir_path)
            .process_group(0);
        // The working directory is the handle that was opened without
        // following links, not the path looked up again.
        let fd = dir.as_raw_fd();
        // SAFETY: fchdir and prctl are async-signal-safe; nothing allocates.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fchdir(fd) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                if death_signal && libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(not(target_os = "linux"))]
                let _ = death_signal;
                Ok(())
            });
        }
        cmd
    }

    /// The child's process group (its pid, from `process_group(0)`), or 0
    /// once disarmed.
    ///
    /// The group is signalled only while its leader is verified to still be
    /// this process's own unreaped child ([`leader`]): running, or exited
    /// but not yet reaped. Either way its pid, and so the group id, can't
    /// belong to anyone else. The check and the signal can't be separated by
    /// a reap: the leader is reaped only by polling its `Child` in the task
    /// that owns it, and this check and `kill` run synchronously in between.
    /// A leader that is no longer ours (`ECHILD`: already reaped) disarms
    /// the tree; nothing is ever signalled after that.
    pub struct Tree(std::sync::atomic::AtomicI32);

    /// What `waitid(WNOHANG | WNOWAIT)` says about the group leader.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Leader {
        Running,
        /// Exited and not yet reaped: verified, still ours.
        ExitedUnreaped,
        /// No longer our child to wait for (reaped, or an error): never
        /// signal its group.
        NotOurs,
    }

    pub fn leader(pid: libc::pid_t) -> Leader {
        loop {
            // SAFETY: a zeroed siginfo_t is a valid out-parameter.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // SAFETY: waitid on our own child; WNOWAIT leaves it unreaped,
            // WNOHANG doesn't block.
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if r == 0 {
                return if info.si_signo == libc::SIGCHLD {
                    Leader::ExitedUnreaped
                } else {
                    Leader::Running
                };
            }
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return Leader::NotOurs;
            }
        }
    }

    impl Tree {
        pub fn new(child: &tokio::process::Child) -> std::io::Result<Tree> {
            let pg = child
                .id()
                .and_then(|p| libc::pid_t::try_from(p).ok())
                .filter(|p| *p > 1)
                .ok_or_else(|| std::io::Error::other("the command already ended"))?;
            Ok(Tree(std::sync::atomic::AtomicI32::new(pg)))
        }

        /// The process group id, while armed.
        pub fn group(&self) -> Option<libc::pid_t> {
            Some(self.0.load(std::sync::atomic::Ordering::SeqCst)).filter(|p| *p > 1)
        }

        /// Ask the whole group to end (`SIGTERM`).
        pub fn terminate(&self) {
            self.signal(libc::SIGTERM);
        }

        pub fn kill(&self) {
            self.signal(libc::SIGKILL);
        }

        /// Never signal the group again. Call before the leader is reaped:
        /// after reaping, its id may belong to someone else.
        pub fn disarm(&self) {
            self.0.store(0, std::sync::atomic::Ordering::SeqCst);
        }

        fn signal(&self, sig: libc::c_int) -> bool {
            let Some(pg) = self.group() else { return false };
            if leader(pg) == Leader::NotOurs {
                self.disarm();
                return false;
            }
            // SAFETY: the group's leader is our unreaped child (checked just
            // above, with no reap possible in between), so the id is ours.
            (unsafe { libc::kill(-pg, sig) } == 0)
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            self.kill();
        }
    }

    pub fn kill_before_wait(child: &mut tokio::process::Child, tree: &Tree) -> bool {
        let signalled = tree.signal(libc::SIGKILL);
        // `kill` disarms on ownership loss. Do not fall back to signalling
        // the numeric child pid in that case.
        if tree.group().is_some() {
            let _ = child.start_kill();
        }
        tree.disarm();
        signalled
    }

    /// How often an exit is looked for without reaping.
    const EXIT_POLL: std::time::Duration = std::time::Duration::from_millis(100);

    /// Wait for the shell to exit, kill what is left in its group while the
    /// shell is verified unreaped, disarm the tree, then reap it. If the
    /// shell is no longer ours (already reaped), nothing is signalled.
    pub async fn wait_then_kill_group(
        child: &mut tokio::process::Child,
        tree: &Tree,
    ) -> std::io::Result<std::process::ExitStatus> {
        let signalled = if let Some(pg) = tree.group() {
            loop {
                match leader(pg) {
                    Leader::Running => tokio::time::sleep(EXIT_POLL).await,
                    Leader::ExitedUnreaped => break tree.signal(libc::SIGKILL),
                    Leader::NotOurs => break false,
                }
            }
        } else {
            false
        };
        tree.disarm();
        let status = child.wait().await?;
        if signalled {
            Ok(status)
        } else {
            Err(std::io::Error::other(
                "could not confirm process-group cleanup",
            ))
        }
    }

    /// Wait for a task's leader without reaping it, then check its group.
    /// Unlike foreground shell jobs, task shutdown requires confirmation.
    pub async fn wait_then_confirm_task(
        child: &mut tokio::process::Child,
        tree: &Tree,
    ) -> std::io::Result<std::process::ExitStatus> {
        if let Some(pg) = tree.group() {
            while leader(pg) == Leader::Running {
                tokio::time::sleep(EXIT_POLL).await;
            }
        }
        kill_then_confirm_task(child, tree).await
    }

    pub async fn kill_then_confirm_task(
        child: &mut tokio::process::Child,
        tree: &Tree,
    ) -> std::io::Result<std::process::ExitStatus> {
        let Some(pg) = tree.group() else {
            return Err(unconfirmed());
        };
        if !tree.signal(libc::SIGKILL) {
            return Err(unconfirmed());
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        let confirmed = confirm_group(pg, deadline, live_group).await;
        // Reap only after the check. Never revisit this numeric PGID after
        // reaping (not even on a timeout). An unexited child is left with
        // Tokio's kill-on-drop/reaper, but is not reported as confirmed.
        let exited = leader(pg) == Leader::ExitedUnreaped;
        tree.disarm();
        if !exited {
            return Err(unconfirmed());
        }
        let status = child.wait().await?;
        if confirmed {
            Ok(status)
        } else {
            Err(unconfirmed())
        }
    }

    fn unconfirmed() -> std::io::Error {
        std::io::Error::other("could not confirm that the background task's process group stopped")
    }

    async fn confirm_group<F, Fut>(
        pg: libc::pid_t,
        deadline: tokio::time::Instant,
        mut probe: F,
    ) -> bool
    where
        F: FnMut(libc::pid_t) -> Fut,
        Fut: std::future::Future<Output = Option<bool>>,
    {
        let result = tokio::time::timeout_at(deadline, async {
            let mut empty = false;
            loop {
                match leader(pg) {
                    Leader::NotOurs => return false,
                    Leader::Running => {}
                    Leader::ExitedUnreaped => {
                        // SAFETY: reads the group of our still-unreaped child.
                        if unsafe { libc::getpgid(pg) } != pg {
                            return false;
                        }
                        match probe(pg).await {
                            None => return false, // Cannot inspect the full group.
                            Some(true) => empty = false,
                            Some(false) if empty => {
                                // Check ownership again after both scans. Keep
                                // the zombie pinned until the caller reaps it.
                                return leader(pg) == Leader::ExitedUnreaped
                                    && unsafe { libc::getpgid(pg) } == pg;
                            }
                            Some(false) => empty = true,
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await;
        result.unwrap_or(false)
    }

    #[cfg(target_os = "linux")]
    async fn live_group(pg: libc::pid_t) -> Option<bool> {
        // Filesystem walks must not block the shutdown deadline. A timed-out
        // scan's result is discarded; it never has authority to signal.
        tokio::task::spawn_blocking(move || linux_live_group(pg))
            .await
            .ok()
            .flatten()
    }

    #[cfg(not(target_os = "linux"))]
    async fn live_group(_pg: libc::pid_t) -> Option<bool> {
        // No implementation with complete process-group visibility here.
        None
    }

    #[cfg(target_os = "linux")]
    fn linux_live_group(pg: libc::pid_t) -> Option<bool> {
        // Refuse procfs views which can silently omit group members. Check
        // the actual /proc mount ID (there can be stacked procfs mounts).
        let mount = std::fs::File::open("/proc").ok()?;
        let fdinfo =
            std::fs::read_to_string(format!("/proc/self/fdinfo/{}", mount.as_raw_fd())).ok()?;
        let id = fdinfo
            .lines()
            .find_map(|line| line.strip_prefix("mnt_id:"))?
            .trim();
        let info = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
        let info = info
            .lines()
            .find(|line| line.split_whitespace().next() == Some(id))?;
        let (left, right) = info.split_once(" - ")?;
        let mut fs = right.split_whitespace();
        if left.split_whitespace().nth(3)? != "/"
            || fs.next()? != "proc"
            || fs.nth(1)?.split(',').any(|opt| {
                opt.starts_with("hidepid=") && !matches!(opt, "hidepid=0" | "hidepid=off")
            })
        {
            return None;
        }
        // A procfs mounted in an ancestor PID namespace exposes different
        // numeric process and group IDs.
        let own = std::fs::read_link("/proc/self").ok()?;
        if own.to_str()?.parse::<u32>().ok()? != std::process::id() {
            return None;
        }
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let ids = status
            .lines()
            .find_map(|line| line.strip_prefix("NSpid:"))?;
        if ids.split_whitespace().count() != 1 {
            return None;
        }
        for entry in std::fs::read_dir("/proc").ok()? {
            let entry = entry.ok()?;
            if entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
                .is_none()
            {
                continue;
            }
            let stat = match std::fs::read(entry.path().join("stat")) {
                Ok(stat) => stat,
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        || e.raw_os_error() == Some(libc::ESRCH) =>
                {
                    continue;
                }
                Err(_) => return None,
            };
            let rest =
                std::str::from_utf8(&stat[stat.iter().rposition(|b| *b == b')')? + 1..]).ok()?;
            let mut fields = rest.split_whitespace();
            let state = fields.next()?;
            let group: libc::pid_t = fields.nth(1)?.parse().ok()?;
            if group == pg && !matches!(state, "X" | "x") {
                // A zombie thread-group leader with other threads is not
                // enough to prove that the process has stopped.
                if state != "Z" || fields.nth(14)?.parse::<usize>().ok()? != 1 {
                    return Some(true);
                }
            }
        }
        Some(false)
    }

    #[cfg(test)]
    mod task_confirmation_tests {
        use super::*;

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn task_cleanup_checks_a_real_group_before_reaping() {
            let mut child = tokio::process::Command::new("/bin/sh")
                .args(["-c", "sleep 60 & exit 0"])
                .process_group(0)
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let tree = Tree::new(&child).unwrap();
            let pg = tree.group().unwrap();
            while leader(pg) == Leader::Running {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert_eq!(linux_live_group(pg), Some(true), "live child of the shell");
            assert!(
                wait_then_confirm_task(&mut child, &tree)
                    .await
                    .unwrap()
                    .success()
            );
            assert_eq!(leader(pg), Leader::NotOurs);
            assert!(tree.group().is_none());
        }

        #[tokio::test]
        async fn an_exited_leader_is_not_confirmation_while_a_descendant_is_live() {
            let mut child = tokio::process::Command::new("/bin/sh")
                .args(["-c", "exit 0"])
                .process_group(0)
                .spawn()
                .unwrap();
            let pg = child.id().unwrap() as libc::pid_t;
            while leader(pg) == Leader::Running {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert_eq!(leader(pg), Leader::ExitedUnreaped);
            let now = tokio::time::Instant::now();
            let mut probes = 0;
            assert!(
                !confirm_group(pg, now + std::time::Duration::from_millis(70), |_| {
                    probes += 1;
                    std::future::ready(Some(true))
                })
                .await
            );
            assert!(probes > 0);
            assert_eq!(
                leader(pg),
                Leader::ExitedUnreaped,
                "identity remained pinned"
            );
            assert!(
                confirm_group(
                    pg,
                    tokio::time::Instant::now() + std::time::Duration::from_secs(1),
                    |_| { std::future::ready(Some(false)) }
                )
                .await
            );
            child.wait().await.unwrap();
            assert!(
                !confirm_group(
                    pg,
                    tokio::time::Instant::now() + std::time::Duration::from_secs(1),
                    |_| -> std::future::Ready<Option<bool>> {
                        panic!("must not probe an unowned group")
                    }
                )
                .await
            );
        }
    }
}

#[cfg(windows)]
pub(super) mod platform {
    use std::fs::File;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn command(command: &str, _dir: &File, dir_path: &Path) -> tokio::process::Command {
        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let mut cmd = tokio::process::Command::new(system.join("System32").join("cmd.exe"));
        // `/d`: no AutoRun commands. `/s /c "..."`: the command line as is.
        cmd.raw_arg(format!("/d /s /c \"{command}\""))
            .env_clear()
            .current_dir(dir_path)
            .creation_flags(CREATE_NO_WINDOW);
        for name in [
            "PATH",
            "USERPROFILE",
            "LANG",
            "SystemRoot",
            "windir",
            "ComSpec",
            "PATHEXT",
            "TEMP",
            "TMP",
        ] {
            super::keep(&mut cmd, name);
        }
        cmd.env("TERM", "dumb").env("METRO_SPACE_ROOT", dir_path);
        cmd
    }

    /// A background task: the same as `workspace.shell` (Windows has no
    /// parent-death signal; the job object ends the task if this app dies).
    pub fn task_command(command: &str, dir: &File, dir_path: &Path) -> tokio::process::Command {
        self::command(command, dir, dir_path)
    }

    /// A job object holding the command and everything it starts; closing
    /// it kills them all.
    pub struct Tree(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Tree {}
    unsafe impl Sync for Tree {}

    impl Tree {
        pub fn new(child: &tokio::process::Child) -> std::io::Result<Tree> {
            let Some(process) = child.raw_handle() else {
                return Err(std::io::Error::other("the command already ended"));
            };
            // SAFETY: plain Win32 calls with valid arguments; the handle is
            // owned by the returned `Tree` and closed on drop.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let tree = Tree(job);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                    || AssignProcessToJobObject(job, process as HANDLE) == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(tree)
            }
        }

        pub fn kill(&self) {
            // SAFETY: we own the job handle.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }

        /// Windows has no graceful signal for a process without a console:
        /// the same as [`Tree::kill`].
        pub fn terminate(&self) {
            self.kill();
        }

        pub async fn confirm_empty(&self) -> bool {
            loop {
                let empty = {
                    // SAFETY: initialized output storage and a valid job handle.
                    let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION =
                        unsafe { std::mem::zeroed() };
                    let status = unsafe {
                        QueryInformationJobObject(
                            self.0,
                            JobObjectBasicAccountingInformation,
                            (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                            std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                            std::ptr::null_mut(),
                        )
                    };
                    if status == 0 {
                        return false;
                    }
                    info.ActiveProcesses == 0
                };
                if empty {
                    return true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
    }

    /// Wait for the shell to exit, then end what is left in its job.
    pub async fn wait_then_kill_group(
        child: &mut tokio::process::Child,
        tree: &Tree,
    ) -> std::io::Result<std::process::ExitStatus> {
        let s = child.wait().await;
        tree.kill();
        s
    }

    pub fn kill_before_wait(child: &mut tokio::process::Child, tree: &Tree) -> bool {
        tree.kill();
        let _ = child.start_kill();
        true // The supervisor checks the job's active count after reaping.
    }

    pub async fn wait_then_confirm_task(
        child: &mut tokio::process::Child,
        tree: &Tree,
    ) -> std::io::Result<std::process::ExitStatus> {
        let status = wait_then_kill_group(child, tree).await?;
        if tokio::time::timeout(std::time::Duration::from_secs(2), tree.confirm_empty())
            .await
            .unwrap_or(false)
        {
            Ok(status)
        } else {
            Err(std::io::Error::other(
                "could not confirm job-object cleanup",
            ))
        }
    }

    pub async fn kill_then_confirm_task(
        child: &mut tokio::process::Child,
        tree: &Tree,
    ) -> std::io::Result<std::process::ExitStatus> {
        kill_before_wait(child, tree);
        wait_then_confirm_task(child, tree).await
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            // SAFETY: we own the handle; KILL_ON_JOB_CLOSE ends what's left.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    async fn cmd(command: &str, secs: u64) -> (bool, String) {
        let t = tempfile::tempdir().unwrap();
        let f = super::super::folder::open_dir_path(t.path()).unwrap();
        let (_tx, rx) = watch::channel(false);
        let req = Request {
            command: command.into(),
            timeout: Duration::from_secs(secs),
        };
        run(&req, &f, t.path(), rx, std::future::pending()).await
    }

    #[tokio::test]
    async fn runs_with_exit_code_and_scrubbed_environment() {
        let (ok, out) = cmd("echo %TERM%& exit /b 3", 30).await;
        assert!(!ok);
        assert!(
            out.starts_with("exit: 3\n--- stdout ---\ndumb\r\n"),
            "{out}"
        );
        let (ok, out) = cmd(
            "if defined METRO_SPACE_ROOT (echo set) else (echo unset)",
            30,
        )
        .await;
        assert!(ok && out.contains("set"), "{out}");
        let (_, out) = cmd("if defined USERNAME (echo leaked) else (echo clean)", 30).await;
        assert!(out.contains("clean"), "{out}");
    }

    #[tokio::test]
    async fn timeout_ends_the_job() {
        let started = std::time::Instant::now();
        let (ok, out) = cmd("for /l %i in (0,0,1) do @rem", 1).await;
        assert!(!ok);
        assert!(
            out.starts_with("workspace.shell: timed out after 1s and was killed\n"),
            "{out}"
        );
        assert!(started.elapsed() < Duration::from_secs(15));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;

    fn dir() -> (tempfile::TempDir, File, std::path::PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let p = std::fs::canonicalize(t.path()).unwrap();
        let f = super::super::folder::open_dir_path(&p).unwrap();
        (t, f, p)
    }

    /// `(ok, output, folder)`; the folder lives as long as the guard.
    async fn sh(command: &str, secs: u64) -> (bool, String, Folder) {
        let (t, f, p) = dir();
        let (_tx, rx) = watch::channel(false);
        let req = Request {
            command: command.into(),
            timeout: Duration::from_secs(secs),
        };
        let (ok, out) = run(&req, &f, &p, rx, std::future::pending()).await;
        (ok, out, Folder(t, p))
    }

    struct Folder(#[allow(dead_code)] tempfile::TempDir, std::path::PathBuf);

    impl std::ops::Deref for Folder {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.1
        }
    }

    #[test]
    fn arguments() {
        let r = parse(&json!({"command": "ls"})).unwrap();
        assert_eq!(r.timeout, Duration::from_secs(DEFAULT_TIMEOUT_SECS));
        assert_eq!(
            parse(&json!({"command": "ls", "timeout_secs": 600}))
                .unwrap()
                .timeout,
            Duration::from_secs(600)
        );
        for bad in [
            json!({"command": "ls", "timeout_secs": 601}),
            json!({"command": "ls", "timeout_secs": 0}),
            json!({"command": "ls", "timeout_secs": -1}),
            json!({"command": "  "}),
            json!({"command": "a\u{0}b"}),
            json!({"command": "ls", "cwd": "/"}),
            json!({"command": "x".repeat(MAX_COMMAND_BYTES + 1)}),
            json!({}),
            json!("ls"),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn runs_in_the_folder_with_exit_code() {
        let (ok, out, p) = sh("pwd; echo \"$METRO_SPACE_ROOT\"; echo err >&2; exit 3", 30).await;
        assert!(!ok);
        let pd = p.display().to_string();
        assert_eq!(
            out,
            format!("exit: 3\n--- stdout ---\n{pd}\n{pd}\n--- stderr ---\nerr\n")
        );
        let (ok, out, _) = sh("printf hi", 30).await;
        assert!(ok);
        assert!(out.starts_with("exit: 0\n--- stdout ---\nhi\n"), "{out}");
    }

    #[tokio::test]
    async fn environment_is_scrubbed() {
        let (ok, out, _) = sh("env", 30).await;
        assert!(ok, "{out}");
        let allowed = [
            "PATH",
            "HOME",
            "LANG",
            "TERM",
            "METRO_SPACE_ROOT",
            // Set by the shell itself.
            "PWD",
            "OLDPWD",
            "SHLVL",
            "_",
        ];
        let body = out.split("--- stdout ---\n").nth(1).unwrap();
        let body = body.split("--- stderr ---").next().unwrap();
        for line in body.lines().filter(|l| !l.is_empty()) {
            let name = line.split('=').next().unwrap();
            assert!(allowed.contains(&name), "unexpected variable {name}");
        }
        assert!(body.contains("TERM=dumb\n"), "{body}");
    }

    #[tokio::test]
    async fn output_is_bounded() {
        let (ok, out, _) = sh("head -c 100000 /dev/zero | tr '\\0' a; echo e >&2", 30).await;
        assert!(ok);
        assert!(
            out.contains("[metro-desktop: stdout truncated, 100000 bytes total]"),
            "{}",
            &out[out.len() - 200..]
        );
        assert!(out.len() < MAX_STREAM_BYTES + 300);
        assert!(out.ends_with("--- stderr ---\ne\n"));
    }

    fn gone(pid: i32) -> bool {
        // SAFETY: signal 0 only checks for existence.
        let r = unsafe { libc::kill(pid, 0) };
        r != 0 || {
            // A zombie still answers; it no longer runs.
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map(|s| s.contains(") Z "))
                .unwrap_or(true)
        }
    }

    async fn wait_gone(pid: i32) {
        for _ in 0..100 {
            if gone(pid) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("process {pid} still runs");
    }

    #[tokio::test]
    async fn timeout_kills_the_whole_group() {
        let started = std::time::Instant::now();
        let (ok, out, p) = sh("sleep 60 & echo $! > bg.pid; echo before; sleep 60", 1).await;
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!ok);
        assert!(
            out.starts_with("workspace.shell: timed out after 1s and was killed\n"),
            "{out}"
        );
        assert!(out.contains("before\n"), "{out}");
        let pid: i32 = std::fs::read_to_string(p.join("bg.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        wait_gone(pid).await;
    }

    #[tokio::test]
    async fn the_group_is_killed_before_the_shell_is_reaped_then_disarmed() {
        let (_t, f, p) = dir();
        let mut cmd = platform::command("sleep 60 & echo $! > bg.pid; exit 5", &f, &p);
        let mut child = cmd.spawn().unwrap();
        let tree = platform::Tree::new(&child).unwrap();
        let pg = tree.group().unwrap();
        let s = platform::wait_then_kill_group(&mut child, &tree)
            .await
            .unwrap();
        assert_eq!(s.code(), Some(5));
        // Disarmed: a later kill or drop signals nothing (the id may be
        // reused once reaped).
        assert_eq!(tree.group(), None);
        let pid: i32 = std::fs::read_to_string(p.join("bg.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        wait_gone(pid).await;
        assert!(pg > 1);
    }

    #[tokio::test]
    async fn a_leader_that_is_not_ours_is_never_signalled() {
        let (_t, f, p) = dir();
        // Exited, not reaped: verified ours.
        let mut child = platform::command("exit 0", &f, &p).spawn().unwrap();
        let tree = platform::Tree::new(&child).unwrap();
        let pg = tree.group().unwrap();
        for _ in 0..100 {
            if platform::leader(pg) == platform::Leader::ExitedUnreaped {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(platform::leader(pg), platform::Leader::ExitedUnreaped);
        // Reaped behind the tree's back: no longer ours, so a kill signals
        // nothing and disarms it.
        child.wait().await.unwrap();
        assert_eq!(platform::leader(pg), platform::Leader::NotOurs);
        tree.kill();
        assert_eq!(tree.group(), None);
        // A running one is ours.
        let mut child = platform::command("sleep 60", &f, &p).spawn().unwrap();
        let tree = platform::Tree::new(&child).unwrap();
        assert_eq!(
            platform::leader(tree.group().unwrap()),
            platform::Leader::Running
        );
        let s = platform::wait_then_kill_group(&mut child, &tree);
        tree.kill();
        let s = s.await.unwrap();
        assert!(!s.success());
    }

    #[tokio::test]
    async fn background_leftovers_are_killed_when_the_shell_exits() {
        let started = std::time::Instant::now();
        let (ok, out, p) = sh("sleep 60 & echo $! > bg.pid; echo done", 30).await;
        assert!(started.elapsed() < Duration::from_secs(10), "{out}");
        assert!(ok, "{out}");
        let pid: i32 = std::fs::read_to_string(p.join("bg.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        wait_gone(pid).await;
    }

    #[tokio::test]
    async fn stopping_the_runner_stops_the_command() {
        let (_t, f, p) = dir();
        let (tx, rx) = watch::channel(false);
        let req = Request {
            command: "echo up; sleep 60".into(),
            timeout: Duration::from_secs(60),
        };
        let started = std::time::Instant::now();
        let job = tokio::spawn(async move { run(&req, &f, &p, rx, std::future::pending()).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        tx.send(true).unwrap();
        let (ok, out) = job.await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!ok);
        assert!(out.starts_with("workspace.shell: stopped"), "{out}");
    }

    #[tokio::test]
    async fn a_job_ended_on_the_server_is_killed() {
        let (_t, f, p) = dir();
        let (_tx, rx) = watch::channel(false);
        let req = Request {
            command: "sleep 60 & echo $! > bg.pid; sleep 60".into(),
            timeout: Duration::from_secs(60),
        };
        let started = std::time::Instant::now();
        let cancel = tokio::time::sleep(Duration::from_millis(300));
        let (ok, out) = run(&req, &f, &p, rx, cancel).await;
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!ok);
        assert!(
            out.starts_with("workspace.shell: the job ended on the server"),
            "{out}"
        );
        let pid: i32 = std::fs::read_to_string(p.join("bg.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        wait_gone(pid).await;
    }
}
