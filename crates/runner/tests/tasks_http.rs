//! Background tasks end to end against a mock server: the claim body's
//! platform and features, a claimed `workspace.task_start` job, and the task
//! channel (reports, a stop order, a 401).

mod common;

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{MockServer, Req, Resp, config};
use metro_runner::client::ServerClient;
use metro_runner::confine::Workspace;
use metro_runner::runner::{Runner, Step};
use metro_runner::tasks::{self, TaskTable};
use metro_runner::tools::Registry;
use metro_runner::update::{InstallKind, SelfUpdate};
use metro_runner_ext::tasks::{
    EndedHow, EndedReason, ReportedState, StartResult, StartState, TaskReport,
};
use serde_json::Value;

const TK: &str = "tk-00000000000000a1";

#[test]
fn negotiates_paging_only_from_a_single_canonical_successful_claim_offer() {
    use metro_runner_ext::tasks::paging as protocol;
    let ws = tempfile::tempdir().unwrap();
    let stage = Arc::new(AtomicU16::new(0));
    let mode = stage.clone();
    let srv = MockServer::start(move |req, _| match req.path.as_str() {
        "/v1/runner/claim" => {
            let val: Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(
                protocol::advertised_instance(val["runner"].as_object().unwrap()),
                Some("ri-00000000000000ab")
            );
            assert_eq!(req.headers["authorization"], "Bearer test-token");
            let mut r = Resp::new(204, "");
            let values: &[&str] = match mode.load(Ordering::SeqCst) {
                0 => &[], // Old server ignores the additive advertisement.
                1 => &["0", "0"],
                2 => &["00"],
                3 => {
                    r.status = 503;
                    &["0"]
                }
                _ => &["0"],
            };
            r.headers.extend(
                values
                    .iter()
                    .map(|v| (protocol::OFFER_HEADER.into(), (*v).into())),
            );
            r
        }
        "/v1/runner/tasks" => Resp::new(200, "{}"),
        protocol::OPEN_PATH => {
            let open = protocol::OpenRequest::parse(req.body.as_bytes()).unwrap();
            assert_eq!(open.previous_epoch, 0);
            assert_eq!(open.instance, "ri-00000000000000ab");
            Resp::new(
                200,
                r#"{"epoch":1,"next":{"snapshot":1,"page":0},"sweep_pending":false}"#,
            )
        }
        protocol::REPORT_PATH => {
            let request = protocol::Request::parse(req.body.as_bytes())
                .unwrap()
                .request;
            assert_eq!(request.epoch, 1);
            let (disposition, next) = if let Some(p) = request.page {
                assert!(p.tasks.is_empty() && p.final_page);
                (
                    protocol::Disposition::Ack {
                        accepted: p.position,
                    },
                    p.position.after(true).unwrap(),
                )
            } else {
                (protocol::Disposition::Control, protocol::Position::FIRST)
            };
            let reply = protocol::Reply {
                progress: protocol::Progress {
                    disposition,
                    next,
                    sweep_pending: false,
                },
                orders: Default::default(),
            };
            Resp::new(200, &String::from_utf8(reply.encode().unwrap()).unwrap())
        }
        _ => Resp::new(204, ""),
    });
    let table = TaskTable::new("ri-00000000000000ab".into(), Ok(None));
    let mut r = runner(&srv.url, ws.path()).with_tasks(table);
    assert_eq!(r.step(), Step::Idle);
    assert!(wait_for(|| !reports(&srv.requests()).is_empty()));
    for stage_value in [1, 2, 3] {
        stage.store(stage_value, Ordering::SeqCst);
        assert_eq!(
            r.step(),
            if stage_value == 3 {
                Step::ClaimError
            } else {
                Step::Idle
            }
        );
        assert!(!srv.requests().iter().any(|r| r.path == protocol::OPEN_PATH));
    }
    let legacy = reports(&srv.requests()).len();
    stage.store(4, Ordering::SeqCst);
    assert_eq!(r.step(), Step::Idle);
    assert!(wait_for(|| srv
        .requests()
        .iter()
        .any(|r| r.path == protocol::REPORT_PATH)));
    assert_eq!(reports(&srv.requests()).len(), legacy);
}

