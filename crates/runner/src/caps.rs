//! This runner's MCP servers and skills, with what it last learned about
//! them, and the report sent to the server
//! (`POST /v1/runner/capabilities`).
//!
//! The config file is read once at startup ([`crate::config`]); restart the
//! runner to apply changes to it. The skills folder is scanned again every
//! [`RESCAN`]. A report holds names, statuses, tool names and skill
//! descriptions only: never an argv, an env value or server stderr.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use metro_runner_ext::file::McpServer;
use metro_runner_ext::report::{self, Report, ServerReport, Status};
use metro_runner_ext::skills::{self, Scan};

/// How often the skills folder is scanned again.
pub const RESCAN: Duration = Duration::from_secs(60);
/// An unchanged report is sent again this often (the server shows its age).
pub const RESEND: Duration = Duration::from_secs(600);

pub struct Capabilities {
    servers: Vec<McpServer>,
    pub skills_dir: Option<PathBuf>,
    default_timeout: Duration,
    status: Mutex<BTreeMap<String, ServerReport>>,
    scan: Mutex<Scan>,
}

impl fmt::Debug for Capabilities {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Capabilities")
            .field("servers", &self.servers)
            .field("skills_dir", &self.skills_dir)
            .finish_non_exhaustive()
    }
}

impl Capabilities {
    pub fn new(
        servers: Vec<McpServer>,
        skills_dir: Option<PathBuf>,
        default_timeout: Duration,
    ) -> Self {
        let status = servers
            .iter()
            .map(|s| {
                (
                    s.name.clone(),
                    ServerReport {
                        name: s.name.clone(),
                        status: Status::Configured,
                        tool_count: None,
                        tools: Vec::new(),
                        reason: None,
                    },
                )
            })
            .collect();
        let scan = skills_dir.as_deref().map(skills::scan).unwrap_or_default();
        Capabilities {
            servers,
            skills_dir,
            default_timeout,
            status: Mutex::new(status),
            scan: Mutex::new(scan),
        }
    }

    pub fn servers(&self) -> &[McpServer] {
        &self.servers
    }

    pub fn server_names(&self) -> Vec<&str> {
        self.servers.iter().map(|s| s.name.as_str()).collect()
    }

    pub fn timeout(&self, s: &McpServer) -> Duration {
        s.timeout_secs
            .map(Duration::from_secs)
            .unwrap_or(self.default_timeout)
    }

    /// The server a job names; without a name, `default` if configured,
    /// else the only server (an older Metro server never names one).
    pub fn pick(&self, name: Option<&str>) -> Result<&McpServer, String> {
        match name {
            Some(n) => self.servers.iter().find(|s| s.name == n).ok_or_else(|| {
                format!(
                    "no MCP server named {:?} on this runner; configured: {}",
                    metro_runner_ext::clip(n, 64),
                    self.list_text()
                )
            }),
            None => {
                if let Some(s) = self
                    .servers
                    .iter()
                    .find(|s| s.name == metro_runner_ext::file::LEGACY_SERVER)
                {
                    return Ok(s);
                }
                match self.servers.as_slice() {
                    [] => Err("MCP is not configured on this runner (no MCP servers in \
                               METRO_RUNNER_CONFIG and METRO_MCP_ARGV unset)"
                        .into()),
                    [one] => Ok(one),
                    _ => Err(format!(
                        "this runner has several MCP servers; name one with `server`: {}",
                        self.list_text()
                    )),
                }
            }
        }
    }

    fn list_text(&self) -> String {
        if self.servers.is_empty() {
            "none".into()
        } else {
            self.server_names().join(", ")
        }
    }

    /// A listing worked: remember its tool names.
    pub fn listed(&self, server: &str, names: Vec<String>, total: usize) {
        self.update(server, |r| {
            r.status = Status::Ok;
            r.tool_count = Some(total.min(report::MAX_TOOL_COUNT as usize) as u32);
            r.tools = names;
            r.reason = None;
        });
    }

    /// A session worked (a call); keeps any known tools.
    pub fn worked(&self, server: &str) {
        self.update(server, |r| {
            r.status = Status::Ok;
            r.reason = None;
        });
    }

    /// A session failed. Only its fixed category is kept: the error can
    /// hold the MCP server's own text, which could echo the calling Space's
    /// files, and the report is shown in every Space this runner serves.
    /// The calling Space still gets the full error in the job result.
    pub fn failed(&self, server: &str, error: &str) {
        let why = report::reason::of(error);
        self.update(server, |r| {
            r.status = Status::Error;
            r.reason = Some(why.into());
        });
    }

    fn update(&self, server: &str, f: impl FnOnce(&mut ServerReport)) {
        if let Ok(mut m) = self.status.lock()
            && let Some(r) = m.get_mut(server)
        {
            f(r);
        }
    }

    pub fn rescan(&self) {
        if let Some(d) = &self.skills_dir {
            let s = skills::scan(d);
            if let Ok(mut g) = self.scan.lock() {
                *g = s;
            }
        }
    }

    pub fn has_skill(&self, name: &str) -> bool {
        self.scan
            .lock()
            .map(|s| s.skills.iter().any(|k| k.name == name))
            .unwrap_or(false)
    }

