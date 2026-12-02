//! Claim -> execute -> report loop.
//!
//! This runner starts each claimed job at most once: the tool call is never
//! retried, only the result POST is (with backoff, bounded attempts and time).
//! This is not an exactly-once guarantee. A job interrupted by a timeout,
//! shutdown or crash, or whose result is never acknowledged, may already
//! have had side effects (for example from the check or an MCP tool) without
//! the server ever receiving a result for it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::client::{Claim, Job, Liveness, ServerClient, valid_space_id};
use crate::config::Config;
use crate::confine::Workspace;
use crate::spaces::SpaceRoots;
use crate::tasks::TaskTable;
use crate::tools::{Registry, ToolResult};
use crate::util::{Backoff, sleep_interruptible};

/// How often a running shell job asks whether the server still wants it.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);

/// Asks the server about one running job until dropped; cancels that job
/// (by its serial in [`crate::JOBS`]) when the server no longer authorizes
/// it. Transport errors never cancel.
struct Heartbeat {
    stop: Arc<AtomicBool>,
}

impl Heartbeat {
    fn start(client: ServerClient, id: String, serial: u64) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        // Not joined: a request in flight must not delay the result.
        std::thread::spawn(move || {
            loop {
                let until = Instant::now() + HEARTBEAT_INTERVAL;
                while Instant::now() < until {
                    if flag.load(Ordering::SeqCst) || crate::shutdown_requested() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let gone = matches!(client.heartbeat(&id), Ok(Liveness::Gone));
                if gone {
                    // Keyed by serial: a late answer can't cancel the next job.
                    crate::JOBS.cancel(serial);
                    if !flag.load(Ordering::SeqCst) {
                        eprintln!("metro-runner: job {id}: cancelled by the server; stopping it");
                    }
                    return;
                }
            }
        });
        Heartbeat { stop }
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Run `update` (a self-update) with a hook it calls right before the
/// process is replaced: the new process is a new instance, so the tasks are
/// stopped first (`runner_shutdown`, last report; owner decision §9 Q5). If
/// `update` returns, the switch didn't happen: take starts again.
fn around_switch(
    tasks: Option<&Arc<TaskTable>>,
    client: &ServerClient,
    update: impl FnOnce(&mut dyn FnMut()),
) {
    let mut stopped = false;
    update(&mut || {
        if let Some(t) = tasks {
            stopped = true;
            t.shut_down_server(client);
        }
    });
    if stopped && let Some(t) = tasks {
        t.reopen();
    }
}

pub const RESULT_MAX_ATTEMPTS: u32 = 8;
pub const RESULT_MAX_ELAPSED: Duration = Duration::from_secs(300);

/// How a claimed job finds its tools.
pub enum Dispatch {
    /// Dedicated (legacy) credential: one registry over `METRO_WORKSPACE`.
    Dedicated(Registry),
    /// Reusable credential: a fresh registry per job over
    /// `spaces/<space_id>/`. There is no registry over the base.
    PerSpace {
        cfg: Arc<Config>,
        roots: Arc<SpaceRoots>,
    },
}

impl Dispatch {
    /// Run `job` in `folder`: the one its assignment chose, already checked
    /// and opened, instead of the default folder.
    fn run_in(
        &self,
        job: &Job,
        tasks: Option<&Arc<TaskTable>>,
        cfg: &Arc<Config>,
        folder: Workspace,
    ) -> ToolResult {
        let tasks = tasks.filter(|_| job.tool == metro_runner_ext::tasks::START_JOB);
        let registry = match cfg.credential {
            crate::config::Credential::Dedicated => {
                Registry::standard(cfg.clone(), Arc::new(folder))
            }
            crate::config::Credential::Reusable => {
                Registry::for_space(cfg.clone(), Arc::new(folder))
            }
        };
        match tasks {
            Some(t) => registry.start_task(t, job.space_id.as_deref(), &job.arguments),
            None => registry.dispatch(&job.tool, &job.arguments),
        }
    }

    fn run(&self, job: &Job, tasks: Option<&Arc<TaskTable>>) -> ToolResult {
        let tasks = tasks.filter(|_| job.tool == metro_runner_ext::tasks::START_JOB);
        let call = |r: &Registry| match tasks {
            Some(t) => r.start_task(t, job.space_id.as_deref(), &job.arguments),
            None => r.dispatch(&job.tool, &job.arguments),
        };
        match self {
            Dispatch::Dedicated(r) => call(r),
            Dispatch::PerSpace { cfg, roots } => {
                // parse_claim_for already refused these; checked again so no
                // code path can reach the base without a valid Space id.
                let Some(sid) = job.space_id.as_deref().filter(|s| valid_space_id(s)) else {
                    return ToolResult::err(
                        "refusing job: no valid space_id for a reusable runner credential",
                    );
                };
                let ws = match roots.open_space(sid) {
                    Ok(w) => w,
                    Err(e) => {
                        return ToolResult::err(format!(
                            "refusing job: cannot open the workspace for Space {sid}: {e}"
                        ));
                    }
                };
                call(&Registry::for_space(cfg.clone(), Arc::new(ws)))
            }
        }
    }
}

pub struct Runner {
    pub client: ServerClient,
    pub dispatch: Dispatch,
    pub poll_interval: Duration,
    pub error_backoff: Backoff,
    pub result_backoff: Backoff,
    /// Version reporting and the opt-in self-update.
    pub updates: crate::update::SelfUpdate,
    /// A version the server asked for on the last claim.
    pub update_request: Option<String>,
    /// MCP servers and skills to report, and why MCP is off, if it is.
    pub caps: Option<(Arc<crate::caps::Capabilities>, Option<String>)>,
    pub reporter: crate::caps::Reporter,
    /// Background tasks (`tasks_v1`), when this runner offers them.
    pub tasks: Option<Arc<TaskTable>>,
    /// Chosen folders (`folders_v1`): the policy that checks them and the
    /// config the tools of a job in one are built from. Without it a job that
    /// carries a folder or is a Chat's is refused.
    pub folders: Option<(Arc<crate::folders::FolderPolicy>, Arc<Config>)>,
}

/// Outcome of a single loop iteration, for tests and logging.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Idle,
    Ran {
        id: String,
        ok: bool,
        reported: bool,
    },
    ClaimError,
}

impl Runner {
    /// Dedicated (legacy) runner over one registry.
    pub fn new(client: ServerClient, registry: Registry, poll_interval: Duration) -> Self {
        Self::with_dispatch(client, Dispatch::Dedicated(registry), poll_interval)
    }

