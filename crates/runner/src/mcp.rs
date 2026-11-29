//! Stdio MCP sessions over [`crate::exec`], one server process per job. The
//! protocol itself is [`metro_runner_ext::mcp`], shared with the desktop's
//! built-in runner.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::Sandbox;
use crate::exec::{self, Interactive, LineRecv};
use metro_runner_ext::mcp::{self as proto, Incoming, MAX_INTERLEAVED, ToolPages};

pub use metro_runner_ext::mcp::{PROTOCOL_VERSION, SUPPORTED_VERSIONS, render_call_result};

pub struct McpSession {
    proc: Option<Interactive>,
    next_id: u64,
    deadline: Instant,
    pub server_info: Value,
    pub protocol_version: String,
}

impl McpSession {
    /// Spawn the server and perform the initialize handshake. `env` adds the
    /// server's configured literal variables to its cleared environment.
    pub fn connect(
        argv: &[String],
        env: &BTreeMap<String, String>,
        workspace: &Path,
        sandbox: &Sandbox,
        timeout: Duration,
    ) -> Result<Self, String> {
        let deadline = Instant::now() + timeout;
        let prepared = exec::prepare_with_env(argv, env, workspace, sandbox, true)
            .map_err(|e| e.to_string())?;
        let proc = Interactive::spawn(prepared, proto::MAX_LINE).map_err(|e| e.to_string())?;
        let mut s = McpSession {
            proc: Some(proc),
            next_id: 1,
            deadline,
            server_info: Value::Null,
            protocol_version: String::new(),
        };
        let init = s.request(
            "initialize",
            proto::initialize_params("metro-runner", env!("CARGO_PKG_VERSION")),
        )?;
        let (v, info) = match proto::check_initialize(&init) {
            Ok(x) => x,
            Err(e) => return Err(s.fail(e)),
        };
        s.protocol_version = v;
        s.server_info = info;
        s.send(proto::notification("notifications/initialized", None))?;
        Ok(s)
    }

    fn proc(&mut self) -> &mut Interactive {
        self.proc.as_mut().expect("session open")
    }

    /// Attach stderr from the server to an error message.
    fn fail(&mut self, msg: String) -> String {
        let tail = match self.proc.take() {
            Some(p) => p.shutdown(Duration::from_millis(200)),
            None => String::new(),
        };
        let tail = tail.trim();
        if tail.is_empty() {
            msg
        } else {
            let tail = crate::util::truncate_utf8(tail.to_string(), 4096);
            format!("{msg}\n--- server stderr ---\n{tail}")
        }
    }

    fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        let r = self.proc().send_line(bytes);
        r.map_err(|e| self.fail(format!("MCP server: {e}")))
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(proto::request(id, method, params))?;
        for _ in 0..MAX_INTERLEAVED {
            let deadline = self.deadline;
            let line = match self.proc().recv_line(deadline) {
                LineRecv::Line(l) => l,
                LineRecv::Eof => {
                    return Err(self.fail(format!("MCP server exited before answering {method}")));
                }
                LineRecv::TimedOut => {
                    return Err(self.fail(format!("MCP server timed out during {method}")));
                }
                LineRecv::Shutdown => return Err(self.fail("runner is shutting down".into())),
                LineRecv::Err(e) => return Err(self.fail(format!("MCP server output error: {e}"))),
            };
            match proto::classify(&line, id, method) {
                Incoming::Reply(r) => self.send(r)?,
                Incoming::Skip => {}
                Incoming::Response(r) => return r,
                Incoming::Fatal(e) => return Err(self.fail(e)),
            }
        }
        Err(self.fail(format!(
            "too many unrelated MCP messages while waiting for {method}"
        )))
    }

    pub fn list_tools(&mut self) -> Result<Vec<Value>, String> {
        let mut pages = ToolPages::default();
        loop {
            let r = self.request("tools/list", pages.params())?;
            if !pages.add(&r)? {
                return Ok(pages.finish());
            }
        }
    }

    pub fn call_tool(&mut self, name: &str, arguments: Value) -> Result<Value, String> {
        self.request("tools/call", proto::call_params(name, arguments))
    }

    pub fn close(mut self) {
        if let Some(p) = self.proc.take() {
            let _ = p.shutdown(Duration::from_secs(2));
        }
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        if let Some(p) = self.proc.take() {
            let _ = p.shutdown(Duration::from_millis(500));
        }
    }
}
