//! Subprocess execution for operator-defined argv, on the host or inside an
//! opt-in docker sandbox.
//!
//! - argv is executed directly (`execve`), never through a shell.
//! - The environment is cleared; only a small non-secret allowlist is passed.
//! - Host children run in their own process group with `PR_SET_PDEATHSIG`,
//!   and timeouts kill the whole group.
//! - Docker children are `docker run --rm` with a unique container name; on
//!   timeout/abort the container is force-removed (`docker rm -f`) before the
//!   client process group is killed. There is never a fallback to the host.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::config::{DockerSandbox, Sandbox};

/// Non-secret variables passed to host-mode tool processes.
pub const HOST_ENV_ALLOWLIST: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "TMPDIR",
];

/// Variables passed to the *docker CLI* (runner side, never into the
/// container): needed to reach the daemon the operator configured.
pub const DOCKER_CLI_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "DOCKER_HOST",
    "DOCKER_CONTEXT",
    "DOCKER_CONFIG",
    "DOCKER_CERT_PATH",
    "DOCKER_TLS_VERIFY",
    "XDG_RUNTIME_DIR",
];

pub const CONTAINER_WORKDIR: &str = "/workspace";
pub const MAX_CAPTURE_BYTES: usize = 256 * 1024;
const DOCKER_RM_TIMEOUT: Duration = Duration::from_secs(30);

static CONTAINER_SEQ: AtomicU64 = AtomicU64::new(0);

/// Variables a `workspace.shell` command keeps from the runner's own
/// environment. `TERM=dumb` and `METRO_SPACE_ROOT` are added.
pub const SHELL_ENV_ALLOWLIST: &[&str] = &["PATH", "HOME", "LANG"];
/// Bound on each of a shell command's stdout and stderr.
pub const SHELL_CAPTURE_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub enum ExecError {
    Spawn(String),
    TimedOut,
    Shutdown,
    Cancelled,
    Io(io::Error),
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecError::Spawn(m) => write!(f, "failed to start process: {m}"),
            ExecError::TimedOut => f.write_str("process timed out and was killed"),
            ExecError::Shutdown => f.write_str("runner is shutting down; process was killed"),
            ExecError::Cancelled => f.write_str(
                "the server cancelled the job (run stopped or runner changed); process was killed",
            ),
            ExecError::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for ExecError {}

/// A command ready to spawn, plus what's needed to tear it down.
#[derive(Debug)]
pub struct Prepared {
    pub command: Command,
    pub container: Option<ContainerRef>,
}

#[derive(Debug, Clone)]
pub struct ContainerRef {
    pub docker_bin: String,
    pub name: String,
}

/// A full immutable Docker ID. A name or shortened ID cannot be used for
/// a background task's lifecycle operations.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct ContainerId(String);

impl TryFrom<String> for ContainerId {
    type Error = &'static str;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            Ok(Self(s))
        } else {
            Err("expected a full Docker container ID")
        }
    }
}