#[test]
fn a_healthy_slow_page_does_not_block_stop_and_read_control() {
    use metro_runner_ext::tasks::{ReadOrder, TaskOrders, paging as protocol, read_id};
    let ws = tempfile::tempdir().unwrap();
    let slow = Duration::from_secs(11);
    let page_started = Arc::new(Mutex::new(None::<Instant>));
    let started = page_started.clone();
    let claims = AtomicU16::new(0);
    let (answered, answer) = std::sync::mpsc::channel();
    let (advanced, advance) = std::sync::mpsc::channel();
    let srv = MockServer::start_concurrent(move |req, _| {
        assert_eq!(req.headers["authorization"], "Bearer test-token");
        match req.path.as_str() {
            "/v1/runner/claim" if claims.fetch_add(1, Ordering::SeqCst) == 0 => {
                Resp::new(200, &start_job("echo ready; sleep 60"))
            }
            "/v1/runner/claim" => {
                let mut r = Resp::new(204, "");
                r.headers.push((protocol::OFFER_HEADER.into(), "0".into()));
                r
            }
            "/v1/runner/tasks" => Resp::new(200, "{}"),
            protocol::OPEN_PATH => Resp::new(
                200,
                r#"{"epoch":1,"next":{"snapshot":1,"page":0},"sweep_pending":false}"#,
            ),
            protocol::REPORT_PATH => {
                let req = protocol::Request::parse(req.body.as_bytes())
                    .unwrap()
                    .request;
                let mut orders = TaskOrders::default();
                let (next, disposition, sweep_pending) = if let Some(page) = req.page {
                    let next = page.position.after(page.final_page).unwrap();
                    let first = page.position == protocol::Position::FIRST;
                    if first {
                        assert!(started.lock().unwrap().replace(Instant::now()).is_none());
                        std::thread::sleep(slow);
                    } else {
                        let at = started.lock().unwrap().unwrap();
                        assert!(at.elapsed() >= slow);
                        let _ = advanced.send(page.position);
                    }
                    (
                        next,
                        protocol::Disposition::Ack {
                            accepted: page.position,
                        },
                        first,
                    )
                } else {
                    let at = *started.lock().unwrap();
                    if let Some(at) = at {
                        if let Some(read) = req.reads.first() {
                            assert_eq!(read.id, read_id(1));
                            assert_eq!(read.text.as_deref(), Some("ready\n"));
                            let _ = answered.send(at.elapsed());
                        }
                        orders.stop.push(TK.into());
                        orders.reads.push(ReadOrder {
                            id: read_id(1),
                            task_id: TK.into(),
                            offset: None,
                            max: 1024,
                        });
                    }
                    let next = if at.is_some() {
                        protocol::Position::FIRST.after(true).unwrap()
                    } else {
                        protocol::Position::FIRST
                    };
                    (next, protocol::Disposition::Control, false)
                };
                let reply = protocol::Reply {
                    progress: protocol::Progress {
                        disposition,
                        next,
                        sweep_pending,
                    },
                    orders,
                };
                Resp::new(200, &String::from_utf8(reply.encode().unwrap()).unwrap())
            }
            _ => Resp::new(204, ""),
        }
    });
    let table = TaskTable::with_grace(
        "ri-00000000000000a1".into(),
        Ok(None),
        Duration::from_millis(500),
    );
    let mut r =
        runner_with_timeout(&srv.url, ws.path(), Duration::from_secs(20)).with_tasks(table.clone());
    assert!(matches!(
        r.step(),
        Step::Ran {
            ok: true,
            reported: true,
            ..
        }
    ));
    assert_eq!(table.running(), 1);
    assert_eq!(r.step(), Step::Idle);
    let read_at = answer
        .recv_timeout(Duration::from_secs(9))
        .expect("read while page is pending");
    assert!(read_at < Duration::from_secs(9));
    assert!(wait_for(|| table.running() == 0));
    assert!(page_started.lock().unwrap().unwrap().elapsed() < slow);
    assert_eq!(
        advance.recv_timeout(Duration::from_secs(15)).unwrap(),
        protocol::Position::FIRST.after(true).unwrap()
    );
}

