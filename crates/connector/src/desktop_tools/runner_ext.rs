//! MCP servers and skills for this computer's runner ([`super::runner`]).
//!
//! - **Config file** `runner-config.json` (mode 600) in the runner's own
//!   folder `<local-tools root>/runner/<identity>/`, never in a Space's
//!   folder. Same format and checks as the standalone runner's
//!   `METRO_RUNNER_CONFIG` ([`metro_runner_ext::file`]). It is read again for
//!   every job and every report, so edits from Settings (the bridge routes
//!   below) apply without a restart.
//! - **Skills** (`skill.read`) work whatever the runner is attached to:
//!   read-only, opened without following links, size-capped. The skills
//!   folder must be a plain absolute folder outside Metro's data folder and
//!   apart from every Space's chosen folder (the same checks as a chosen
//!   folder, [`super::chosen`]), checked again before every read.
//! - **MCP** (`workspace.mcp_list`, `workspace.mcp`) starts the configured
//!   server as this computer's user, in the Space's folder, with a cleared
//!   environment plus the server's own `env`, in its own process group
//!   (Windows: job object) killed when the session ends. The Metro server
//!   queues MCP jobs for this runner only while it is attached to exactly
//!   one Space; this runner never sandboxes them.
//! - **Report**: names, statuses, tool names, skill names and descriptions
//!   go to the server (`POST /v1/runner/capabilities`); argv and env values
//!   never leave this computer.

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use metro_runner_ext::file::{self as cfgfile, McpServer, RunnerFile};
use metro_runner_ext::mcp::{self as proto, Incoming, MAX_INTERLEAVED, ToolPages};
use metro_runner_ext::project;
use metro_runner_ext::report::{self, Report, ServerReport, Status};
use metro_runner_ext::skills::{self, SKILL_FILE, valid_skill_name};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::watch;

use super::ToolsError;
use super::chosen::{self, Limits};
use super::folder::{self, Folder, FolderError};
use super::store::{read_capped, write_atomic};

pub const CONFIG: &str = "runner-config.json";
const CONFIG_TMP: &str = "runner-config.json.tmp";
/// Longest MCP session: the server's job lease (120 s) less time to
/// deliver the result.
pub const MAX_MCP_TIMEOUT_SECS: u64 = 90;
pub const DEFAULT_MCP_TIMEOUT_SECS: u64 = 60;
/// What `chosen` checks the skills folder as (never a real Space id).
const SKILLS_KEY: &str = "skills folder";
const STDERR_TAIL: usize = 4096;

/// The tools this runner adds for skills and MCP.
pub const TOOLS: [&str; 4] = [
    "workspace.mcp_list",
    "workspace.mcp",
    "skill.read",
    project::CONTEXT_JOB,
];

// ---------------------------------------------------------------------------
// The config file
// ---------------------------------------------------------------------------

/// The file in `dir` (the runner's identity folder). Absent: empty.
pub fn load(dir: &File) -> Result<RunnerFile, String> {
    match read_capped(dir, CONFIG, cfgfile::MAX_FILE_BYTES) {
        Ok(None) => Ok(RunnerFile::default()),
        Ok(Some(None)) => Err("the runner config file is too large".into()),
        Ok(Some(Some(bytes))) => cfgfile::parse(&bytes, MAX_MCP_TIMEOUT_SECS)
            .map_err(|e| format!("the runner config file can't be used: {e}")),
        Err(_) => Err("the runner config file can't be read".into()),
    }
}

pub fn save(dir: &File, f: &RunnerFile) -> io::Result<()> {
    write_atomic(dir, CONFIG, CONFIG_TMP, &cfgfile::to_json(f))
}

/// The skills folder of `f`, checked again now.
fn skills_folder(
    f: &RunnerFile,
    limits: &Limits<'_>,
    others: &[(String, PathBuf)],
) -> Result<PathBuf, String> {
    let Some(d) = &f.skills_dir else {
        return Err("this computer's runner has no skills folder".into());
    };
    chosen::recheck(d, SKILLS_KEY, limits, others)
        // The refusal's code, not its message: the message can name another
        // Space, and the report is read in every attached Space.
        .map_err(|r| format!("the skills folder can't be used ({})", r.code))?;
    Ok(d.clone())
}

// ---------------------------------------------------------------------------
// Status and the report
// ---------------------------------------------------------------------------

/// What this runner learned about its servers (lost on restart).
#[derive(Default)]
pub struct Live {
    servers: Mutex<BTreeMap<String, ServerReport>>,
}

impl Live {
    fn set(&self, name: &str, f: impl FnOnce(&mut ServerReport)) {
        if let Ok(mut m) = self.servers.lock() {
            let r = m.entry(name.to_owned()).or_insert_with(|| fresh(name));
            f(r);
        }
    }
}