impl ContainerId {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

fn filtered_env(allow: &[&str]) -> BTreeMap<String, String> {
    allow
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
        .collect()
}

/// Build the command for `argv`. `interactive` keeps stdin open (MCP).
pub fn prepare(
    argv: &[String],
    workspace: &Path,
    sandbox: &Sandbox,
    interactive: bool,
) -> Result<Prepared, ExecError> {
    prepare_with_env(argv, &BTreeMap::new(), workspace, sandbox, interactive)
}

/// [`prepare`] plus literal variables from the runner config (an MCP
/// server's `env`). On the host they are added to the cleared environment.
/// With docker their values go only into the docker CLI's own environment
/// and the container gets `--env NAME`, so no value is on any command line.
pub fn prepare_with_env(
    argv: &[String],
    extra: &BTreeMap<String, String>,
    workspace: &Path,
    sandbox: &Sandbox,
    interactive: bool,
) -> Result<Prepared, ExecError> {
    let Some((exe, args)) = argv.split_first() else {
        return Err(ExecError::Spawn("empty argv".into()));
    };
    match sandbox {
        Sandbox::None => {
            let mut c = Command::new(exe);
            c.args(args)
                .current_dir(workspace)
                .env_clear()
                .envs(filtered_env(HOST_ENV_ALLOWLIST))
                .envs(extra);
            Ok(Prepared {
                command: c,
                container: None,
            })
        }
        Sandbox::Docker(d) => {
            let name = container_name();
            let mut c = Command::new(&d.docker_bin);
            c.env_clear().envs(filtered_env(DOCKER_CLI_ENV_ALLOWLIST));
            // The docker CLI's cwd is irrelevant to the container; use "/".
            c.current_dir("/");
            let mut a = docker_run_args(d, &name, workspace, exe, args, interactive)?;
            if !extra.is_empty() {
                // Before `--entrypoint exe image args…`.
                let at = a
                    .iter()
                    .position(|x| x == "--entrypoint")
                    .expect("docker args have an entrypoint");
                let names = extra.keys().flat_map(|k| ["--env".to_owned(), k.clone()]);
                a.splice(at..at, names);
                c.envs(extra);
            }
            c.args(a);
            Ok(Prepared {
                command: c,
                container: Some(ContainerRef {
                    docker_bin: d.docker_bin.clone(),
                    name,
                }),
            })
        }
    }
}

/// `/bin/sh -c command` for `workspace.shell`, in `workspace`. The only
/// place the runner uses a shell. On the host it runs as the runner user
/// with a minimal environment; with docker it runs in the locked-down
/// container with only `workspace` mounted, read-write.
pub fn prepare_shell(
    command: &str,
    workspace: &Path,
    sandbox: &Sandbox,
) -> Result<Prepared, ExecError> {
    prepare_sh(command, workspace, sandbox, false, &[])
}

/// A background task's command (`workspace.task_start`): exactly as
/// [`prepare_shell`], except that a docker container gets network access
/// (the daemon's default network; owner decision, design §9 Q6) and the
/// labels `dev.metro.task=<task_id>` and `dev.metro.runner.instance=<instance>`
/// so a later runner start can find it after a crash.
pub fn prepare_task(
    command: &str,
    workspace: &Path,
    sandbox: &Sandbox,
    task_id: &str,
    instance: &str,
) -> Result<Prepared, ExecError> {
    let labels = [
        format!("{TASK_LABEL}={task_id}"),
        format!("{INSTANCE_LABEL}={instance}"),
    ];
    prepare_sh(command, workspace, sandbox, true, &labels)
}

/// The label naming a task container's task.
pub const TASK_LABEL: &str = "dev.metro.task";
/// The label naming the runner instance that started a task container.
pub const INSTANCE_LABEL: &str = "dev.metro.runner.instance";

fn prepare_sh(
    command: &str,
    workspace: &Path,
    sandbox: &Sandbox,
    network: bool,
    labels: &[String],
) -> Result<Prepared, ExecError> {
    let args = ["-c".to_owned(), command.to_owned()];
    match sandbox {
        Sandbox::None => {
            let mut c = Command::new("/bin/sh");
            c.args(args)
                .current_dir(workspace)
                .env_clear()
                .envs(filtered_env(SHELL_ENV_ALLOWLIST))
                .env("TERM", "dumb")
                .env("METRO_SPACE_ROOT", workspace);
            Ok(Prepared {
                command: c,
                container: None,
            })
        }
        Sandbox::Docker(d) => {
            let name = container_name();
            let mut c = Command::new(&d.docker_bin);
            c.env_clear().envs(filtered_env(DOCKER_CLI_ENV_ALLOWLIST));
            c.current_dir("/");
            let mut docker = docker_args(
                d,
                &name,
                workspace,
                "/bin/sh",
                &args,
                Mount {
                    interactive: false,
                    writable: true,
                    network,
                    env: &["TERM=dumb", "METRO_SPACE_ROOT=/workspace"],
                    labels,
                },
            )?;
            if network {
                // Only tasks use the daemon's default network. They create
                // first and wait for a second durable release before start.
                docker[0] = "create".into();
            }
            c.args(docker);
            Ok(Prepared {
                command: c,
                container: Some(ContainerRef {
                    docker_bin: d.docker_bin.clone(),
                    name,
                }),
            })
        }
    }
}

fn container_name() -> String {
    format!(
        "metro-runner-{}-{}-{:08x}",
        std::process::id(),
        CONTAINER_SEQ.fetch_add(1, Ordering::Relaxed),
        crate::util::random_u64() as u32
    )
}

/// How a sandbox container gets its workspace and environment.
pub struct Mount<'a> {
    pub interactive: bool,
    /// Only `workspace.shell` and background tasks mount the Space root
    /// read-write.
    pub writable: bool,
    /// Only background tasks get a network (the docker daemon's default);
    /// every other container runs with `--network=none`.
    pub network: bool,
    pub env: &'a [&'a str],
    /// Extra `key=value` labels (background tasks).
    pub labels: &'a [String],
}

/// The exact `docker run` argument list. Public for tests/docs. Fails when
/// `workspace` can't be one `--mount` value (see [`docker_args`]).
pub fn docker_run_args(
    d: &DockerSandbox,
    name: &str,
    workspace: &Path,
    exe: &str,
    args: &[String],
    interactive: bool,
) -> Result<Vec<String>, ExecError> {
    docker_args(
        d,
        name,
        workspace,
        exe,
        args,
        Mount {
            interactive,
            writable: false,
            network: false,
            env: &[],
            labels: &[],
        },
    )
}

