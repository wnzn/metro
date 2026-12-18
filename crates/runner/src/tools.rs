//! Tool trait, registry and built-in adapters.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::config::{Config, Credential, Sandbox};
use crate::confine::Workspace;
use crate::exec;
use crate::mcp::{McpSession, render_call_result};
use crate::util::lossy;

/// Upper bound for any tool output sent back to the server.
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub ok: bool,
    pub output: String,
}

impl ToolResult {
    pub fn ok(output: impl Into<String>) -> Self {
        Self {
            ok: true,
            output: output.into(),
        }
    }
    pub fn err(output: impl Into<String>) -> Self {
        Self {
            ok: false,
            output: output.into(),
        }
    }
}

pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn call(&self, args: &Map<String, Value>) -> ToolResult;
}

#[derive(Default)]
pub struct Registry {
    tools: BTreeMap<&'static str, Box<dyn Tool>>,
    /// The workspace and config the built-in tools use (background tasks
    /// start from it too).
    ctx: Option<Arc<ExecCtx>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Box<dyn Tool>) {
        let name = tool.name();
        assert!(
            self.tools.insert(name, tool).is_none(),
            "duplicate tool {name}"
        );
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.tools.keys().copied().collect()
    }

    /// The standard tool set for a dedicated (legacy) credential: every tool
    /// works on `ws`, and check/MCP run under the configured sandbox (host
    /// execution stays the operator's opt-in, as before).
    pub fn standard(cfg: Arc<Config>, ws: Arc<Workspace>) -> Self {
        Self::build(cfg, ws, SubprocessPolicy::Allowed)
    }

    /// The tool set for one job of a reusable credential, bound to that
    /// Space's root only. Built fresh per job so nothing carries over from a
    /// previous Space.
    pub fn for_space(cfg: Arc<Config>, ws: Arc<Workspace>) -> Self {
        let policy = SubprocessPolicy::for_config(&cfg);
        Self::build(cfg, ws, policy)
    }

    fn build(cfg: Arc<Config>, ws: Arc<Workspace>, policy: SubprocessPolicy) -> Self {
        let ctx = Arc::new(ExecCtx {
            cfg,
            ws: ws.clone(),
            policy,
        });
        let mut r = Registry::new();
        r.register(Box::new(ListTool { ws: ws.clone() }));
        r.register(Box::new(ReadTool { ws: ws.clone() }));
        r.register(Box::new(WriteTool { ws }));
        r.register(Box::new(ShellTool { ctx: ctx.clone() }));
        r.register(Box::new(CheckTool { ctx: ctx.clone() }));
        r.register(Box::new(McpListTool { ctx: ctx.clone() }));
        r.register(Box::new(SkillReadTool {
            cfg: ctx.cfg.clone(),
            ws: ctx.ws.clone(),
        }));
        r.register(Box::new(ProjectContextTool { ws: ctx.ws.clone() }));
        r.register(Box::new(McpCallTool { ctx: ctx.clone() }));
        r.ctx = Some(ctx);
        r
    }

    /// The `workspace.task_start` job: validate as `workspace.shell` (the
    /// server's shell policy gates it, not [`SubprocessPolicy`]), spawn in
    /// this registry's re-verified root, and register it in `tasks`.
    /// `space_id` comes from the claim, never from the arguments.
    pub fn start_task(
        &self,
        tasks: &Arc<crate::tasks::TaskTable>,
        space_id: Option<&str>,
        arguments: &Value,
    ) -> ToolResult {
        use metro_runner_ext::tasks::{START_JOB, StartArgs};
        let Some(ctx) = &self.ctx else {
            return ToolResult::err(format!("{START_JOB} is not available on this runner"));
        };
        let Some(args) = arguments.as_object() else {
            return ToolResult::err("arguments must be a JSON object");
        };
        let a = match StartArgs::parse(args) {
            Ok(a) => a,
            Err(e) => return ToolResult::err(e),
        };
        let Some(sid) = space_id.filter(|s| metro_runner_ext::tasks::valid_space_id(s)) else {
            return ToolResult::err("refusing task: the job has no valid space_id");
        };
        let dir = match ctx.verified_root(START_JOB) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let p = match exec::prepare_task(
            &a.command,
            dir,
            &ctx.cfg.sandbox,
            &a.task_id,
            tasks.instance(),
        ) {
            Ok(p) => p,
            Err(e) => return ToolResult::err(e.to_string()),
        };
        match tasks.start(sid, &a, p) {
            Ok(r) => ToolResult::ok(r.to_json()),
            Err(e) => ToolResult::err(e),
        }
    }

    /// Dispatch a job. Never panics outward; output is size-bounded.
    pub fn dispatch(&self, tool: &str, arguments: &Value) -> ToolResult {
        let Some(t) = self.tools.get(tool) else {
            return ToolResult::err(format!(
                "unknown tool {tool:?}; available: {}",
                self.names().join(", ")
            ));
        };
        let Some(args) = arguments.as_object() else {
            return ToolResult::err("arguments must be a JSON object");
        };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.call(args)))
            .unwrap_or_else(|_| ToolResult::err(format!("internal error in tool {tool}")));
        ToolResult {
            ok: r.ok,
            output: crate::util::truncate_utf8(r.output, MAX_OUTPUT_BYTES),
        }
    }
}