fn fresh(name: &str) -> ServerReport {
    ServerReport {
        name: name.to_owned(),
        status: Status::Configured,
        tool_count: None,
        tools: Vec::new(),
        reason: None,
    }
}

/// The report for the config read now (`Err`: why it can't be used).
pub fn report(
    file: &Result<RunnerFile, String>,
    live: &Live,
    limits: &Limits<'_>,
    others: &[(String, PathBuf)],
) -> Report {
    let f = match file {
        Ok(f) => f,
        Err(e) => {
            return Report {
                config_error: Some(report::line(e, report::MAX_CONFIG_ERROR)),
                ..Default::default()
            };
        }
    };
    let known = live.servers.lock().map(|m| m.clone()).unwrap_or_default();
    let mcp_servers = f
        .mcp_servers
        .iter()
        .map(|s| {
            known
                .get(&s.name)
                .cloned()
                .unwrap_or_else(|| fresh(&s.name))
        })
        .collect();
    let (skills, skill_issues) = match (&f.skills_dir, skills_folder(f, limits, others)) {
        (None, _) => (Vec::new(), Vec::new()),
        (Some(_), Ok(d)) => {
            let s = skills::scan(&d);
            (s.skills, s.issues)
        }
        (Some(_), Err(e)) => (Vec::new(), vec![report::line(&e, report::MAX_REASON)]),
    };
    Report {
        mcp_servers,
        skills,
        skill_issues,
        config_error: None,
    }
}

// ---------------------------------------------------------------------------
// skill.read
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillArgs {
    name: String,
    #[serde(default)]
    path: Option<String>,
    /// `"runner"` (default) or `"project"` ([`project_skill_read`]).
    #[serde(default)]
    source: Option<String>,
}

fn skill_args(args: &Value) -> Result<SkillArgs, String> {
    let a: SkillArgs = args
        .as_object()
        .ok_or_else(|| "arguments must be a JSON object".to_string())
        .and_then(|m| {
            serde_json::from_value(Value::Object(Map::clone(m)))
                .map_err(|e| format!("invalid arguments: {e}"))
        })?;
    if !valid_skill_name(&a.name) {
        return Err("invalid arguments: `name` is not a skill name".into());
    }
    Ok(a)
}

/// Whether a `skill.read` job asks for a project skill (`project_v1`):
/// those run in the job's folder, after its checks, like file jobs.
pub fn is_project_skill(args: &Value) -> bool {
    args.get("source").and_then(Value::as_str) == Some(project::SOURCE_PROJECT)
}

/// `skill.read {name, path?}`: SKILL.md, another file, or a folder listing.
pub fn skill_read(
    file: &Result<RunnerFile, String>,
    args: &Value,
    limits: &Limits<'_>,
    others: &[(String, PathBuf)],
) -> (bool, String) {
    let a = match skill_args(args) {
        Ok(a) => a,
        Err(e) => return (false, e),
    };
    match project::Source::parse(a.source.as_deref()) {
        Ok(project::Source::Runner) => {}
        // Routed to [`project_skill_read`] before this; never read here.
        Ok(project::Source::Project) => {
            return (
                false,
                "skill.read: a project skill is read in the job's folder".into(),
            );
        }
        Err(e) => return (false, e),
    }
    let f = match file {
        Ok(f) => f,
        Err(e) => return (false, format!("skill.read: {e}")),
    };
    let dir = match skills_folder(f, limits, others) {
        Ok(d) => d,
        Err(e) => return (false, format!("skill.read: {e}")),
    };
    let opened = folder::open_dir_path(&dir).and_then(|h| folder::open_subdir(&h, &a.name));
    read_in_skill(opened, &a)
}

/// `skill.read {name, path?, source: "project"}` in the job's folder
/// (already checked, held open): `.agents/skills/<name>/`, every name
/// opened without following a link, then the same rules as a runner skill.
pub fn project_skill_read(job_folder: &Folder, args: &Value) -> (bool, String) {
    let a = match skill_args(args) {
        Ok(a) => a,
        Err(e) => return (false, e),
    };
    if let Err(e) = project::Source::parse(a.source.as_deref()) {
        return (false, e);
    }
    let opened = job_folder
        .handle()
        .try_clone()
        .map_err(FolderError::Io)
        .and_then(|h| folder::open_subdir(&h, project::AGENTS_DIR))
        .and_then(|h| folder::open_subdir(&h, project::SKILLS_DIR))
        .and_then(|h| folder::open_subdir(&h, &a.name));
    if let Err(FolderError::NotFound) = opened {
        return (
            false,
            format!(
                "skill.read: no project skill named {} in {}",
                a.name,
                project::SKILLS_PATH
            ),
        );
    }
    read_in_skill(opened, &a)
}