#[test]
fn live_docker_task_starts_after_create_and_confirms_stop() {
    let Ok(image) = std::env::var("METRO_TEST_DOCKER_IMAGE") else {
        return;
    };
    use metro_runner::exec::{ContainerRef, Prepared};
    let dir = tempfile::tempdir().unwrap();
    let (state, _) = tasks::StateFile::open(&dir.path().join("journal"), "fixture").unwrap();
    let path = state.path().to_owned();
    let table = TaskTable::new("ri-00000000000000c4".into(), Ok(Some(state)));
    let command = "echo started; sleep 30";
    // Exercise the real daemon's create/attach/stop handshake without
    // depending on its bind-mount filesystem. Sandbox argv has its own test.
    let container = ContainerRef {
        docker_bin: "docker".into(),
        name: format!(
            "metro-runner-{}-{:016x}",
            std::process::id(),
            metro_runner::util::random_u64()
        ),
    };
    let mut create = std::process::Command::new(&container.docker_bin);
    create.args([
        "create",
        "--pull=never",
        "--rm",
        "--name",
        &container.name,
        "--entrypoint",
        "/bin/sh",
        &image,
        "-c",
        command,
    ]);
    for key in metro_runner::exec::DOCKER_CLI_ENV_ALLOWLIST {
        if let Some(value) = std::env::var_os(key) {
            create.env(key, value);
        }
    }
    let prepared = Prepared {
        command: create,
        container: Some(container.clone()),
    };
    struct Remove {
        journal: std::path::PathBuf,
        extra: Vec<String>,
    }
    impl Drop for Remove {
        fn drop(&mut self) {
            if let Ok(bytes) = std::fs::read(&self.journal)
                && let Ok(doc) = serde_json::from_slice::<Value>(&bytes)
                && let Some(id) = doc["tasks"][0]["docker_id"].as_str()
            {
                self.extra.push(id.into());
            }
            for id in &self.extra {
                let _ = std::process::Command::new("docker")
                    .args(["rm", "-f", id])
                    .output();
            }
        }
    }
    let mut cleanup = Remove {
        journal: path.clone(),
        extra: vec![],
    };
    let result = table
        .start(
            "s-1",
            &metro_runner_ext::tasks::StartArgs {
                task_id: TK.into(),
                command: command.into(),
                label: None,
            },
            prepared,
        )
        .unwrap();
    assert_eq!(result.state, StartState::Running);
    let tail = Mutex::new(result.tail);
    assert!(
        wait_for(|| {
            table
                .report_once(&|body| {
                    let report = TaskReport::parse(body.as_bytes()).unwrap();
                    if let Some(text) = &report.tasks[0].tail {
                        *tail.lock().unwrap() = text.clone();
                    }
                    tasks::Exchange::answered(200, b"{}".to_vec())
                })
                .unwrap()
                .unwrap();
            tail.lock().unwrap().contains("started")
        }),
        "task never printed its output: {}; Docker inspect: {:?}",
        tail.lock().unwrap(),
        std::process::Command::new("docker")
            .args(["inspect", "--format", "{{json .State}}", &container.name])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    );
    assert!(!tail.lock().unwrap().contains("created"));
    let state: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let original = state["tasks"][0]["docker_id"].as_str().unwrap();
    cleanup.extra.push(original.into());
    let docker = |args: &[&str]| {
        let out = std::process::Command::new("docker")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    docker(&["rename", original, &format!("{}-original", container.name)]);
    let replacement = docker(&[
        "create",
        "--pull=never",
        "--name",
        &container.name,
        &image,
        "true",
    ]);
    cleanup.extra.push(replacement.clone());
    table.stop(TK, EndedReason::Requested);
    assert!(table.wait_all_ended(Duration::from_secs(20)));
    assert!(docker(&["ps", "-aq", "--filter", &format!("id={original}")]).is_empty());
    assert_eq!(
        docker(&["inspect", "--format", "{{.Id}}", &container.name]),
        replacement
    );
    table
        .report_once(&|body| {
            let report = TaskReport::parse(body.as_bytes()).unwrap();
            let end = report.tasks[0].ended.unwrap();
            assert_eq!(
                (end.how, end.reason),
                (EndedHow::Stopped, Some(EndedReason::Requested))
            );
            tasks::Exchange::answered(200, b"{}".to_vec())
        })
        .unwrap()
        .unwrap();
}

#[test]
fn startup_identity_fences_competitors_and_binds_the_journal_across_restarts() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Child, Command, Stdio};

    struct Running(Child);
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let ws = tempfile::tempdir().unwrap();
    let ws = fs::canonicalize(ws.path()).unwrap();
    let state = tempfile::tempdir().unwrap();
    fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
    for (bad, pending_after_crash) in [
        (None, false),
        (None, true),
        (
            Some("{\"version\":900,\"instance\":\"ri-00000000000000aa\",\"tasks\":[]}"),
            false,
        ),
        (Some("{"), false),
    ] {
        let other_state = tempfile::tempdir().unwrap();
        fs::set_permissions(other_state.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let srv = MockServer::start(|req, _| match req.path.as_str() {
            "/v1/runner/tasks" => Resp::new(200, "{}"),
            _ => Resp::new(204, ""),
        });
        let journal = state.path().join(format!(
            "tasks-state-{}.json",
            tasks::state_key(&srv.url, &ws)
        ));
        if let Some(bad) = bad {
            fs::write(&journal, bad).unwrap();
            fs::set_permissions(&journal, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let command = |state: &std::path::Path| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_metro-runner"));
            cmd.env_clear()
                .env("HOME", state)
                .env("METRO_RUNNER_TOKEN", "test-token")
                .env("METRO_SERVER_URL", &srv.url)
                .env("METRO_WORKSPACE", &ws)
                .env("METRO_POLL_INTERVAL_MS", "60000")
                .env(tasks::STATE_DIR_ENV, state)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            cmd
        };
        let first = Running(command(state.path()).spawn().unwrap());
        let claim = |n| {
            srv.requests()
                .into_iter()
                .filter(|r| r.path == "/v1/runner/claim")
                .nth(n)
        };
        assert!(wait_for(|| claim(0).is_some()));
        let presence: Value = serde_json::from_str(&claim(0).unwrap().body).unwrap();
        let offers = presence["runner"]["features"].as_array().unwrap();
        if let Some(bad) = bad {
            // Chosen folders and the Files tab are served with or without
            // background tasks.
            assert_eq!(offers, &["files_v1", "folders_v1", "project_v1"]);
            assert!(reports(&srv.requests()).is_empty());
            assert_eq!(fs::read_to_string(&journal).unwrap(), bad);
        } else {
            assert_eq!(
                offers,
                &[
                    "tasks_v1",
                    "files_v1",
                    "folders_v1",
                    "project_v1",
                    "tasks_paged_v1"
                ]
            );
            assert!(wait_for(|| !reports(&srv.requests()).is_empty()));
        }
        let report_count = reports(&srv.requests()).len();
        let mut second = Running(command(other_state.path()).spawn().unwrap());
        let mut status = None;
        assert!(wait_for(|| {
            status = second.0.try_wait().unwrap();
            status.is_some()
        }));
        assert_eq!(status.unwrap().code(), Some(75));
        assert_eq!(reports(&srv.requests()).len(), report_count);
        assert_eq!(fs::read_dir(other_state.path()).unwrap().count(), 0);
        assert_eq!(
            srv.requests()
                .iter()
                .filter(|r| r.path == "/v1/runner/claim")
                .count(),
            1
        );

        drop(first); // Kill without graceful shutdown (crash).
        if pending_after_crash {
            // Model an unresolved Docker create left by the crashed runner.
            let mut doc: tasks::StateDoc =
                serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
            doc.tasks.push(tasks::StateTask {
                id: TK.into(),
                pid: i32::MAX,
                pgid: i32::MAX,
                start_time: 1,
                container: Some("metro-runner-1".into()),
                docker_created: false,
                docker_id: None,
            });
            fs::write(&journal, serde_json::to_vec(&doc).unwrap()).unwrap();
        }
        let previous = fs::read(&journal).unwrap();
        let log = tempfile::NamedTempFile::new().unwrap();
        let changed = Running(
            command(other_state.path())
                .stderr(Stdio::from(log.reopen().unwrap()))
                .spawn()
                .unwrap(),
        );
        assert!(wait_for(|| claim(1).is_some()));
        let presence: Value = serde_json::from_str(&claim(1).unwrap().body).unwrap();
        let offers = presence["runner"]["features"].as_array().unwrap();
        if bad.is_none() && !pending_after_crash {
            assert_eq!(
                offers,
                &[
                    "tasks_v1",
                    "files_v1",
                    "folders_v1",
                    "project_v1",
                    "tasks_paged_v1"
                ]
            );
            assert!(wait_for(|| reports(&srv.requests()).len() > report_count));
            assert!(
                other_state
                    .path()
                    .join(journal.file_name().unwrap())
                    .exists()
            );
        } else {
            assert_eq!(offers, &["files_v1", "folders_v1", "project_v1"]);
            assert_eq!(reports(&srv.requests()).len(), report_count);
            assert!(
                !other_state
                    .path()
                    .join(journal.file_name().unwrap())
                    .exists()
            );
            let log = fs::read_to_string(log.path()).unwrap();
            assert!(
                log.contains(journal.to_str().unwrap()) && log.contains(tasks::STATE_DIR_ENV),
                "{log}"
            );
        }
        assert_eq!(fs::read(&journal).unwrap(), previous);
        drop(changed);
    }
}

fn runner(server: &str, ws: &std::path::Path) -> Runner {
    runner_with_timeout(server, ws, Duration::from_secs(5))
}

fn runner_with_timeout(server: &str, ws: &std::path::Path, timeout: Duration) -> Runner {
    let cfg = config(ws, &[]);
    let client = ServerClient::with(server, cfg.token.expose(), timeout);
    let w = Workspace::open(&cfg.workspace).unwrap();
    let platform = tasks::host_platform(&cfg);
    Runner::new(
        client,
        Registry::standard(Arc::new(cfg), Arc::new(w)),
        Duration::from_millis(10),
    )
    .with_updates(
        SelfUpdate::report_only(InstallKind::Unmanaged).with_host(platform, tasks::FEATURES),
    )
}

fn start_job(command: &str) -> String {
    serde_json::json!({
        "id": "job-1",
        "tool": "workspace.task_start",
        "space_id": "s-1",
        "arguments": {"task_id": TK, "command": command, "label": "dev server"}
    })
    .to_string()
}

fn reports(reqs: &[Req]) -> Vec<TaskReport> {
    reqs.iter()
        .filter(|r| r.path == "/v1/runner/tasks")
        .map(|r| TaskReport::parse(r.body.as_bytes()).unwrap())
        .collect()
}

fn wait_for(mut f: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn a_claimed_start_runs_in_the_background_and_obeys_a_stop() {
    let ws = tempfile::tempdir().unwrap();
    // Reports get `{}` until the test asks for a stop.
    let stop = Arc::new(Mutex::new(false));
    let s = stop.clone();
    let srv = MockServer::start(move |req, _| match req.path.as_str() {
        "/v1/runner/claim" if req.body.contains("\"tasks_v1\"") => {
            Resp::new(200, &start_job("echo ready; sleep 60"))
        }
        "/v1/runner/tasks" if *s.lock().unwrap() => {
            Resp::new(200, &format!(r#"{{"stop":["{TK}"],"future":1}}"#))
        }
        "/v1/runner/tasks" => Resp::new(200, "{}"),
        _ => Resp::new(204, ""),
    });
    let table = TaskTable::with_grace(
        "ri-00000000000000a1".into(),
        Ok(None),
        Duration::from_millis(500),
    );
    let mut r = runner(&srv.url, ws.path()).with_tasks(table.clone());
    let at = Instant::now();
    assert_eq!(
        r.step(),
        Step::Ran {
            id: "job-1".into(),
            ok: true,
            reported: true
        }
    );
    assert!(
        at.elapsed() < Duration::from_secs(5),
        "the start answers at once"
    );
    let reqs = srv.requests();
    let claim = reqs.iter().find(|q| q.path == "/v1/runner/claim").unwrap();
    let claim: Value = serde_json::from_str(&claim.body).unwrap();
    assert_eq!(
        claim["runner"]["features"],
        serde_json::json!([
            "tasks_v1",
            "files_v1",
            "folders_v1",
            "project_v1",
            "tasks_paged_v1"
        ])
    );
    assert_eq!(claim["runner"]["platform"]["os"], "linux");
    assert_eq!(claim["runner"]["platform"]["shell"], "/bin/sh");
    assert_eq!(claim["runner"]["platform"]["sandbox"], "none");
    let result = reqs
        .iter()
        .find(|q| q.path == "/v1/runner/jobs/job-1/result")
        .unwrap();
    let v: Value = serde_json::from_str(&result.body).unwrap();
    assert_eq!(v["ok"], true);
    let started = StartResult::parse(v["output"].as_str().unwrap().as_bytes()).unwrap();
    assert_eq!(started.state, StartState::Running);
    assert_eq!(started.tail, "ready\n");
    assert_eq!(table.running(), 1);

    // The channel reports it running with its Space and tail.
    assert!(wait_for(|| reports(&srv.requests()).iter().any(|r| r
        .tasks
        .iter()
        .any(|t| t.id == TK && t.state == ReportedState::Running))));
    let first = reports(&srv.requests())
        .into_iter()
        .find(|r| !r.tasks.is_empty())
        .unwrap();
    assert_eq!(first.instance, "ri-00000000000000a1");
    assert_eq!(first.tasks[0].space_id, "s-1");
    // The first report may go out before the output arrives; the tail is
    // sent again once it changed.
    assert!(wait_for(|| reports(&srv.requests()).iter().any(|r| r
        .tasks
        .iter()
        .any(|t| t.tail.as_deref() == Some("ready\n")))));

    // The server asks for a stop: it ends `stopped` / `requested`.
    *stop.lock().unwrap() = true;
    assert!(wait_for(|| reports(&srv.requests()).iter().any(|r| r
        .tasks
        .iter()
        .any(|t| t.ended.is_some_and(
            |e| e.how == EndedHow::Stopped && e.reason == Some(EndedReason::Requested)
        )))));
    assert_eq!(table.running(), 0);
}

#[test]
fn a_401_on_the_task_channel_stops_every_task() {
    let ws = tempfile::tempdir().unwrap();
    let status = Arc::new(AtomicU16::new(200));
    let st = status.clone();
    let srv = MockServer::start(move |req, _| match req.path.as_str() {
        "/v1/runner/claim" => Resp::new(200, &start_job("sleep 60")),
        "/v1/runner/tasks" => match st.load(Ordering::SeqCst) {
            200 => Resp::new(200, "{}"),
            s => Resp::new(s, r#"{"error":"no"}"#),
        },
        _ => Resp::new(204, ""),
    });
    let table = TaskTable::with_grace(
        "ri-00000000000000a2".into(),
        Ok(None),
        Duration::from_millis(500),
    );
    let mut r = runner(&srv.url, ws.path()).with_tasks(table.clone());
    assert!(matches!(r.step(), Step::Ran { ok: true, .. }));
    assert_eq!(table.running(), 1);
    // A server error is retried and never stops a task.
    status.store(503, Ordering::SeqCst);
    let n = reports(&srv.requests()).len();
    assert!(wait_for(|| reports(&srv.requests()).len() > n + 1));
    assert_eq!(table.running(), 1);
    status.store(401, Ordering::SeqCst);
    assert!(wait_for(|| table.running() == 0), "a 401 stops every task");
    let n = reports(&srv.requests()).len();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(reports(&srv.requests()).len(), n, "and stops reporting");
}

#[test]
fn a_runner_without_tasks_refuses_the_start_job() {
    let ws = tempfile::tempdir().unwrap();
    let srv = MockServer::start(|req, _| match req.path.as_str() {
        "/v1/runner/claim" => Resp::new(200, &start_job("sleep 60")),
        _ => Resp::new(204, ""),
    });
    let mut r = runner(&srv.url, ws.path());
    assert!(matches!(r.step(), Step::Ran { ok: false, .. }));
    let reqs = srv.requests();
    let result = reqs.iter().find(|q| q.path.ends_with("/result")).unwrap();
    let v: Value = serde_json::from_str(&result.body).unwrap();
    assert!(
        v["output"].as_str().unwrap().contains("unknown tool"),
        "{v}"
    );
}

#[test]
fn bad_start_arguments_never_spawn() {
    let ws = tempfile::tempdir().unwrap();
    let marker = ws.path().join("ran");
    for args in [
        serde_json::json!({"task_id": "tk-bad", "command": "touch ran"}),
        serde_json::json!({"task_id": TK, "command": "touch ran", "cwd": "/"}),
        serde_json::json!({"task_id": TK, "command": ""}),
        serde_json::json!({"task_id": TK, "command": "touch ran", "label": "a\nb"}),
    ] {
        let job = serde_json::json!({
            "id": "job-2", "tool": "workspace.task_start", "space_id": "s-1", "arguments": args
        })
        .to_string();
        let srv = MockServer::start(move |req, _| match req.path.as_str() {
            "/v1/runner/claim" => Resp::new(200, &job),
            _ => Resp::new(204, ""),
        });
        let table = TaskTable::with_grace(
            "ri-00000000000000a3".into(),
            Ok(None),
            Duration::from_millis(500),
        );
        let mut r = runner(&srv.url, ws.path()).with_tasks(table.clone());
        assert!(matches!(r.step(), Step::Ran { ok: false, .. }), "{args}");
        assert_eq!(table.running(), 0);
    }
    std::thread::sleep(Duration::from_millis(200));
    assert!(!marker.exists());
}

#[test]
fn a_registered_runner_runs_tasks_in_the_claiming_spaces_root() {
    let ws = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(ws.path()).unwrap();
    let job = |id: &str, args: Value| {
        serde_json::json!({
            "id": id, "tool": "workspace.task_start", "space_id": "s-1", "arguments": args
        })
        .to_string()
    };
    let jobs = Arc::new(Mutex::new(vec![
        job(
            "job-a",
            serde_json::json!({"task_id": TK, "command": "pwd; echo hi > made"}),
        ),
        // The Space comes from the claim only: a `space_id` argument is refused.
        job(
            "job-b",
            serde_json::json!({
                "task_id": "tk-00000000000000b2", "command": "echo x > made2",
                "space_id": "s-2"
            }),
        ),
    ]));
    let j = jobs.clone();
    let srv = MockServer::start(move |req, _| match req.path.as_str() {
        "/v1/runner/claim" => {
            let next = {
                let mut q = j.lock().unwrap();
                (!q.is_empty()).then(|| q.remove(0))
            };
            match next {
                Some(body) => Resp::new(200, &body),
                None => Resp::new(204, ""),
            }
        }
        "/v1/runner/tasks" => Resp::new(200, "{}"),
        _ => Resp::new(204, ""),
    });
    let cfg = config(&base, &[("METRO_RUNNER_TOKEN", "metro_rt_v2_test")]);
    let client = ServerClient::with(&srv.url, cfg.token.expose(), Duration::from_secs(5));
    let roots = metro_runner::spaces::SpaceRoots::open(&cfg.workspace).unwrap();
    let table = TaskTable::with_grace(
        "ri-00000000000000a4".into(),
        Ok(None),
        Duration::from_millis(500),
    );
    let mut r = Runner::per_space(
        client,
        Arc::new(cfg),
        Arc::new(roots),
        Duration::from_millis(10),
    )
    .with_tasks(table.clone());

    let step = r.step();
    let root = base.join("spaces/s-1");
    let result = |id: &str| -> Value {
        let reqs = srv.requests();
        let q = reqs
            .iter()
            .find(|q| q.path == format!("/v1/runner/jobs/{id}/result"))
            .unwrap();
        serde_json::from_str(&q.body).unwrap()
    };
    let a = result("job-a");
    assert!(matches!(step, Step::Ran { ok: true, .. }), "{a}");
    let started = StartResult::parse(a["output"].as_str().unwrap().as_bytes()).unwrap();
    assert_eq!(started.tail, format!("{}\n", root.display()));
    assert!(wait_for(|| root.join("made").exists()));

    assert!(matches!(r.step(), Step::Ran { ok: false, .. }));
    let refused = result("job-b");
    assert!(
        refused["output"].as_str().unwrap().contains("space_id"),
        "{refused}"
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(!base.join("spaces/s-2").exists());
    assert!(!root.join("made2").exists());
}