/// Whether check/MCP subprocesses may run for a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubprocessPolicy {
    Allowed,
    Disabled(String),
}

/// Why check/MCP are off for a reusable credential, if they are.
///
/// Trust decision: a reusable runner serves several Spaces from one host. A
/// host subprocess (`METRO_SANDBOX=none`) runs as the runner user and could
/// read sibling Space roots, so per-Space isolation would rest on the tool
/// behaving. Reusable credentials therefore run check/MCP only inside the
/// docker sandbox, where the container sees just that Space's root (read-only,
/// no network, empty environment). The built-in file tools work in any mode.
pub const REUSABLE_HOST_EXEC_DISABLED: &str = "is disabled: this runner uses a reusable \
     (multi-Space) credential with METRO_SANDBOX=none, and a host subprocess could read other \
     Spaces' workspaces. Set METRO_SANDBOX=docker with a pinned METRO_SANDBOX_IMAGE to enable it, \
     or use a dedicated runner credential for this Space";

impl SubprocessPolicy {
    pub fn for_config(cfg: &Config) -> Self {
        match (cfg.credential, &cfg.sandbox) {
            (Credential::Dedicated, _) | (Credential::Reusable, Sandbox::Docker(_)) => {
                SubprocessPolicy::Allowed
            }
            (Credential::Reusable, Sandbox::None) => {
                SubprocessPolicy::Disabled(REUSABLE_HOST_EXEC_DISABLED.into())
            }
        }
    }
}

/// What check/MCP need: config, the job's workspace root and the policy.
pub struct ExecCtx {
    pub cfg: Arc<Config>,
    pub ws: Arc<Workspace>,
    pub policy: SubprocessPolicy,
}

impl ExecCtx {
    /// The directory to run in / bind-mount, after re-checking that its path
    /// still names the root we opened.
    fn workdir(&self, tool: &str) -> Result<&std::path::Path, ToolResult> {
        if let SubprocessPolicy::Disabled(why) = &self.policy {
            return Err(ToolResult::err(format!("{tool} {why}")));
        }
        self.verified_root(tool)
    }

    /// The root path, re-verified. `workspace.shell` uses this directly: the
    /// server's shell policy gates it, not [`SubprocessPolicy`].
    fn verified_root(&self, tool: &str) -> Result<&std::path::Path, ToolResult> {
        self.ws.verify_root_path().map_err(|e| {
            ToolResult::err(format!(
                "{tool}: workspace root changed or is not a plain directory ({e}); refusing to run"
            ))
        })?;
        Ok(self.ws.root_path())
    }
}