    /// Reusable runner: each job runs in its own Space's root under `roots`.
    pub fn per_space(
        client: ServerClient,
        cfg: Arc<Config>,
        roots: Arc<SpaceRoots>,
        poll_interval: Duration,
    ) -> Self {
        Self::with_dispatch(client, Dispatch::PerSpace { cfg, roots }, poll_interval)
    }

    pub fn with_dispatch(
        client: ServerClient,
        dispatch: Dispatch,
        poll_interval: Duration,
    ) -> Self {
        Runner {
            client,
            dispatch,
            poll_interval,
            error_backoff: Backoff::new(Duration::from_millis(500), Duration::from_secs(60)),
            result_backoff: Backoff::new(Duration::from_millis(250), Duration::from_secs(30)),
            updates: crate::update::SelfUpdate::report_only(crate::update::InstallKind::Unmanaged),
            update_request: None,
            caps: None,
            reporter: crate::caps::Reporter::default(),
            tasks: None,
            folders: None,
        }
    }

    /// Serve chosen folders (and say so in every claim).
    pub fn with_folders(
        mut self,
        policy: Arc<crate::folders::FolderPolicy>,
        cfg: Arc<Config>,
    ) -> Self {
        self.folders = Some((policy, cfg));
        self
    }

    /// Run one claimed job: a folder job, a job in the folder its assignment
    /// chose, or one in the default folder. A job that carries a folder (or
    /// is a Chat's) that can't be served as asked fails; it never runs in the
    /// default folder instead.
    fn run_job(&self, job: &Job) -> ToolResult {
        let tasks = self.tasks.as_ref();
        // A dedicated token never serves a Chat, with or without a chosen folder.
        if job.chat && matches!(self.dispatch, Dispatch::Dedicated(_)) {
            return ToolResult::err("refusing job: a dedicated runner never serves a Chat");
        }
        let Some((policy, cfg)) = &self.folders else {
            return if job.folder.is_some()
                || job.chat
                || metro_runner_ext::chosen::is_folder_job(&job.tool)
            {
                ToolResult::err("refusing job: this runner can't serve chosen folders")
            } else {
                self.dispatch.run(job, tasks)
            };
        };
        if let Some((ok, output)) = policy.control(job) {
            return if ok {
                ToolResult::ok(output)
            } else {
                ToolResult::err(output)
            };
        }
        if metro_runner_ext::chosen::is_folder_job(&job.tool) {
            return ToolResult::err("refusing job: not a folder job this runner knows");
        }
        match policy.open(job) {
            Some(Ok(ws)) => self.dispatch.run_in(job, tasks, cfg, ws),
            Some(Err(why)) => ToolResult::err(why),
            // A Chat that chose nothing works in its own default folder
            // (`spaces/<its scope id>/`, private), like a Space; a chosen one
            // that can't be used never gets here (the server fails a stale
            // choice, and `open` refuses an unusable one).
            None => self.dispatch.run(job, tasks),
        }
    }