/// SKILL.md (or `path`) of the opened skill folder, or a listing.
fn read_in_skill(opened: Result<File, FolderError>, a: &SkillArgs) -> (bool, String) {
    let rel = a
        .path
        .clone()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| SKILL_FILE.into());
    let fail = |e: FolderError| (false, format!("skill.read {}/{rel}: {e}", a.name));
    let root = match opened {
        Ok(h) => Folder::from_handle(h),
        Err(e) => return fail(e),
    };
    match root.read(&rel) {
        Ok(c) => {
            let cut = c.truncated || c.text.len() > skills::MAX_READ_BYTES;
            let text = metro_runner_ext::clip(&c.text, skills::MAX_READ_BYTES).to_owned();
            if cut {
                let n = text.len();
                (
                    true,
                    format!(
                        "{text}\n[metro-desktop: file truncated, {} bytes total, first {n} shown]",
                        c.size
                    ),
                )
            } else {
                (true, text)
            }
        }
        Err(FolderError::NotAFile) => match root.list(&rel) {
            Ok(l) => (true, serde_json::to_string_pretty(&l).unwrap_or_default()),
            Err(e) => fail(e),
        },
        Err(e) => fail(e),
    }
}

// ---------------------------------------------------------------------------
// project.context
// ---------------------------------------------------------------------------

/// A directory of the job's folder for [`project::context`]: every child is
/// opened relative to this handle without following a link (and a handle
/// that turns out to be a reparse point is refused, [`folder`]).
#[derive(Debug)]
pub struct ProjectFolder(File);

impl ProjectFolder {
    pub fn of(f: &Folder) -> Result<Self, String> {
        f.handle().try_clone().map(ProjectFolder).map_err(|e| {
            format!(
                "{}: the folder can't be read ({:?})",
                project::CONTEXT_JOB,
                e.kind()
            )
        })
    }

    /// The kind of `name` itself, not followed, to tell a link from a
    /// plain mismatch where the open alone can't.
    fn is_link(&self, name: &str) -> bool {
        cap_primitives::fs::stat(
            &self.0,
            Path::new(name),
            cap_primitives::fs::FollowSymlinks::No,
        )
        .is_ok_and(|m| m.file_type().is_symlink())
    }

    fn map(&self, name: &str, e: FolderError) -> project::FsError {
        use project::FsError as E;
        match e {
            FolderError::NotFound => E::Missing,
            FolderError::Link => E::Link,
            FolderError::NotADirectory | FolderError::NotAFile if self.is_link(name) => E::Link,
            FolderError::NotADirectory => E::NotDir,
            FolderError::NotAFile => E::NotFile,
            _ => E::Unreadable,
        }
    }
}

impl project::ProjectDir for ProjectFolder {
    fn open_dir(&self, name: &str) -> Result<Self, project::FsError> {
        folder::open_subdir(&self.0, name)
            .map(ProjectFolder)
            .map_err(|e| self.map(name, e))
    }

    fn read_prefix(&self, name: &str, max: usize) -> Result<(Vec<u8>, u64), project::FsError> {
        use std::io::Read;
        let f = folder::open_file(&self.0, name).map_err(|e| self.map(name, e))?;
        let size = f
            .metadata()
            .map_err(|_| project::FsError::Unreadable)?
            .len();
        let mut buf = Vec::with_capacity((size as usize).min(max));
        f.take(max as u64)
            .read_to_end(&mut buf)
            .map_err(|_| project::FsError::Unreadable)?;
        Ok((buf, size))
    }

    fn entries(&self) -> Result<Vec<(String, project::EntryKind)>, project::FsError> {
        use project::EntryKind as K;
        let unreadable = |_| project::FsError::Unreadable;
        let dir = cap_std::fs::Dir::from_std_file(self.0.try_clone().map_err(unreadable)?);
        let mut out = Vec::new();
        for ent in dir.entries().map_err(unreadable)? {
            if out.len() >= folder::MAX_LIST_ENTRIES {
                break;
            }
            let ent = ent.map_err(unreadable)?;
            // A name that isn't Unicode can't be a skill: left out.
            let Ok(name) = ent.file_name().into_string() else {
                continue;
            };
            let kind = match ent.file_type() {
                Ok(t) if t.is_symlink() => K::Link,
                Ok(t) if t.is_dir() => K::Dir,
                Ok(t) if t.is_file() => K::File,
                _ => K::Other,
            };
            out.push((name, kind));
        }
        Ok(out)
    }
}