fn parse_args<T: DeserializeOwned>(args: &Map<String, Value>) -> Result<T, ToolResult> {
    serde_json::from_value(Value::Object(args.clone()))
        .map_err(|e| ToolResult::err(format!("invalid arguments: {e}")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathArgs {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct McpListArgs {
    #[serde(default)]
    server: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct McpCallArgs {
    #[serde(default)]
    server: Option<String>,
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
}

pub struct ListTool {
    pub ws: Arc<Workspace>,
}

impl Tool for ListTool {
    fn name(&self) -> &'static str {
        "workspace.list"
    }
    fn call(&self, args: &Map<String, Value>) -> ToolResult {
        let a: PathArgs = match parse_args(args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        let path = a.path.unwrap_or_else(|| ".".into());
        match self.ws.list(&path) {
            Ok(l) => ToolResult::ok(listing_json(l)),
            Err(e) => ToolResult::err(format!("workspace.list {path:?}: {e}")),
        }
    }
}

/// A listing as JSON that fits the job output: entries are dropped from
/// the end (and `truncated` set) instead of cutting the JSON short.
pub fn listing_json(mut l: crate::confine::Listing) -> String {
    loop {
        let s = serde_json::to_string_pretty(&l).unwrap_or_default();
        if s.len() <= MAX_OUTPUT_BYTES - 4096 || l.entries.is_empty() {
            return s;
        }
        let keep = l.entries.len() * 3 / 4;
        l.entries.truncate(keep);
        l.truncated = true;
    }
}

pub struct ReadTool {
    pub ws: Arc<Workspace>,
}

impl Tool for ReadTool {
    fn name(&self) -> &'static str {
        "workspace.read"
    }
    fn call(&self, args: &Map<String, Value>) -> ToolResult {
        let a: PathArgs = match parse_args(args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        let Some(path) = a.path.filter(|p| !p.is_empty()) else {
            return ToolResult::err("invalid arguments: missing field `path`");
        };
        match self.ws.read(&path) {
            Ok(c) if c.truncated => ToolResult::ok(format!(
                "{}\n[metro-runner: file truncated, {} bytes total, first {} shown]",
                c.text,
                c.size,
                c.text.len()
            )),
            Ok(c) => ToolResult::ok(c.text),
            Err(e) => ToolResult::err(format!("workspace.read {path:?}: {e}")),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: String,
    content: String,
    /// The Files tab's conflict check (`files_v1`, [`metro_runner_ext::files`]).
    #[serde(default)]
    expected_sha256: Option<String>,
}

pub struct WriteTool {
    pub ws: Arc<Workspace>,
}

impl Tool for WriteTool {
    fn name(&self) -> &'static str {
        "workspace.write"
    }
    fn call(&self, args: &Map<String, Value>) -> ToolResult {
        let a: WriteArgs = match parse_args(args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        match self
            .ws
            .write_if(&a.path, a.content.as_bytes(), a.expected_sha256.as_deref())
        {
            Ok(n) => ToolResult::ok(format!("wrote {n} bytes to {}", a.path)),
            Err(e) => ToolResult::err(format!("workspace.write {:?}: {e}", a.path)),
        }
    }
}

pub const SHELL_DEFAULT_TIMEOUT_SECS: u64 = 120;
pub const SHELL_MAX_TIMEOUT_SECS: u64 = 600;
const SHELL_MAX_COMMAND_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShellArgs {
    command: String,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

pub struct ShellTool {
    pub ctx: Arc<ExecCtx>,
}

impl Tool for ShellTool {
    fn name(&self) -> &'static str {
        "workspace.shell"
    }
    fn call(&self, args: &Map<String, Value>) -> ToolResult {
        let a: ShellArgs = match parse_args(args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        if a.command.trim().is_empty()
            || a.command.len() > SHELL_MAX_COMMAND_BYTES
            || a.command.contains('\0')
        {
            return ToolResult::err(format!(
                "invalid arguments: `command` must be 1..={SHELL_MAX_COMMAND_BYTES} bytes without NUL"
            ));
        }
        let secs = a.timeout_secs.unwrap_or(SHELL_DEFAULT_TIMEOUT_SECS);
        if !(1..=SHELL_MAX_TIMEOUT_SECS).contains(&secs) {
            return ToolResult::err(format!(
                "invalid arguments: `timeout_secs` must be 1..={SHELL_MAX_TIMEOUT_SECS}"
            ));
        }
        let dir = match self.ctx.verified_root("workspace.shell") {
            Ok(d) => d,
            Err(e) => return e,
        };
        let p = match exec::prepare_shell(&a.command, dir, &self.ctx.cfg.sandbox) {
            Ok(p) => p,
            Err(e) => return ToolResult::err(e.to_string()),
        };
        let (status, c) = match exec::run_capped(
            p,
            std::time::Duration::from_secs(secs),
            exec::SHELL_CAPTURE_BYTES,
        ) {
            Ok(r) => r,
            Err(e) => return ToolResult::err(format!("workspace.shell: {e}")),
        };
        let (ok, mut out) = match status {
            Ok(s) => (s.success(), format!("exit: {}\n", exit_text(&s))),
            Err(exec::ExecError::TimedOut) => (
                false,
                format!("workspace.shell: timed out after {secs}s and was killed\n"),
            ),
            Err(e) => (false, format!("workspace.shell: {e}\n")),
        };
        section(&mut out, "stdout", &c.stdout, c.stdout_total);
        section(&mut out, "stderr", &c.stderr, c.stderr_total);
        ToolResult { ok, output: out }
    }
}

fn exit_text(status: &std::process::ExitStatus) -> String {
    match status.code() {
        Some(n) => n.to_string(),
        None => format!(
            "signal {}",
            std::os::unix::process::ExitStatusExt::signal(status).unwrap_or(0)
        ),
    }
}

pub struct CheckTool {
    pub ctx: Arc<ExecCtx>,
}

impl Tool for CheckTool {
    fn name(&self) -> &'static str {
        "workspace.check"
    }
    fn call(&self, args: &Map<String, Value>) -> ToolResult {
        if let Err(e) = parse_args::<NoArgs>(args) {
            return e;
        }
        let cfg = &self.ctx.cfg;
        let Some(argv) = &cfg.check_argv else {
            return ToolResult::err(
                "workspace.check is not configured on this runner (METRO_CHECK_ARGV unset)",
            );
        };
        let dir = match self.ctx.workdir("workspace.check") {
            Ok(d) => d,
            Err(e) => return e,
        };
        let p = match exec::prepare(argv, dir, &cfg.sandbox, false) {
            Ok(p) => p,
            Err(e) => return ToolResult::err(e.to_string()),
        };
        match exec::run_bounded(p, cfg.check_timeout) {
            Ok(c) => {
                let mut out = format!("exit: {}\n", exit_text(&c.status));
                section(&mut out, "stdout", &c.stdout, c.stdout_total);
                section(&mut out, "stderr", &c.stderr, c.stderr_total);
                ToolResult {
                    ok: c.status.success(),
                    output: out,
                }
            }
            Err(e) => ToolResult::err(format!("workspace.check: {e}")),
        }
    }
}

fn section(out: &mut String, name: &str, data: &[u8], total: u64) {
    out.push_str(&format!("--- {name} ---\n"));
    out.push_str(&lossy(data));
    if total > data.len() as u64 {
        out.push_str(&format!(
            "\n[metro-runner: {name} truncated, {total} bytes total]"
        ));
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
}

/// A session with the job's server (`server`, or the runner's only or
/// `default` one), with the server's name for its status.
fn mcp_session(
    ctx: &ExecCtx,
    tool: &str,
    server: Option<&str>,
) -> Result<(McpSession, String), ToolResult> {
    let cfg = &ctx.cfg;
    let s = cfg.caps.pick(server).map_err(ToolResult::err)?;
    let dir = ctx.workdir(tool)?;
    match McpSession::connect(&s.argv, &s.env, dir, &cfg.sandbox, cfg.caps.timeout(s)) {
        Ok(session) => Ok((session, s.name.clone())),
        Err(e) => {
            cfg.caps.failed(&s.name, &e);
            Err(ToolResult::err(e))
        }
    }
}

pub struct McpListTool {
    pub ctx: Arc<ExecCtx>,
}

impl Tool for McpListTool {
    fn name(&self) -> &'static str {
        "workspace.mcp_list"
    }
    fn call(&self, args: &Map<String, Value>) -> ToolResult {
        let a: McpListArgs = match parse_args(args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        let (mut s, server) =
            match mcp_session(&self.ctx, "workspace.mcp_list", a.server.as_deref()) {
                Ok(s) => s,
                Err(e) => return e,
            };
        let r = s.list_tools();
        s.close();
        let caps = &self.ctx.cfg.caps;
        match r {
            Ok(tools) => {
                caps.listed(
                    &server,
                    metro_runner_ext::mcp::tool_names(&tools),
                    tools.len(),
                );
                ToolResult::ok(serde_json::to_string_pretty(&tools).unwrap_or_default())
            }
            Err(e) => {
                caps.failed(&server, &e);
                ToolResult::err(e)
            }
        }
    }
}

pub struct McpCallTool {
    pub ctx: Arc<ExecCtx>,
}

impl Tool for McpCallTool {
    fn name(&self) -> &'static str {
        "workspace.mcp"
    }
    fn call(&self, args: &Map<String, Value>) -> ToolResult {
        let a: McpCallArgs = match parse_args(args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        if a.name.is_empty() || a.name.len() > 256 {
            return ToolResult::err("invalid arguments: `name` must be 1..=256 characters");
        }
        let arguments = a.arguments.unwrap_or_else(|| Value::Object(Map::new()));
        if !arguments.is_object() {
            return ToolResult::err("invalid arguments: `arguments` must be an object");
        }
        let (mut s, server) = match mcp_session(&self.ctx, "workspace.mcp", a.server.as_deref()) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let r = s.call_tool(&a.name, arguments);
        s.close();
        let caps = &self.ctx.cfg.caps;
        match r {
            Ok(v) => {
                caps.worked(&server);
                let (ok, text) = render_call_result(&v);
                ToolResult { ok, output: text }
            }
            Err(e) => {
                caps.failed(&server, &e);
                ToolResult::err(e)
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillArgs {
    name: String,
    #[serde(default)]
    path: Option<String>,
    /// `"runner"` (default): the runner's skills folder; `"project"`: the
    /// job folder's `.agents/skills` (`project_v1`).
    #[serde(default)]
    source: Option<String>,
}

/// `skill.read`: a skill's SKILL.md, another file in its folder, or the
/// listing of a folder in it. Read-only; nothing in a skill is executed.
/// No symlink is followed anywhere in the path, and `..` is refused.
/// `source: "project"` reads the job folder's `.agents/skills/<name>/`
/// under exactly the same rules.
pub struct SkillReadTool {
    pub cfg: Arc<Config>,
    /// The job's folder (for project skills).
    pub ws: Arc<Workspace>,
}

impl Tool for SkillReadTool {
    fn name(&self) -> &'static str {
        "skill.read"
    }
    fn call(&self, args: &Map<String, Value>) -> ToolResult {
        use metro_runner_ext::project::{self, Source};
        use metro_runner_ext::skills::{MAX_READ_BYTES, SKILL_FILE, valid_skill_name};
        let a: SkillArgs = match parse_args(args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        let source = match Source::parse(a.source.as_deref()) {
            Ok(s) => s,
            Err(e) => return ToolResult::err(e),
        };
        if !valid_skill_name(&a.name) {
            return ToolResult::err("invalid arguments: `name` is not a skill name");
        }
        let path = a
            .path
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| SKILL_FILE.into());
        if path.starts_with('/') || path.split(['/', '\\']).any(|c| c == "..") {
            return ToolResult::err("invalid arguments: `path` must stay inside the skill folder");
        }
        let fail = |e: crate::confine::ConfineError| {
            ToolResult::err(format!("skill.read {}/{path}: {e}", a.name))
        };
        let skill = match source {
            Source::Runner => {
                let Some(dir) = &self.cfg.caps.skills_dir else {
                    return ToolResult::err(
                        "skill.read: this runner has no skills folder configured",
                    );
                };
                let root = match Workspace::open(dir) {
                    Ok(r) => r,
                    Err(e) => return fail(e),
                };
                if let Err(e) = root.verify_root_path() {
                    return fail(e);
                }
                match root.open_dir_strict(&a.name) {
                    Ok(s) => s,
                    Err(e) => return fail(e),
                }
            }
            // The job's folder was checked before the job, and is held
            // open; no link is followed in `.agents/skills/<name>`.
            Source::Project => {
                let rel = format!("{}/{}", project::SKILLS_PATH, a.name);
                match self.ws.open_dir_strict(&rel) {
                    Ok(s) => s,
                    Err(crate::confine::ConfineError::NotFound) => {
                        return ToolResult::err(format!(
                            "skill.read: no project skill named {} in {}",
                            a.name,
                            project::SKILLS_PATH
                        ));
                    }
                    Err(e) => return fail(e),
                }
            }
        };
        match skill.is_dir_strict(&path) {
            Ok(true) => {
                return match skill.open_dir_strict(&path).and_then(|d| d.list(".")) {
                    Ok(l) => ToolResult::ok(serde_json::to_string_pretty(&l).unwrap_or_default()),
                    Err(e) => fail(e),
                };
            }
            Ok(false) => {}
            Err(e) => return fail(e),
        }
        match skill.read_strict(&path) {
            Ok(c) if c.text.len() > MAX_READ_BYTES || c.truncated => {
                let text = crate::util::truncate_utf8(c.text, MAX_READ_BYTES);
                ToolResult::ok(format!(
                    "{text}\n[metro-runner: file truncated, {} bytes total, first {} shown]",
                    c.size,
                    text.len()
                ))
            }
            Ok(c) => ToolResult::ok(c.text),
            Err(e) => fail(e),
        }
    }
}

/// `project.context` (`project_v1`): the job folder's project
/// instructions and project skills ([`metro_runner_ext::project`]).
pub struct ProjectContextTool {
    pub ws: Arc<Workspace>,
}

impl Tool for ProjectContextTool {
    fn name(&self) -> &'static str {
        metro_runner_ext::project::CONTEXT_JOB
    }
    fn call(&self, args: &Map<String, Value>) -> ToolResult {
        if let Err(e) = parse_args::<NoArgs>(args) {
            return e;
        }
        ToolResult::ok(metro_runner_ext::project::context(&*self.ws).to_json())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_listings_stay_valid_json() {
        let entry = |i: usize| crate::confine::DirEntry {
            name: format!("{i:04}{}", "\u{1}".repeat(250)),
            kind: "file",
            size: Some(1),
            modified: Some(1_700_000_000),
        };
        let l = crate::confine::Listing {
            path: ".".into(),
            entries: (0..2000).map(entry).collect(),
            truncated: false,
        };
        let out = listing_json(l);
        assert!(out.len() <= MAX_OUTPUT_BYTES);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["truncated"], true);
        assert!(v["entries"].as_array().unwrap().len() < 2000);
    }
    use serde_json::json;

    fn registry(dir: &std::path::Path, token: &str) -> Registry {
        let ws = std::fs::canonicalize(dir).unwrap();
        let w = ws.to_string_lossy().into_owned();
        let cfg = Config::from_lookup(|k| match k {
            "METRO_RUNNER_TOKEN" => Some(token.to_owned()),
            "METRO_WORKSPACE" => Some(w.clone()),
            _ => None,
        })
        .unwrap();
        let ws = Arc::new(Workspace::open(&ws).unwrap());
        match cfg.credential {
            Credential::Dedicated => Registry::standard(Arc::new(cfg), ws),
            Credential::Reusable => Registry::for_space(Arc::new(cfg), ws),
        }
    }

    fn shell(r: &Registry, args: Value) -> ToolResult {
        r.dispatch("workspace.shell", &args)
    }

    #[test]
    fn offers_write_and_shell() {
        let d = tempfile::tempdir().unwrap();
        let names = registry(d.path(), "tok").names();
        assert!(names.contains(&"workspace.write") && names.contains(&"workspace.shell"));
    }

    #[test]
    fn shell_runs_in_root_with_scrubbed_env() {
        let _spawning = crate::test_gate::spawning();
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        // SAFETY: test-only; read by the child through the allowlist filter.
        unsafe { std::env::set_var("METRO_RUNNER_TOKEN", "leak-me") };
        let r = registry(d.path(), "tok");
        let out = shell(&r, json!({"command": "pwd; env"}));
        assert!(out.ok, "{}", out.output);
        assert!(
            out.output.starts_with("exit: 0\n--- stdout ---\n"),
            "{}",
            out.output
        );
        assert!(out.output.contains(&format!("{}\n", root.display())));
        assert!(out.output.contains("TERM=dumb"));
        assert!(
            out.output
                .contains(&format!("METRO_SPACE_ROOT={}", root.display()))
        );
        assert!(!out.output.contains("leak-me"), "{}", out.output);
        for gone in ["METRO_RUNNER_TOKEN", "USER=", "LOGNAME=", "TMPDIR="] {
            assert!(!out.output.contains(gone), "{gone}: {}", out.output);
        }
    }

    #[test]
    fn shell_reports_exit_codes_and_stderr() {
        let _spawning = crate::test_gate::spawning();
        let d = tempfile::tempdir().unwrap();
        let r = registry(d.path(), "tok");
        let out = shell(&r, json!({"command": "echo oops >&2; exit 3"}));
        assert!(!out.ok);
        assert!(out.output.starts_with("exit: 3\n"), "{}", out.output);
        assert!(
            out.output.contains("--- stderr ---\noops\n"),
            "{}",
            out.output
        );
        // It can write in the root (the server's policy gates it).
        let out = shell(&r, json!({"command": "echo hi > made.txt"}));
        assert!(out.ok, "{}", out.output);
        assert_eq!(
            std::fs::read_to_string(d.path().join("made.txt")).unwrap(),
            "hi\n"
        );
    }

    #[test]
    fn shell_timeout_kills_and_keeps_output() {
        let _spawning = crate::test_gate::spawning();
        let d = tempfile::tempdir().unwrap();
        let r = registry(d.path(), "tok");
        let t = std::time::Instant::now();
        let out = shell(
            &r,
            json!({"command": "echo before; sleep 30", "timeout_secs": 1}),
        );
        assert!(t.elapsed() < std::time::Duration::from_secs(10));
        assert!(!out.ok);
        assert!(
            out.output
                .starts_with("workspace.shell: timed out after 1s"),
            "{}",
            out.output
        );
        assert!(out.output.contains("before"), "{}", out.output);
    }

    #[test]
    fn shell_output_is_bounded_per_stream() {
        let _spawning = crate::test_gate::spawning();
        let d = tempfile::tempdir().unwrap();
        let r = registry(d.path(), "tok");
        let out = shell(
            &r,
            json!({"command": "head -c 100000 /dev/zero | tr '\\000' a; head -c 70000 /dev/zero | tr '\\000' b >&2"}),
        );
        assert!(out.ok, "{}", out.output);
        assert!(
            out.output
                .contains("[metro-runner: stdout truncated, 100000 bytes total]")
        );
        assert!(
            out.output
                .contains("[metro-runner: stderr truncated, 70000 bytes total]")
        );
        let kept = out.output.matches('a').count();
        // The notes add a few more.
        assert!((exec::SHELL_CAPTURE_BYTES..exec::SHELL_CAPTURE_BYTES + 20).contains(&kept));
    }

    #[test]
    fn shell_rejects_bad_arguments() {
        let d = tempfile::tempdir().unwrap();
        let r = registry(d.path(), "tok");
        for args in [
            json!({"command": ""}),
            json!({"command": "  "}),
            json!({"command": "ls", "timeout_secs": 0}),
            json!({"command": "ls", "timeout_secs": 601}),
            json!({"command": "ls", "cwd": "/"}),
            json!({}),
        ] {
            assert!(!shell(&r, args.clone()).ok, "{args}");
        }
    }

    #[test]
    fn registered_runner_without_sandbox_runs_shell_but_not_check() {
        let _spawning = crate::test_gate::spawning();
        let d = tempfile::tempdir().unwrap();
        let r = registry(d.path(), "metro_rt_v2_test");
        assert!(shell(&r, json!({"command": "true"})).ok);
        let check = r.dispatch("workspace.check", &json!({}));
        assert!(!check.ok);
    }

    #[test]
    fn the_read_tool_refuses_text_that_is_not_utf8_instead_of_replacing_bytes() {
        let d = tempfile::tempdir().unwrap();
        let r = registry(d.path(), "tok");
        std::fs::write(d.path().join("latin1.txt"), b"caf\xe9").unwrap();
        let out = r.dispatch("workspace.read", &json!({"path": "latin1.txt"}));
        assert!(!out.ok, "{}", out.output);
        assert!(!out.output.contains('\u{fffd}'));
    }

    #[test]
    fn write_tool_reports_and_confines() {
        let d = tempfile::tempdir().unwrap();
        let r = registry(d.path(), "tok");
        let ok = r.dispatch(
            "workspace.write",
            &json!({"path": "a/b.txt", "content": "é"}),
        );
        assert_eq!(ok.output, "wrote 2 bytes to a/b.txt");
        assert!(ok.ok);
        assert!(
            !r.dispatch("workspace.write", &json!({"path": "../x", "content": ""}))
                .ok
        );
        assert!(!r.dispatch("workspace.write", &json!({"path": "x"})).ok);
    }

    #[test]
    fn write_tool_checks_the_hash_it_is_given() {
        use metro_runner_ext::files::{CONFLICT_MARKER, sha256_hex};
        let d = tempfile::tempdir().unwrap();
        let r = registry(d.path(), "tok");
        std::fs::write(d.path().join("f.txt"), "old").unwrap();
        let args = |content: &str, hash: &str| json!({"path": "f.txt", "content": content, "expected_sha256": hash});
        let ok = r.dispatch("workspace.write", &args("new", &sha256_hex(b"old")));
        assert!(ok.ok, "{}", ok.output);
        let stale = r.dispatch("workspace.write", &args("newer", &sha256_hex(b"old")));
        assert!(
            !stale.ok && stale.output.contains(CONFLICT_MARKER),
            "{}",
            stale.output
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("f.txt")).unwrap(),
            "new"
        );
        // Without a hash it overwrites, as ever.
        assert!(
            r.dispatch("workspace.write", &json!({"path": "f.txt", "content": "x"}))
                .ok
        );
    }
}