    /// Run background tasks in `table` and start its task channel thread
    /// (independent of the claim loop, so stops and reads work while a long
    /// `workspace.shell` job runs).
    pub fn with_tasks(mut self, table: Arc<TaskTable>) -> Self {
        let client = self.client.clone();
        let t = table.clone();
        let spawned = std::thread::Builder::new()
            .name("metro-tasks".into())
            .spawn(move || t.run_server_channel(&client));
        if let Err(e) = spawned {
            // Tasks nobody reports on can't be stopped: refuse them.
            let why = format!("the task channel thread can't start ({e})");
            eprintln!("metro-runner: warning: background tasks are off: {why}");
            table.turn_off(why);
            if let Some((_, features)) = &mut self.updates.host {
                // The Files tab's contract doesn't depend on tasks.
                *features = metro_runner_ext::tasks::Features {
                    tasks_v1: false,
                    ..*features
                };
            }
        }
        self.tasks = Some(table);
        self
    }

    /// Stop every background task (`runner_shutdown`) and send the last
    /// report. At shutdown, and before a self-update replaces the process.
    fn shut_down_tasks(&self) {
        if let Some(t) = &self.tasks {
            let client = self.client.clone();
            t.shut_down_server(&client);
        }
    }

    /// Report these MCP servers and skills to the server between jobs.
    /// `mcp_disabled`: why this runner won't start MCP servers, if so.
    pub fn with_capabilities(
        mut self,
        caps: Arc<crate::caps::Capabilities>,
        mcp_disabled: Option<String>,
    ) -> Self {
        self.caps = Some((caps, mcp_disabled));
        self
    }

    fn report_capabilities(&mut self) {
        if let Some((caps, why)) = &self.caps {
            let client = &self.client;
            self.reporter
                .tick(caps, why.as_deref(), |body| client.post_capabilities(body));
        }
    }

    /// Set how this runner reports itself and whether it may self-update.
    pub fn with_updates(mut self, updates: crate::update::SelfUpdate) -> Self {
        self.updates = updates;
        self
    }

    /// Run until shutdown is requested.
    pub fn run(&mut self) {
        while !crate::shutdown_requested() {
            let step = self.step();
            if step != Step::ClaimError {
                self.report_capabilities();
            }
            // Between jobs only: the loop runs one job at a time, so nothing
            // is in flight here. On success this process is replaced.
            if let Some(version) = self.update_request.take() {
                let tasks = self.tasks.clone();
                let client = self.client.clone();
                let updates = &mut self.updates;
                around_switch(tasks.as_ref(), &client, |hook| {
                    updates.on_request_with(&version, hook)
                });
            }
            match step {
                Step::Idle => {
                    sleep_interruptible(self.poll_interval);
                }
                Step::Ran { .. } => {}
                Step::ClaimError => {
                    let d = self.error_backoff.next_delay();
                    sleep_interruptible(d);
                }
            }
        }
        eprintln!("metro-runner: shutdown requested, exiting");
        self.shut_down_tasks();
    }