/// `project.context` in the job's folder (already checked, held open).
pub fn project_context(job_folder: &Folder) -> (bool, String) {
    match ProjectFolder::of(job_folder) {
        Ok(root) => (true, project::context(&root).to_json()),
        Err(e) => (false, e),
    }
}

// ---------------------------------------------------------------------------
// MCP
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    #[serde(default)]
    server: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallArgs {
    #[serde(default)]
    server: Option<String>,
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
}

pub enum McpOp {
    List,
    Call(String, Value),
}

/// Parse an MCP job and pick its server (named, or the only one).
pub fn mcp_job<'f>(
    file: &'f Result<RunnerFile, String>,
    tool: &str,
    args: &Value,
) -> Result<(&'f McpServer, McpOp), String> {
    let obj = args.as_object().ok_or("arguments must be a JSON object")?;
    let parse = |v: &Map<String, Value>| Value::Object(Map::clone(v));
    let (server, op) = if tool == "workspace.mcp_list" {
        let a: ListArgs =
            serde_json::from_value(parse(obj)).map_err(|e| format!("invalid arguments: {e}"))?;
        (a.server, McpOp::List)
    } else {
        let a: CallArgs =
            serde_json::from_value(parse(obj)).map_err(|e| format!("invalid arguments: {e}"))?;
        if a.name.is_empty() || a.name.len() > 256 {
            return Err("invalid arguments: `name` must be 1..=256 characters".into());
        }
        let arguments = a.arguments.unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return Err("invalid arguments: `arguments` must be an object".into());
        }
        (a.server, McpOp::Call(a.name, arguments))
    };
    let f = file.as_ref().map_err(|e| format!("{tool}: {e}"))?;
    let names = || {
        let n: Vec<&str> = f.mcp_servers.iter().map(|s| s.name.as_str()).collect();
        if n.is_empty() {
            "none".into()
        } else {
            n.join(", ")
        }
    };
    let s = match server.as_deref() {
        Some(n) => f.server(n).ok_or_else(|| {
            format!(
                "no MCP server named {:?} on this computer's runner; configured: {}",
                metro_runner_ext::clip(n, 64),
                names()
            )
        })?,
        None => match f.mcp_servers.as_slice() {
            [one] => one,
            [] => return Err("this computer's runner has no MCP servers configured".into()),
            _ => return Err(format!("name one MCP server with `server`: {}", names())),
        },
    };
    Ok((s, op))
}

/// Run one MCP session for `op` in the Space's folder. Records the
/// outcome in `live`.
pub async fn mcp_run(
    s: &McpServer,
    op: McpOp,
    dir: &File,
    dir_path: &Path,
    live: &Live,
    mut stop: watch::Receiver<bool>,
) -> (bool, String) {
    let timeout = Duration::from_secs(s.timeout_secs.unwrap_or(DEFAULT_MCP_TIMEOUT_SECS));
    let session = Session::run(s, op, dir, dir_path, Instant::now() + timeout);
    let r = if *stop.borrow() {
        Err("stopped because this computer's runner stopped".to_string())
    } else {
        tokio::select! {
            r = session => r,
            _ = stop.changed() => Err("stopped because this computer's runner stopped".into()),
        }
    };
    match r {
        Ok(Done::Listed(tools)) => {
            live.set(&s.name, |r| {
                r.status = Status::Ok;
                r.tool_count = Some(tools.len().min(report::MAX_TOOL_COUNT as usize) as u32);
                r.tools = proto::tool_names(&tools);
                r.reason = None;
            });
            (
                true,
                serde_json::to_string_pretty(&tools).unwrap_or_default(),
            )
        }
        Ok(Done::Called(v)) => {
            live.set(&s.name, |r| {
                r.status = Status::Ok;
                r.reason = None;
            });
            proto::render_call_result(&v)
        }
        Err(e) => {
            live.set(&s.name, |r| {
                r.status = Status::Error;
                // Only the category: `e` can hold the server's own text.
                r.reason = Some(report::reason::of(&e).into());
            });
            (false, e)
        }
    }
}

enum Done {
    Listed(Vec<Value>),
    Called(Value),
}

struct Session {
    stdin: tokio::process::ChildStdin,
    stdout: BufReader<tokio::process::ChildStdout>,
    deadline: Instant,
    next_id: u64,
}