    /// The report. `mcp_disabled`: why this runner won't start MCP servers
    /// at all (for example a registered runner without the docker sandbox).
    pub fn report(&self, mcp_disabled: Option<&str>) -> Report {
        let mut servers: Vec<ServerReport> = self
            .status
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        if mcp_disabled.is_some() {
            // The only reason is the missing docker sandbox; the runner's
            // log has the long text.
            for s in &mut servers {
                s.status = Status::Disabled;
                s.reason = Some(report::reason::SANDBOX_REQUIRED.into());
            }
        }
        let scan = self.scan.lock().map(|s| s.clone()).unwrap_or_default();
        Report {
            mcp_servers: servers,
            skills: scan.skills,
            skill_issues: scan.issues,
            config_error: None,
        }
    }
}

/// Sends the report when it changes, and again every [`RESEND`].
pub struct Reporter {
    last: Option<String>,
    sent_at: Option<Instant>,
    scanned_at: Instant,
    /// The server doesn't know the endpoint (older than 0.7.0).
    unsupported: bool,
}

impl Default for Reporter {
    fn default() -> Self {
        Reporter {
            last: None,
            sent_at: None,
            scanned_at: Instant::now(),
            unsupported: false,
        }
    }
}

/// What the server said to a report.
pub enum Sent {
    Accepted,
    /// 404/405: the server predates capability reports.
    Unsupported,
    Failed(String),
}

impl Reporter {
    /// Called between jobs.
    pub fn tick(
        &mut self,
        caps: &Capabilities,
        mcp_disabled: Option<&str>,
        send: impl FnOnce(&str) -> Sent,
    ) {
        if self.unsupported {
            return;
        }
        if self.scanned_at.elapsed() >= RESCAN {
            caps.rescan();
            self.scanned_at = Instant::now();
        }
        let body = caps.report(mcp_disabled).to_json();
        let due = self.last.as_deref() != Some(body.as_str())
            || self.sent_at.is_none_or(|t| t.elapsed() >= RESEND);
        if !due {
            return;
        }
        match send(&body) {
            Sent::Accepted => {
                self.last = Some(body);
                self.sent_at = Some(Instant::now());
            }
            Sent::Unsupported => {
                eprintln!(
                    "metro-runner: the server doesn't accept MCP server and skill reports \
                     (older than Metro 0.7.0); not reporting them"
                );
                self.unsupported = true;
            }
            Sent::Failed(e) => {
                // Retried on the next tick; no backoff needed between jobs.
                eprintln!("metro-runner: capability report failed: {e}");
                self.sent_at = Some(Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> McpServer {
        McpServer {
            name: name.into(),
            argv: vec!["x".into(), "--token=sekrit".into()],
            timeout_secs: None,
            env: [("K".to_string(), "sekrit".to_string())].into(),
        }
    }

    #[test]
    fn picks_servers_like_before_with_names_when_several() {
        let c = Capabilities::new(vec![server("a")], None, Duration::from_secs(9));
        assert_eq!(c.pick(None).unwrap().name, "a");
        assert!(c.pick(Some("b")).is_err());
        let c = Capabilities::new(
            vec![server("a"), server("default")],
            None,
            Duration::from_secs(9),
        );
        assert_eq!(c.pick(None).unwrap().name, "default");
        let c = Capabilities::new(vec![server("a"), server("b")], None, Duration::from_secs(9));
        assert!(c.pick(None).unwrap_err().contains("a, b"));
        assert_eq!(c.pick(Some("b")).unwrap().name, "b");
        assert!(
            Capabilities::new(vec![], None, Duration::from_secs(9))
                .pick(None)
                .is_err()
        );
    }

    #[test]
    fn report_has_no_secrets_and_tracks_status() {
        let c = Capabilities::new(vec![server("a"), server("b")], None, Duration::from_secs(9));
        c.listed("a", vec!["t1".into()], 1);
        c.failed(
            "b",
            "MCP server exited before answering initialize\n--- server stderr ---\nsekrit",
        );
        let r = c.report(None);
        let j = r.to_json();
        assert!(!j.contains("sekrit"), "{j}");
        assert_eq!(r.mcp_servers[1].reason.as_deref(), Some("exited"));
        // A JSON-RPC error message is the server's own text: never reported.
        c.failed(
            "a",
            "MCP tools/call failed: [-32000] no such file MARKER.md",
        );
        let j = c.report(None).to_json();
        assert!(!j.contains("MARKER") && j.contains("call_failed"), "{j}");
        c.listed("a", vec!["t1".into()], 1);
        assert_eq!(r.mcp_servers[0].status, Status::Ok);
        assert_eq!(r.mcp_servers[0].tools, ["t1"]);
        assert_eq!(r.mcp_servers[1].status, Status::Error);
        assert!(r.validate().is_ok());
        let r = c.report(Some("needs docker"));
        assert!(r.mcp_servers.iter().all(
            |s| s.status == Status::Disabled && s.reason.as_deref() == Some("sandbox_required")
        ));
        assert!(r.validate().is_ok());
        assert!(!format!("{c:?}").contains("sekrit"));
    }

    #[test]
    fn reporter_sends_on_change_and_stops_on_old_servers() {
        let c = Capabilities::new(vec![server("a")], None, Duration::from_secs(9));
        let mut r = Reporter::default();
        let mut sent = 0;
        r.tick(&c, None, |_| {
            sent += 1;
            Sent::Accepted
        });
        r.tick(&c, None, |_| {
            sent += 1;
            Sent::Accepted
        });
        assert_eq!(sent, 1);
        c.listed("a", vec![], 0);
        r.tick(&c, None, |_| {
            sent += 1;
            Sent::Unsupported
        });
        c.worked("a");
        c.failed("a", "x");
        r.tick(&c, None, |_| {
            sent += 1;
            Sent::Accepted
        });
        assert_eq!(sent, 2);
    }
}