    pub fn step(&mut self) -> Step {
        let mut body = self.updates.body();
        let advertised = if let Some(t) = &self.tasks {
            let mut value = serde_json::from_str(&body).expect("runner presence is JSON");
            let advertised = t.paging_advertisement(&mut value);
            if advertised {
                body = value.to_string();
            }
            advertised
        } else {
            false
        };
        let claimed = self
            .client
            .claim_with_paging(&body)
            .map(|(claim, update, offer)| {
                if advertised
                    && let Some(t) = &self.tasks
                    && let Some(offer) = offer
                {
                    t.accept_paging_offer(offer);
                }
                self.updates.claim_succeeded();
                self.update_request = update;
                claim
            });
        let (id, result) = match claimed {
            Ok(Claim::Idle) => {
                self.error_backoff.reset();
                return Step::Idle;
            }
            Ok(Claim::Job(job)) => {
                self.error_backoff.reset();
                match &job.space_id {
                    Some(sid) if matches!(self.dispatch, Dispatch::PerSpace { .. }) => {
                        eprintln!("metro-runner: job {} tool {} space {sid}", job.id, job.tool)
                    }
                    _ => eprintln!("metro-runner: job {} tool {}", job.id, job.tool),
                }
                let started = Instant::now();
                let serial = crate::JOBS.begin();
                let beat = (job.tool == "workspace.shell")
                    .then(|| Heartbeat::start(self.client.clone(), job.id.clone(), serial));
                let r = self.run_job(&job);
                drop(beat);
                crate::JOBS.end(serial);
                eprintln!(
                    "metro-runner: job {} finished ok={} in {:.1}s ({} bytes)",
                    job.id,
                    r.ok,
                    started.elapsed().as_secs_f64(),
                    r.output.len()
                );
                (job.id, r)
            }
            Ok(Claim::Invalid { id, reason }) => {
                self.error_backoff.reset();
                eprintln!("metro-runner: job {id} rejected: {reason}");
                (id, ToolResult::err(reason))
            }
            Err(e) => {
                eprintln!(
                    "metro-runner: claim failed ({}): {e}",
                    if e.retryable {
                        "transient"
                    } else {
                        "non-transient"
                    }
                );
                return Step::ClaimError;
            }
        };
        let reported = self.report(&id, &result);
        Step::Ran {
            id,
            ok: result.ok,
            reported,
        }
    }

    /// POST the result, retrying transient failures. Retries only the
    /// delivery, never the tool call; returns false if no attempt was
    /// acknowledged.
    fn report(&mut self, id: &str, r: &ToolResult) -> bool {
        self.result_backoff.reset();
        let start = Instant::now();
        for attempt in 1..=RESULT_MAX_ATTEMPTS {
            match self.client.post_result(id, r.ok, &r.output) {
                Ok(()) => return true,
                Err(e) if !e.retryable => {
                    eprintln!("metro-runner: job {id}: result rejected, not retrying: {e}");
                    return false;
                }
                Err(e) => {
                    eprintln!(
                        "metro-runner: job {id}: result attempt {attempt}/{RESULT_MAX_ATTEMPTS} failed: {e}"
                    );
                    if attempt == RESULT_MAX_ATTEMPTS || start.elapsed() >= RESULT_MAX_ELAPSED {
                        break;
                    }
                    let d = self.result_backoff.next_delay();
                    if !sleep_interruptible(d) {
                        // Shutting down: one last immediate attempt.
                        return self.client.post_result(id, r.ok, &r.output).is_ok();
                    }
                }
            }
        }
        eprintln!("metro-runner: job {id}: giving up on reporting result");
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use metro_runner_ext::tasks::{StartArgs, StartState, task_id};

    fn start(t: &Arc<TaskTable>, ws: &std::path::Path, n: u64) -> StartState {
        let p = crate::exec::prepare_task(
            "sleep 60",
            ws,
            &crate::config::Sandbox::None,
            &task_id(n),
            t.instance(),
        )
        .unwrap();
        let args = StartArgs {
            task_id: task_id(n),
            command: "sleep 60".into(),
            label: None,
        };
        t.start("s-1", &args, p).map(|r| r.state).unwrap()
    }

    #[test]
    fn a_self_update_stops_tasks_before_the_switch_and_reopens_if_it_fails() {
        let _spawning = crate::test_gate::spawning();
        let ws = tempfile::tempdir().unwrap();
        let t = TaskTable::with_grace(
            "ri-00000000000000c1".into(),
            Ok(None),
            Duration::from_millis(300),
        );
        assert_eq!(start(&t, ws.path(), 1), StartState::Running);
        // Nothing listens there: the last report fails, which is fine.
        let client = ServerClient::with("http://127.0.0.1:9", "tok", Duration::from_secs(1));
        let mut seen_at_exec = None;
        around_switch(Some(&t), &client, |hook| {
            hook();
            // Where the exec happens: every task already ended.
            seen_at_exec = Some(t.running());
            // ...and the exec failed: return.
        });
        assert_eq!(seen_at_exec, Some(0));
        assert_eq!(start(&t, ws.path(), 2), StartState::Running, "reopened");
        t.stop_all(metro_runner_ext::tasks::EndedReason::Requested);
        assert!(t.wait_all_ended(Duration::from_secs(5)));

        // An update that never reaches the switch stops nothing.
        assert_eq!(start(&t, ws.path(), 3), StartState::Running);
        around_switch(Some(&t), &client, |_| {});
        assert_eq!(t.running(), 1);
        t.stop_all(metro_runner_ext::tasks::EndedReason::Requested);
        assert!(t.wait_all_ended(Duration::from_secs(5)));
    }
}