impl Session {
    async fn run(
        s: &McpServer,
        op: McpOp,
        dir: &File,
        dir_path: &Path,
        deadline: Instant,
    ) -> Result<Done, String> {
        let mut cmd = platform::command(&s.argv, &s.env, dir, dir_path);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("couldn't start the MCP server ({:?})", e.kind()))?;
        let tree = match super::shell::platform::Tree::new(&child) {
            Ok(t) => t,
            Err(_) => {
                let _ = child.kill().await;
                return Err("couldn't contain the MCP server's processes; nothing was run".into());
            }
        };
        let tail = Arc::new(Mutex::new(Vec::<u8>::new()));
        let err_task = child.stderr.take().map(|mut e| {
            let tail = tail.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n) = e.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut t) = tail.lock() {
                        t.extend_from_slice(&buf[..n]);
                        let over = t.len().saturating_sub(STDERR_TAIL);
                        t.drain(..over);
                    }
                }
            })
        });
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            tree.kill();
            return Err("couldn't talk to the MCP server".into());
        };
        let mut sess = Session {
            stdin,
            stdout: BufReader::new(stdout),
            deadline,
            next_id: 1,
        };
        let r = sess.work(op).await;
        // Close stdin, give it a moment, then end the whole group.
        drop(sess);
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        tree.kill();
        let _ = child.kill().await;
        if let Some(t) = err_task {
            let _ = tokio::time::timeout(Duration::from_millis(500), t).await;
        }
        r.map_err(|e| {
            let tail = tail
                .lock()
                .map(|t| String::from_utf8_lossy(&t).trim().to_owned())
                .unwrap_or_default();
            if tail.is_empty() {
                e
            } else {
                format!("{e}\n--- server stderr ---\n{tail}")
            }
        })
    }

    async fn work(&mut self, op: McpOp) -> Result<Done, String> {
        let init = self
            .request(
                "initialize",
                proto::initialize_params("metro-desktop", env!("CARGO_PKG_VERSION")),
            )
            .await?;
        proto::check_initialize(&init)?;
        self.send(proto::notification("notifications/initialized", None))
            .await?;
        match op {
            McpOp::List => {
                let mut pages = ToolPages::default();
                loop {
                    let r = self.request("tools/list", pages.params()).await?;
                    if !pages.add(&r)? {
                        return Ok(Done::Listed(pages.finish()));
                    }
                }
            }
            McpOp::Call(name, args) => Ok(Done::Called(
                self.request("tools/call", proto::call_params(&name, args))
                    .await?,
            )),
        }
    }

    async fn send(&mut self, mut line: Vec<u8>) -> Result<(), String> {
        line.push(b'\n');
        let w = async {
            self.stdin.write_all(&line).await?;
            self.stdin.flush().await
        };
        match tokio::time::timeout_at(self.deadline.into(), w).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err("MCP server: its input closed".into()),
            Err(_) => Err("MCP server timed out".into()),
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(proto::request(id, method, params)).await?;
        for _ in 0..MAX_INTERLEAVED {
            let line = self.recv(method).await?;
            match proto::classify(&line, id, method) {
                Incoming::Reply(r) => self.send(r).await?,
                Incoming::Skip => {}
                Incoming::Response(r) => return r,
                Incoming::Fatal(e) => return Err(e),
            }
        }
        Err(format!(
            "too many unrelated MCP messages while waiting for {method}"
        ))
    }

    async fn recv(&mut self, method: &str) -> Result<String, String> {
        let mut buf = Vec::new();
        let mut limited = (&mut self.stdout).take(proto::MAX_LINE as u64 + 1);
        let read = limited.read_until(b'\n', &mut buf);
        match tokio::time::timeout_at(self.deadline.into(), read).await {
            Err(_) => Err(format!("MCP server timed out during {method}")),
            Ok(Err(_)) => Err("MCP server output error".into()),
            Ok(Ok(0)) => Err(format!("MCP server exited before answering {method}")),
            Ok(Ok(_)) if buf.len() > proto::MAX_LINE => {
                Err("MCP server sent a line that is too long".into())
            }
            Ok(Ok(_)) => String::from_utf8(buf)
                .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
                .map_err(|_| "MCP server sent invalid UTF-8".into()),
        }
    }
}

#[cfg(unix)]
mod platform {
    use std::collections::BTreeMap;
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::path::Path;

    pub fn command(
        argv: &[String],
        env: &BTreeMap<String, String>,
        dir: &File,
        _dir_path: &Path,
    ) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&argv[0]);
        cmd.args(&argv[1..]).env_clear();
        match std::env::var_os("PATH").filter(|v| !v.is_empty()) {
            Some(p) => cmd.env("PATH", p),
            None => cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin"),
        };
        super::super::shell::keep(&mut cmd, "HOME");
        super::super::shell::keep(&mut cmd, "LANG");
        cmd.envs(env).process_group(0);
        let fd = dir.as_raw_fd();
        // SAFETY: fchdir and prctl are async-signal-safe; nothing allocates.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fchdir(fd) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd
    }
}