/// `docker run` arguments mounting only `workspace`. Fails closed when the
/// path isn't UTF-8 or holds `,`, `"` or a control character: inside the
/// comma-separated `--mount` value such a path could add options, a second
/// `source=` among them, and mount another folder.
pub fn docker_args(
    d: &DockerSandbox,
    name: &str,
    workspace: &Path,
    exe: &str,
    args: &[String],
    mount: Mount<'_>,
) -> Result<Vec<String>, ExecError> {
    if !metro_runner_ext::chosen::mount_safe(workspace) {
        return Err(ExecError::Spawn(
            "the folder's path can't be passed safely to the docker sandbox (comma, quote, \
             control character or non-UTF-8)"
                .into(),
        ));
    }
    let interactive = mount.interactive;
    let mut v: Vec<String> = vec!["run".into(), "--rm".into()];
    if interactive {
        v.push("-i".into());
    }
    v.extend(
        [
            "--name",
            name,
            "--label",
            "dev.metro.runner=1",
            "--pull=never",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    for l in mount.labels {
        v.push("--label".into());
        v.push(l.clone());
    }
    if !mount.network {
        v.push("--network=none".into());
    }
    v.extend(
        [
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--ipc=none",
            "--init",
            "--pids-limit",
            &d.pids.to_string(),
            "--memory",
            &d.memory,
            "--memory-swap",
            &d.memory,
            "--cpus",
            &d.cpus,
            "--user",
            &d.user,
            "--tmpfs",
            &format!("/tmp:rw,nosuid,nodev,size={}", d.tmpfs_size),
            "--mount",
            &format!(
                "type=bind,source={},target={CONTAINER_WORKDIR}{}",
                workspace.display(),
                if mount.writable { "" } else { ",readonly" }
            ),
            "--workdir",
            CONTAINER_WORKDIR,
            "--env",
            "HOME=/tmp",
            "--env",
            "TMPDIR=/tmp",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    for e in mount.env {
        v.push("--env".into());
        v.push((*e).to_owned());
    }
    v.extend(["--entrypoint".into(), exe.to_owned(), d.image.clone()]);
    v.extend(args.iter().cloned());
    Ok(v)
}

/// Owns a spawned child; kills it (and its container) on drop unless reaped.
pub struct ChildGuard {
    child: Child,
    container: Option<ContainerRef>,
    reaped: bool,
}

impl ChildGuard {
    pub fn spawn(mut p: Prepared, stdin: Stdio) -> Result<Self, ExecError> {
        p.command
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        // SAFETY: prctl is async-signal-safe; no allocation in the closure.
        unsafe {
            p.command.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = p
            .command
            .spawn()
            .map_err(|e| ExecError::Spawn(e.to_string()))?;
        Ok(ChildGuard {
            child,
            container: p.container,
            reaped: false,
        })
    }

    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let r = self.child.try_wait()?;
        if r.is_some() {
            self.reaped = true;
        }
        Ok(r)
    }

    /// Wait until `deadline`, polling the shutdown flag.
    pub fn wait_until(&mut self, deadline: Instant) -> Result<ExitStatus, ExecError> {
        loop {
            if let Some(s) = self.try_wait().map_err(ExecError::Io)? {
                return Ok(s);
            }
            if crate::shutdown_requested() {
                self.terminate();
                return Err(ExecError::Shutdown);
            }
            if crate::job_cancelled() {
                self.terminate();
                return Err(ExecError::Cancelled);
            }
            if Instant::now() >= deadline {
                self.terminate();
                return Err(ExecError::TimedOut);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Force-stop: remove the container (if any), then SIGKILL the process
    /// group and reap.
    pub fn terminate(&mut self) {
        if self.reaped {
            return;
        }
        if let Some(c) = &self.container {
            force_remove_container(c);
        }
        let pid = self.child.id() as libc::pid_t;
        // SAFETY: signalling our own child's process group.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.reaped = true;
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// `docker rm -f <name>`, bounded in time. Best effort; logs on failure.
pub fn force_remove_container(c: &ContainerRef) {
    docker_cli(&c.docker_bin, &["rm", "-f", &c.name], DOCKER_RM_TIMEOUT);
}

fn task_container_absent(docker: &str, id: &ContainerId) -> bool {
    let filter = format!("id={}", id.as_str());
    docker_cli(
        docker,
        &["ps", "-aq", "--filter", &filter],
        DOCKER_RM_TIMEOUT,
    )
    .is_some_and(|out| out.is_empty())
}

/// Read-only discovery for pre-ID journals and interrupted creates. A
/// same-name replacement with different labels is not ours.
pub(crate) fn discover_task_container(
    c: &ContainerRef,
    instance: &str,
    task: &str,
) -> Option<ContainerId> {
    const FORMAT: &str = "{{.Id}} {{.Name}} {{index .Config.Labels \"dev.metro.runner.instance\"}} {{index .Config.Labels \"dev.metro.task\"}}";
    let out = docker_cli(
        &c.docker_bin,
        &["inspect", "--type=container", "--format", FORMAT, &c.name],
        DOCKER_RM_TIMEOUT,
    )?;
    let out = std::str::from_utf8(&out).ok()?;
    let mut parts = out.split_ascii_whitespace();
    let id = ContainerId::try_from(parts.next()?.to_owned()).ok()?;
    if parts.next() != Some(format!("/{}", c.name).as_str())
        || parts.next() != Some(instance)
        || parts.next() != Some(task)
        || parts.next().is_some()
    {
        return None;
    }
    Some(id)
}

/// Only call once the ID is durable. Check absence even when an earlier
/// remove may have succeeded; daemon/transport failure never means absent.
pub(crate) fn remove_task_container(docker: &str, id: &ContainerId) -> bool {
    if task_container_absent(docker, id) {
        return true;
    }
    docker_cli(docker, &["rm", "-f", id.as_str()], DOCKER_RM_TIMEOUT);
    task_container_absent(docker, id)
}

pub(crate) fn stop_task_container(docker: &str, id: &ContainerId, grace: Duration) {
    let secs = grace.as_secs().max(1).to_string();
    docker_cli(
        docker,
        &["stop", "-t", &secs, id.as_str()],
        grace + DOCKER_RM_TIMEOUT,
    );
}

/// Run the docker CLI with `args` (no shell, its own environment
/// allowlist), bounded by `timeout`. Returns its stdout (at most 64 KiB)
/// when it exited successfully.
pub fn docker_cli(docker_bin: &str, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    let what = format!("docker {}", args.first().copied().unwrap_or(""));
    let mut cmd = Command::new(docker_bin);
    cmd.env_clear()
        .envs(filtered_env(DOCKER_CLI_ENV_ALLOWLIST))
        .args(args)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut ch = match cmd.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            eprintln!("metro-runner: warning: could not run {what}: {e}");
            return None;
        }
    };
    use std::os::fd::AsRawFd;
    let mut pipe = ch.stdout.take().expect("piped");
    let fd = pipe.as_raw_fd();
    // SAFETY: this is the parent's read end of a pipe we own.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
        let _ = ch.kill();
        let _ = ch.wait();
        return None;
    }
    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let mut status = None;
    let mut eof = false;
    let mut owns_child = true;
    loop {
        if !eof {
            let mut buf = [0; 8192];
            match pipe.read(&mut buf) {
                Ok(0) => eof = true,
                Ok(n) if output.len() + n <= 64 * 1024 => output.extend_from_slice(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                _ => break,
            }
        }
        if status.is_none() {
            status = match ch.try_wait() {
                Ok(status) => status,
                Err(_) => {
                    owns_child = false;
                    break;
                }
            };
        }
        if eof && let Some(status) = status {
            return status.success().then_some(output);
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if status.is_none() && owns_child {
        let _ = ch.kill();
        let _ = ch.wait();
    }
    eprintln!("metro-runner: warning: {what} did not provide a complete result");
    None
}

/// Reads a stream to EOF, keeping at most `cap` bytes; reports the total.
pub fn spawn_capture<R: Read + Send + 'static>(mut r: R, cap: usize) -> Receiver<(Vec<u8>, u64)> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut total: u64 = 0;
        let mut buf = [0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    total += n as u64;
                    let room = cap.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = tx.send((kept, total));
    });
    rx
}

fn collect(rx: &Receiver<(Vec<u8>, u64)>, wait: Duration) -> (Vec<u8>, u64) {
    // A daemonized grandchild could hold the pipe open; don't wait forever.
    rx.recv_timeout(wait).unwrap_or_default()
}

#[derive(Debug)]
pub struct Completed {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stdout_total: u64,
    pub stderr: Vec<u8>,
    pub stderr_total: u64,
}

/// What a command printed, kept even when it was killed.
#[derive(Debug, Default)]
pub struct Captured {
    pub stdout: Vec<u8>,
    pub stdout_total: u64,
    pub stderr: Vec<u8>,
    pub stderr_total: u64,
}

/// Run a non-interactive command to completion with a timeout.
pub fn run_bounded(p: Prepared, timeout: Duration) -> Result<Completed, ExecError> {
    let (status, c) = run_capped(p, timeout, MAX_CAPTURE_BYTES)?;
    Ok(Completed {
        status: status?,
        stdout: c.stdout,
        stdout_total: c.stdout_total,
        stderr: c.stderr,
        stderr_total: c.stderr_total,
    })
}

/// Like [`run_bounded`], keeping at most `cap` bytes of each stream, and
/// the output so far when the wait fails (timeout, cancel, shutdown). The
/// outer error is a failure to start.
pub fn run_capped(
    p: Prepared,
    timeout: Duration,
    cap: usize,
) -> Result<(Result<ExitStatus, ExecError>, Captured), ExecError> {
    let mut g = ChildGuard::spawn(p, Stdio::null())?;
    let out = spawn_capture(g.child_mut().stdout.take().expect("piped"), cap);
    let err = spawn_capture(g.child_mut().stderr.take().expect("piped"), cap);
    let status = g.wait_until(Instant::now() + timeout);
    let (stdout, stdout_total) = collect(&out, Duration::from_secs(2));
    let (stderr, stderr_total) = collect(&err, Duration::from_secs(2));
    Ok((
        status,
        Captured {
            stdout,
            stdout_total,
            stderr,
            stderr_total,
        },
    ))
}

/// Line-oriented interactive process (used for stdio MCP).
pub struct Interactive {
    pub guard: ChildGuard,
    writer: Option<SyncSender<Vec<u8>>>,
    writer_handle: Option<JoinHandle<()>>,
    lines: Receiver<io::Result<String>>,
    stderr: Receiver<(Vec<u8>, u64)>,
}

pub enum LineRecv {
    Line(String),
    Eof,
    TimedOut,
    Shutdown,
    Err(String),
}

impl Interactive {
    pub fn spawn(p: Prepared, max_line: usize) -> Result<Self, ExecError> {
        let mut guard = ChildGuard::spawn(p, Stdio::piped())?;
        let stdin = guard.child_mut().stdin.take().expect("piped");
        let stdout = guard.child_mut().stdout.take().expect("piped");
        let stderr = spawn_capture(guard.child_mut().stderr.take().expect("piped"), 64 * 1024);

        // Writes happen on their own thread so a peer that stops reading can
        // never block the runner past its deadline.
        let (wtx, wrx) = mpsc::sync_channel::<Vec<u8>>(8);
        let writer_handle = std::thread::spawn(move || writer_loop(stdin, wrx));

        // Bounded channel gives backpressure against a flooding peer.
        let (ltx, lrx) = mpsc::sync_channel(16);
        std::thread::spawn(move || reader_loop(stdout, ltx, max_line));

        Ok(Interactive {
            guard,
            writer: Some(wtx),
            writer_handle: Some(writer_handle),
            lines: lrx,
            stderr,
        })
    }

    pub fn send_line(&mut self, mut line: Vec<u8>) -> Result<(), String> {
        line.push(b'\n');
        match &self.writer {
            Some(w) => w.send(line).map_err(|_| "peer stdin closed".to_string()),
            None => Err("stdin already closed".into()),
        }
    }

    pub fn recv_line(&self, deadline: Instant) -> LineRecv {
        loop {
            if crate::shutdown_requested() {
                return LineRecv::Shutdown;
            }
            let now = Instant::now();
            if now >= deadline {
                return LineRecv::TimedOut;
            }
            match self
                .lines
                .recv_timeout((deadline - now).min(Duration::from_millis(100)))
            {
                Ok(Ok(l)) => return LineRecv::Line(l),
                Ok(Err(e)) => return LineRecv::Err(e.to_string()),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return LineRecv::Eof,
            }
        }
    }

    /// Close stdin and give the process `grace` to exit on its own, then kill.
    pub fn shutdown(mut self, grace: Duration) -> String {
        self.writer.take();
        if let Some(h) = self.writer_handle.take() {
            let _ = h.join();
        }
        let deadline = Instant::now() + grace;
        loop {
            match self.guard.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline && !crate::shutdown_requested() => {
                    std::thread::sleep(Duration::from_millis(25))
                }
                _ => {
                    self.guard.terminate();
                    break;
                }
            }
        }
        self.stderr_tail()
    }

    pub fn stderr_tail(&self) -> String {
        match self.stderr.recv_timeout(Duration::from_millis(500)) {
            Ok((b, _)) => crate::util::lossy(&b),
            Err(_) => String::new(),
        }
    }
}

fn writer_loop(mut stdin: ChildStdin, rx: Receiver<Vec<u8>>) {
    for msg in rx {
        if stdin.write_all(&msg).and_then(|_| stdin.flush()).is_err() {
            return;
        }
    }
    // Dropping stdin closes the pipe (EOF for the peer).
}

fn reader_loop<R: Read>(r: R, tx: SyncSender<io::Result<String>>, max_line: usize) {
    let mut reader = BufReader::new(r);
    loop {
        let mut buf = Vec::new();
        let n = match (&mut reader)
            .take(max_line as u64 + 1)
            .read_until(b'\n', &mut buf)
        {
            Ok(n) => n,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        if n == 0 {
            return;
        }
        if buf.len() > max_line && buf.last() != Some(&b'\n') {
            let _ = tx.send(Err(io::Error::other(format!(
                "line exceeds {max_line} bytes"
            ))));
            return;
        }
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        if buf.is_empty() {
            continue;
        }
        let line = match String::from_utf8(buf) {
            Ok(s) => s,
            Err(_) => {
                let _ = tx.send(Err(io::Error::other("non-UTF-8 output")));
                return;
            }
        };
        if tx.send(Ok(line)).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Vec<String> {
        // Tests only: the production path never uses a shell. Using one here
        // is the simplest way to create specific child behaviour.
        vec!["/bin/sh".into(), "-c".into(), script.into()]
    }

    #[test]
    fn runs_in_workspace_with_clean_env() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        // SAFETY: test-only; set before spawning, single var.
        unsafe { std::env::set_var("METRO_RUNNER_TOKEN", "leak-me") };
        let p = prepare(&sh("pwd; env"), ws.path(), &Sandbox::None, false).unwrap();
        let c = run_bounded(p, Duration::from_secs(10)).unwrap();
        let out = String::from_utf8(c.stdout).unwrap();
        assert!(c.status.success());
        assert!(
            out.starts_with(&format!("{}\n", ws.path().display())),
            "{out}"
        );
        assert!(
            !out.contains("leak-me"),
            "token leaked into child env: {out}"
        );
        assert!(!out.contains("METRO_"), "{out}");
    }

    #[test]
    fn argv_is_not_shell_interpreted() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let argv = vec![
            "/bin/echo".to_string(),
            "$(id); rm -rf /".to_string(),
            "`x`".to_string(),
        ];
        let p = prepare(&argv, ws.path(), &Sandbox::None, false).unwrap();
        let c = run_bounded(p, Duration::from_secs(10)).unwrap();
        assert_eq!(
            String::from_utf8(c.stdout).unwrap(),
            "$(id); rm -rf / `x`\n"
        );
    }

    #[test]
    fn timeout_kills_process_group() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let marker = ws.path().join("pid");
        let script = format!("sleep 30 & echo $! > {}; wait", marker.display());
        let p = prepare(&sh(&script), ws.path(), &Sandbox::None, false).unwrap();
        let t = Instant::now();
        let r = run_bounded(p, Duration::from_millis(500));
        assert!(matches!(r, Err(ExecError::TimedOut)));
        assert!(t.elapsed() < Duration::from_secs(5));
        let pid: i32 = std::fs::read_to_string(&marker)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        // The background grandchild must be gone too (ESRCH), or a zombie
        // already reparented and reaped by init.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        let zombie = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|s| s.contains(") Z "))
            .unwrap_or(true);
        assert!(!alive || zombie, "grandchild {pid} survived timeout");
    }

    #[test]
    fn capture_is_bounded() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let p = prepare(
            &sh("head -c 1000000 /dev/zero"),
            ws.path(),
            &Sandbox::None,
            false,
        )
        .unwrap();
        let c = run_bounded(p, Duration::from_secs(10)).unwrap();
        assert_eq!(c.stdout.len(), MAX_CAPTURE_BYTES);
        assert_eq!(c.stdout_total, 1_000_000);
    }

    #[test]
    fn missing_executable_is_spawn_error() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let p = prepare(
            &["/nonexistent/bin".to_string()],
            ws.path(),
            &Sandbox::None,
            false,
        )
        .unwrap();
        assert!(matches!(
            run_bounded(p, Duration::from_secs(5)),
            Err(ExecError::Spawn(_))
        ));
    }

    #[test]
    fn docker_args_are_hardened() {
        let _spawning = crate::test_gate::spawning();
        let d = DockerSandbox {
            docker_bin: "docker".into(),
            image: "img@sha256:0000000000000000000000000000000000000000000000000000000000000000"
                .into(),
            memory: "512m".into(),
            cpus: "1".into(),
            pids: 64,
            user: "65534:65534".into(),
            tmpfs_size: "64m".into(),
        };
        let a =
            docker_run_args(&d, "n", Path::new("/w"), "cargo", &["check".into()], false).unwrap();
        let j = a.join(" ");
        for must in [
            "--rm",
            "--pull=never",
            "--network=none",
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit 64",
            "--memory 512m",
            "--memory-swap 512m",
            "--cpus 1",
            "--user 65534:65534",
            "type=bind,source=/w,target=/workspace,readonly",
            "--entrypoint cargo",
        ] {
            assert!(j.contains(must), "missing {must}: {j}");
        }
        assert!(!j.contains("docker.sock"));
        assert!(!j.contains("--privileged"));
        assert!(!a.contains(&"-i".to_string()));
        // Image comes right before the args, after --entrypoint.
        let img_pos = a.iter().position(|s| s == &d.image).unwrap();
        assert_eq!(&a[img_pos + 1..], &["check".to_string()]);
        assert!(
            docker_run_args(&d, "n", Path::new("/w"), "x", &[], true)
                .unwrap()
                .contains(&"-i".to_string())
        );
    }

    #[test]
    fn a_path_that_could_change_the_mount_is_refused_for_every_container() {
        let d = DockerSandbox {
            docker_bin: "docker".into(),
            image: "img@sha256:0000000000000000000000000000000000000000000000000000000000000000"
                .into(),
            memory: "512m".into(),
            cpus: "1".into(),
            pids: 64,
            user: "65534:65534".into(),
            tmpfs_size: "64m".into(),
        };
        let sandbox = Sandbox::Docker(d.clone());
        for bad in [
            "/srv/a/p,source=/srv/metro/spaces/victim",
            "/srv/a/q\"x",
            "/srv/a/n\nl",
            "/srv/a/c\rr",
        ] {
            let w = Path::new(bad);
            assert!(
                matches!(
                    docker_run_args(&d, "n", w, "x", &[], false),
                    Err(ExecError::Spawn(_))
                ),
                "{bad:?}"
            );
            assert!(
                prepare(&["x".into()], w, &sandbox, true).is_err(),
                "{bad:?}"
            );
            assert!(prepare_shell("id", w, &sandbox).is_err(), "{bad:?}");
            assert!(
                prepare_task("id", w, &sandbox, "t", "i").is_err(),
                "{bad:?}"
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let w = Path::new(std::ffi::OsStr::from_bytes(b"/srv/\xff"));
            assert!(docker_run_args(&d, "n", w, "x", &[], false).is_err());
        }
        // Without docker there is no mount to change.
        assert!(prepare_shell("id", Path::new("/srv/a,b"), &Sandbox::None).is_ok());
    }

    #[test]
    fn shell_container_mounts_the_root_read_write_and_keeps_hardening() {
        let d = DockerSandbox {
            docker_bin: "docker".into(),
            image: "img@sha256:0000000000000000000000000000000000000000000000000000000000000000"
                .into(),
            memory: "512m".into(),
            cpus: "1".into(),
            pids: 64,
            user: "65534:65534".into(),
            tmpfs_size: "64m".into(),
        };
        let p = prepare_shell("echo hi", Path::new("/w"), &Sandbox::Docker(d.clone())).unwrap();
        let a: Vec<String> = p
            .command
            .get_args()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        let j = a.join(" ");
        assert!(j.contains("type=bind,source=/w,target=/workspace "), "{j}");
        assert!(!j.contains("readonly"), "{j}");
        for must in [
            "--network=none",
            "--read-only",
            "--cap-drop=ALL",
            "--user 65534:65534",
            "--env TERM=dumb",
            "--env METRO_SPACE_ROOT=/workspace",
            "--entrypoint /bin/sh",
        ] {
            assert!(j.contains(must), "missing {must}: {j}");
        }
        assert_eq!(
            &a[a.len() - 3..],
            &[d.image.clone(), "-c".into(), "echo hi".into()]
        );
        // Check and MCP stay read-only.
        let ro = docker_run_args(&d, "n", Path::new("/w"), "x", &[], false)
            .unwrap()
            .join(" ");
        assert!(ro.contains("target=/workspace,readonly"));
    }

    #[test]
    fn task_containers_have_network_and_labels_shell_containers_dont() {
        let d = DockerSandbox {
            docker_bin: "docker".into(),
            image: "img@sha256:0000000000000000000000000000000000000000000000000000000000000000"
                .into(),
            memory: "512m".into(),
            cpus: "1".into(),
            pids: 64,
            user: "65534:65534".into(),
            tmpfs_size: "64m".into(),
        };
        let args = |p: Prepared| -> Vec<String> {
            p.command
                .get_args()
                .map(|s| s.to_string_lossy().into_owned())
                .collect()
        };
        let sandbox = Sandbox::Docker(d.clone());
        let task = args(
            prepare_task(
                "npm run dev",
                Path::new("/w"),
                &sandbox,
                "tk-0123456789abcdef",
                "ri-00000000000000aa",
            )
            .unwrap(),
        );
        let shell = args(prepare_shell("npm run dev", Path::new("/w"), &sandbox).unwrap());
        let j = task.join(" ");
        assert!(!task.iter().any(|a| a.starts_with("--network")), "{j}");
        assert!(
            j.contains("--label dev.metro.task=tk-0123456789abcdef"),
            "{j}"
        );
        assert!(
            j.contains("--label dev.metro.runner.instance=ri-00000000000000aa"),
            "{j}"
        );
        assert!(j.contains("--label dev.metro.runner=1"), "{j}");
        for must in [
            "--rm",
            "--pull=never",
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--ipc=none",
            "--init",
            "--pids-limit 64",
            "--memory 512m",
            "--memory-swap 512m",
            "--cpus 1",
            "--user 65534:65534",
            "type=bind,source=/w,target=/workspace ",
            "--env TERM=dumb",
            "--env METRO_SPACE_ROOT=/workspace",
            "--entrypoint /bin/sh",
        ] {
            assert!(j.contains(must), "task container misses {must}: {j}");
        }
        assert!(
            !j.contains("readonly") && !j.contains("docker.sock") && !j.contains("METRO_RUNNER")
        );
        assert_eq!(
            &task[task.len() - 3..],
            &[d.image.clone(), "-c".into(), "npm run dev".into()]
        );
        // workspace.shell keeps --network=none and has no task labels.
        assert!(shell.contains(&"--network=none".to_string()));
        assert!(!shell.join(" ").contains("dev.metro.task"));
        // Task containers use split create/start. The creation flags differ
        // only in the network and the labels.
        assert_eq!(task[0], "create");
        assert_eq!(shell[0], "run");
        let strip = |v: &[String]| -> Vec<String> {
            let mut out = Vec::new();
            let mut i = 1;
            while i < v.len() {
                if v[i] == "--label" && v[i + 1] != "dev.metro.runner=1" {
                    i += 2;
                    continue;
                }
                if v[i] == "--network=none" || v[i].starts_with("metro-runner-") {
                    i += 1;
                    continue;
                }
                out.push(v[i].clone());
                i += 1;
            }
            out
        };
        assert_eq!(strip(&task), strip(&shell));
        // On the host a task is the plain shell command.
        let host =
            prepare_task("echo hi", Path::new("/w"), &Sandbox::None, "tk-0", "ri-0").unwrap();
        assert_eq!(host.command.get_program(), "/bin/sh");
        assert!(host.container.is_none());
    }

    #[test]
    fn docker_missing_binary_fails_closed() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let d = Sandbox::Docker(DockerSandbox {
            docker_bin: "/nonexistent/docker".into(),
            image: "img@sha256:0000000000000000000000000000000000000000000000000000000000000000"
                .into(),
            memory: "512m".into(),
            cpus: "1".into(),
            pids: 64,
            user: "65534:65534".into(),
            tmpfs_size: "64m".into(),
        });
        let p = prepare(&["/bin/true".to_string()], ws.path(), &d, false).unwrap();
        // Must not silently run /bin/true on the host.
        assert!(matches!(
            run_bounded(p, Duration::from_secs(5)),
            Err(ExecError::Spawn(_))
        ));
    }

    #[test]
    fn configured_env_reaches_the_server_but_never_a_command_line() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let extra: BTreeMap<String, String> =
            [("MCP_MODE".to_string(), "sekrit".to_string())].into();
        let p = prepare_with_env(
            &["/bin/sh".into(), "-c".into(), "echo \"$MCP_MODE\"".into()],
            &extra,
            ws.path(),
            &Sandbox::None,
            false,
        )
        .unwrap();
        let c = run_bounded(p, Duration::from_secs(10)).unwrap();
        assert_eq!(String::from_utf8_lossy(&c.stdout), "sekrit\n");
        let d = DockerSandbox {
            docker_bin: "docker".into(),
            image: "img@sha256:0000000000000000000000000000000000000000000000000000000000000000"
                .into(),
            memory: "512m".into(),
            cpus: "1".into(),
            pids: 64,
            user: "65534:65534".into(),
            tmpfs_size: "64m".into(),
        };
        let p = prepare_with_env(
            &["srv".into()],
            &extra,
            ws.path(),
            &Sandbox::Docker(d),
            true,
        )
        .unwrap();
        let args: Vec<String> = p
            .command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let j = args.join(" ");
        assert!(j.contains("--env MCP_MODE --entrypoint srv"), "{j}");
        assert!(!j.contains("sekrit"), "{j}");
        assert!(
            p.command
                .get_envs()
                .any(|(k, v)| k == "MCP_MODE" && v.is_some_and(|v| v == "sekrit"))
        );
    }
}