#[cfg(windows)]
mod platform {
    use std::collections::BTreeMap;
    use std::fs::File;
    use std::path::Path;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn command(
        argv: &[String],
        env: &BTreeMap<String, String>,
        _dir: &File,
        dir_path: &Path,
    ) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .env_clear()
            .envs(crate::windows_env::inherited())
            .current_dir(dir_path)
            .creation_flags(CREATE_NO_WINDOW);
        cmd.envs(env);
        cmd
    }
}

// ---------------------------------------------------------------------------
// Bridge: Settings › Runners › This computer › MCP servers and skills
// ---------------------------------------------------------------------------

/// The config as the person's own app sees it: argv and env names, never
/// env values.
pub fn view(
    file: &Result<RunnerFile, String>,
    path: &Path,
    live: &Live,
    limits: &Limits<'_>,
    others: &[(String, PathBuf)],
) -> Value {
    let r = report(file, live, limits, others);
    let servers: Vec<Value> = match file {
        Ok(f) => f
            .mcp_servers
            .iter()
            .map(|s| {
                let st = r.mcp_servers.iter().find(|x| x.name == s.name);
                json!({
                    "name": s.name,
                    "argv": s.argv,
                    "timeout_secs": s.timeout_secs,
                    "env_keys": s.env.keys().collect::<Vec<_>>(),
                    "status": st.map(|x| x.status),
                    "tool_count": st.and_then(|x| x.tool_count),
                    "reason": st.and_then(|x| x.reason.clone()),
                })
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    json!({
        "path": path.to_string_lossy(),
        "error": file.as_ref().err(),
        "mcp_servers": servers,
        "skills_dir": file.as_ref().ok().and_then(|f| f.skills_dir.as_ref()).map(|d| d.to_string_lossy()),
        "skills": r.skills,
        "skill_issues": r.skill_issues,
        "default_timeout_secs": DEFAULT_MCP_TIMEOUT_SECS,
        "max_timeout_secs": MAX_MCP_TIMEOUT_SECS,
        "mcp_note": "MCP servers run on this computer as you, in the Space's folder, only while \
                     this runner is attached to exactly one Space.",
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerBody {
    argv: Vec<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
    /// Absent: keep the current env (none for a new server).
    #[serde(default)]
    env: Option<BTreeMap<String, String>>,
}

fn invalid(m: impl Into<String>) -> ToolsError {
    ToolsError::new(422, "invalid", m)
}

/// Add or replace the server `name`. A file that can't be read is never
/// overwritten.
pub(super) fn put_server(dir: &File, name: &str, body: &[u8]) -> Result<(), ToolsError> {
    let b: ServerBody = serde_json::from_slice(body).map_err(|_| {
        invalid("the body must be {\"argv\": [..], \"timeout_secs\"?: n, \"env\"?: {..}}")
    })?;
    let mut f = load(dir).map_err(|e| ToolsError::new(409, "config_invalid", e))?;
    let env = match b.env {
        Some(e) => e,
        None => f.server(name).map(|s| s.env.clone()).unwrap_or_default(),
    };
    let s = cfgfile::validate_server(
        McpServer {
            name: name.to_owned(),
            argv: b.argv,
            timeout_secs: b.timeout_secs,
            env,
        },
        MAX_MCP_TIMEOUT_SECS,
    )
    .map_err(invalid)?;
    f.mcp_servers.retain(|x| x.name != name);
    if f.mcp_servers.len() >= cfgfile::MAX_SERVERS {
        return Err(invalid(format!(
            "at most {} MCP servers",
            cfgfile::MAX_SERVERS
        )));
    }
    f.mcp_servers.push(s);
    f.mcp_servers.sort_by(|a, b| a.name.cmp(&b.name));
    save(dir, &f).map_err(|_| super::fs_error("save the runner config"))
}

pub(super) fn delete_server(dir: &File, name: &str) -> Result<(), ToolsError> {
    let mut f = load(dir).map_err(|e| ToolsError::new(409, "config_invalid", e))?;
    let before = f.mcp_servers.len();
    f.mcp_servers.retain(|x| x.name != name);
    if f.mcp_servers.len() == before {
        return Err(ToolsError::new(404, "not_found", "no such MCP server"));
    }
    save(dir, &f).map_err(|_| super::fs_error("save the runner config"))
}

/// Set (`Some`) or clear the skills folder.
pub(super) fn set_skills(
    dir: &File,
    raw: Option<&str>,
    limits: &Limits<'_>,
    others: &[(String, PathBuf)],
) -> Result<(), ToolsError> {
    let mut f = load(dir).map_err(|e| ToolsError::new(409, "config_invalid", e))?;
    f.skills_dir = match raw {
        None => None,
        Some(p) => Some(
            chosen::check(p, SKILLS_KEY, limits, others)
                .map_err(|r| ToolsError::new(422, r.code, r.message))?,
        ),
    };
    save(dir, &f).map_err(|_| super::fs_error("save the runner config"))
}

/// A valid MCP server name in a bridge path.
pub fn server_name(n: &str) -> Option<&str> {
    metro_runner_ext::valid_name(n, cfgfile::MAX_SERVER_NAME).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> (tempfile::TempDir, File) {
        let d = tempfile::tempdir().unwrap();
        let f = folder::open_dir_path(d.path()).unwrap();
        (d, f)
    }

    fn limits(data: &Path) -> Limits<'_> {
        Limits {
            home: None,
            data_root: data,
            protected: &[],
            roots: None,
        }
    }

    #[test]
    fn bridge_edits_round_trip_and_never_return_env_values() {
        let (d, h) = dir();
        let data = tempfile::tempdir().unwrap();
        put_server(
            &h,
            "git",
            br#"{"argv": ["git-mcp"], "env": {"K": "sekrit"}}"#,
        )
        .unwrap();
        put_server(
            &h,
            "git",
            br#"{"argv": ["git-mcp", "--x"], "timeout_secs": 30}"#,
        )
        .unwrap();
        let f = load(&h);
        let s = f.as_ref().unwrap().server("git").unwrap();
        assert_eq!(s.env["K"], "sekrit", "omitted env keeps the old one");
        assert_eq!(s.timeout_secs, Some(30));
        let v = view(
            &f,
            &d.path().join(CONFIG),
            &Live::default(),
            &limits(data.path()),
            &[],
        );
        assert!(!v.to_string().contains("sekrit"), "{v}");
        assert_eq!(v["mcp_servers"][0]["env_keys"], json!(["K"]));
        assert_eq!(v["mcp_servers"][0]["status"], "configured");
        for bad in [
            &br#"{"argv": []}"#[..],
            br#"{"argv": ["x"], "timeout_secs": 91}"#,
            br#"{"argv": ["x"], "shell": true}"#,
            br#"{"argv": ["x"], "env": {"METRO_X": "1"}}"#,
        ] {
            assert!(put_server(&h, "git", bad).is_err());
        }
        delete_server(&h, "git").unwrap();
        assert!(delete_server(&h, "git").is_err());
        // A broken file is reported, never overwritten.
        std::fs::write(d.path().join(CONFIG), "{nope").unwrap();
        assert!(load(&h).is_err());
        assert!(put_server(&h, "a", br#"{"argv": ["x"]}"#).is_err());
        assert_eq!(
            std::fs::read_to_string(d.path().join(CONFIG)).unwrap(),
            "{nope"
        );
        let r = report(&load(&h), &Live::default(), &limits(data.path()), &[]);
        assert!(r.config_error.is_some() && r.validate().is_ok());
    }

    #[test]
    fn skills_folder_is_checked_and_read_without_links() {
        let (_d, h) = dir();
        let data = tempfile::tempdir().unwrap();
        let skills = tempfile::tempdir().unwrap();
        let space = tempfile::tempdir().unwrap();
        let l = limits(data.path());
        // Not Metro's data folder, not around a Space's chosen folder.
        assert!(set_skills(&h, Some(data.path().to_str().unwrap()), &l, &[]).is_err());
        let others = [("s-1".to_string(), space.path().to_path_buf())];
        assert!(set_skills(&h, Some(space.path().to_str().unwrap()), &l, &others).is_err());
        assert!(set_skills(&h, Some("relative"), &l, &[]).is_err());
        set_skills(&h, Some(skills.path().to_str().unwrap()), &l, &others).unwrap();

        let sk = skills.path().join("pdf");
        std::fs::create_dir_all(sk.join("docs")).unwrap();
        std::fs::write(
            sk.join(SKILL_FILE),
            "---\nname: pdf\ndescription: PDFs.\n---\nbody\n",
        )
        .unwrap();
        std::fs::write(sk.join("docs/a.md"), "A").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(space.path(), sk.join("out")).unwrap();
        let f = load(&h);
        let r = report(&f, &Live::default(), &l, &others);
        assert_eq!(r.skills[0].name, "pdf");
        let read = |a: Value| skill_read(&f, &a, &l, &others);
        assert_eq!(
            read(json!({"name": "pdf", "path": "docs/a.md"})),
            (true, "A".to_string())
        );
        let (ok, out) = read(json!({"name": "pdf"}));
        assert!(ok && out.contains("body"));
        let (ok, out) = read(json!({"name": "pdf", "path": "docs"}));
        assert!(ok && out.contains("a.md"), "{out}");
        for bad in [
            json!({"name": "pdf", "path": "../pdf/SKILL.md"}),
            json!({"name": "pdf", "path": "out"}),
            json!({"name": "Bad"}),
            json!({"name": "pdf", "x": 1}),
        ] {
            assert!(!read(bad.clone()).0, "{bad}");
        }
    }

    #[tokio::test]
    async fn mcp_sessions_pick_named_servers() {
        let python = std::process::Command::new("python3")
            .arg("-c")
            .arg("1")
            .output();
        if !python.is_ok_and(|o| o.status.success()) {
            eprintln!("skipping: python3 not available");
            return;
        }
        let fake = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../runner/tests/fixtures/fake_mcp.py")
            .canonicalize()
            .unwrap();
        let (_d, h) = dir();
        let argv = |mode: &str| json!(["python3", "-I", fake.to_str().unwrap(), mode]);
        put_server(
            &h,
            "a",
            json!({"argv": argv("normal"), "env": {"MCP_LEVEL": "one"}})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        put_server(
            &h,
            "b",
            json!({"argv": argv("second")}).to_string().as_bytes(),
        )
        .unwrap();
        let f = load(&h);
        let work = tempfile::tempdir().unwrap();
        let wd = folder::open_dir_path(work.path()).unwrap();
        let live = Live::default();
        let (_tx, rx) = watch::channel(false);
        let job = |tool: &str, a: Value| mcp_job(&f, tool, &a).map(|(s, op)| (s.clone(), op));
        assert!(
            job("workspace.mcp_list", json!({})).is_err(),
            "two servers need a name"
        );
        let (s, op) = job(
            "workspace.mcp",
            json!({"server": "a", "name": "getenv", "arguments": {"key": "MCP_LEVEL"}}),
        )
        .unwrap();
        let out = mcp_run(&s, op, &wd, work.path(), &live, rx.clone()).await;
        assert_eq!(out, (true, "normal:one".to_string()));
        let (s, op) = job("workspace.mcp_list", json!({"server": "b"})).unwrap();
        let (ok, out) = mcp_run(&s, op, &wd, work.path(), &live, rx.clone()).await;
        assert!(ok && out.contains("page2"), "{out}");
        let r = report(&f, &live, &limits(work.path()), &[]);
        assert_eq!(r.mcp_servers[1].tool_count, Some(4));
        assert!(job("workspace.mcp", json!({"server": "zz", "name": "x"})).is_err());
    }
}

#[cfg(test)]
mod project_tests {
    use super::*;
    use metro_runner_ext::project::{FsError, ProjectDir};

    fn root(p: &Path) -> ProjectFolder {
        ProjectFolder(folder::open_dir_path(p).unwrap())
    }

    #[test]
    fn the_folder_handle_refuses_links_and_maps_kinds() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::create_dir(p.join("dir")).unwrap();
        std::fs::write(p.join("file"), "hello").unwrap();
        let r = root(p);
        assert_eq!(r.read_prefix("file", 3).unwrap(), (b"hel".to_vec(), 5));
        assert_eq!(r.read_prefix("dir", 3).unwrap_err(), FsError::NotFile);
        assert_eq!(r.read_prefix("none", 3).unwrap_err(), FsError::Missing);
        assert_eq!(r.open_dir("file").unwrap_err(), FsError::NotDir);
        assert!(r.open_dir("dir").is_ok());
        for bad in ["..", ".", "", "a/b", "C:x"] {
            assert!(r.open_dir(bad).is_err(), "{bad}");
            assert!(r.read_prefix(bad, 1).is_err(), "{bad}");
        }
        #[cfg(unix)]
        {
            use metro_runner_ext::project::EntryKind;
            let o = tempfile::tempdir().unwrap();
            std::fs::write(o.path().join("f"), "x").unwrap();
            std::os::unix::fs::symlink(o.path().join("f"), p.join("flink")).unwrap();
            std::os::unix::fs::symlink(o.path(), p.join("dlink")).unwrap();
            let r = root(p);
            assert_eq!(r.read_prefix("flink", 9).unwrap_err(), FsError::Link);
            assert_eq!(r.open_dir("dlink").unwrap_err(), FsError::Link);
            let mut e = r.entries().unwrap();
            e.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!(
                e,
                [
                    ("dir".to_string(), EntryKind::Dir),
                    ("dlink".to_string(), EntryKind::Link),
                    ("file".to_string(), EntryKind::File),
                    ("flink".to_string(), EntryKind::Link),
                ]
            );
        }
    }
}
