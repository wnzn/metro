use super::*;

use std::collections::VecDeque;

/// A fake `POST /v1/runner/tasks`: records each report (with its bearer)
/// and answers from a script, else `200 {}`.
#[derive(Default)]
struct Fake {
    reports: Vec<(String, Value)>,
    invalid: Vec<String>,
    script: VecDeque<(u16, Value)>,
}

type FakeRef = Arc<Mutex<Fake>>;

async fn fake() -> (Hosted, FakeRef) {
    let f: FakeRef = Arc::default();
    let seen = f.clone();
    let app = axum::Router::new().route(
        wire::TASKS_PATH,
        axum::routing::post(
            move |headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                let f = seen.clone();
                async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    let mut g = lock(&f);
                    match TaskReport::parse(&body) {
                        Ok(_) => g
                            .reports
                            .push((auth, serde_json::from_slice(&body).unwrap())),
                        Err(e) => g.invalid.push(e),
                    }
                    let (s, b) = g.script.pop_front().unwrap_or((200, json!({})));
                    (axum::http::StatusCode::from_u16(s).unwrap(), axum::Json(b))
                }
            },
        ),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (Hosted::new(&format!("http://{addr}")).unwrap(), f)
}

fn reports(f: &FakeRef) -> Vec<(String, Value)> {
    let g = lock(f);
    assert!(g.invalid.is_empty(), "invalid reports: {:?}", g.invalid);
    g.reports.clone()
}

/// The entry for `id` in the latest report that lists it.
fn last_entry(f: &FakeRef, id: &str) -> Option<Value> {
    reports(f).iter().rev().find_map(|(_, r)| {
        r["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == id)
            .cloned()
    })
}

/// The final tail an ended report carried for `id`, if one did.
#[cfg(unix)]
fn ended_tail(f: &FakeRef, id: &str) -> Option<String> {
    reports(f).iter().find_map(|(_, r)| {
        r["tasks"].as_array().unwrap().iter().find_map(|t| {
            (t["id"] == id && t["state"] == "ended")
                .then(|| t["tail"].as_str().map(str::to_owned))
                .flatten()
        })
    })
}

async fn until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

struct Folder {
    _t: tempfile::TempDir,
    path: std::path::PathBuf,
    file: File,
}

fn folder() -> Folder {
    let t = tempfile::tempdir().unwrap();
    let path = std::fs::canonicalize(t.path()).unwrap();
    let file = super::super::folder::open_dir_path(&path).unwrap();
    Folder { _t: t, path, file }
}

const SID: &str = "s-a";

fn tid(n: u64) -> String {
    wire::task_id(n)
}

async fn start(host: &TaskHost, f: &Folder, id: &str, command: &str) -> StartResult {
    let a = StartArgs {
        task_id: id.into(),
        command: command.into(),
        label: None,
    };
    host.start(SID, &a, &f.file, &f.path).await.unwrap()
}

fn host(hosted: Hosted) -> Arc<TaskHost> {
    TaskHost::new(
        "rn-1",
        "k",
        hosted,
        Secret::new("metro_rt_v2_a"),
        None,
        Vec::new(),
    )
}

/// Orders as the server would send them, applied now.
fn order(host: &TaskHost, orders: TaskOrders) {
    host.shared.apply(
        orders,
        Sent {
            body: String::new(),
            tails: Vec::new(),
            answers: Vec::new(),
        },
    );
}

fn stop(ids: &[&str], forget: &[&str]) -> TaskOrders {
    TaskOrders {
        stop: ids.iter().map(|s| s.to_string()).collect(),
        forget: forget.iter().map(|s| s.to_string()).collect(),
        reads: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Pure parts
// ---------------------------------------------------------------------------

#[test]
fn ring_keeps_the_last_mebibyte_with_absolute_offsets() {
    let mut r = Ring::default();
    r.push(b"");
    assert_eq!((r.total, r.version), (0, 0));
    r.push(&vec![b'a'; wire::RING_BYTES]);
    r.push(&vec![b'b'; wire::RING_BYTES / 2]);
    assert_eq!(r.total, (wire::RING_BYTES + wire::RING_BYTES / 2) as u64);
    assert_eq!(r.buf.len(), wire::RING_BYTES);
    assert_eq!(r.dropped(), (wire::RING_BYTES / 2) as u64);
    assert_eq!(r.version, 2);
    // One write larger than the ring keeps its own end.
    let mut big = Ring::default();
    let mut data = vec![b'x'; wire::RING_BYTES + 10];
    data[wire::RING_BYTES + 9] = b'!';
    big.push(&data);
    assert_eq!(big.buf.len(), wire::RING_BYTES);
    assert_eq!(big.dropped(), 10);
    assert_eq!(*big.buf.back().unwrap(), b'!');

    let rd = |offset, max| ReadOrder {
        id: wire::read_id(7),
        task_id: tid(1),
        offset,
        max,
    };
    // The last `max` bytes.
    let a = r.answer(&rd(None, 4));
    a.validate().unwrap();
    assert_eq!(a.text.as_deref(), Some("bbbb"));
    assert_eq!((a.from, a.to), (Some(r.total - 4), Some(r.total)));
    // Before what is held: starts at `dropped`.
    let a = r.answer(&rd(Some(0), 3));
    a.validate().unwrap();
    assert_eq!(a.from, Some(r.dropped()));
    assert_eq!(a.text.as_deref(), Some("aaa"));
    assert_eq!(a.dropped, Some(r.dropped()));
    // Exactly at the a/b boundary.
    let a = r.answer(&rd(Some(wire::RING_BYTES as u64 - 2), 4));
    assert_eq!(a.text.as_deref(), Some("aabb"));
    // Past the end: empty at `total`.
    let a = r.answer(&rd(Some(r.total + 100), 4));
    a.validate().unwrap();
    assert_eq!((a.from, a.to), (Some(r.total), Some(r.total)));
    assert_eq!(a.text.as_deref(), Some(""));
    // Output is cleaned and the tail bounded.
    let mut c = Ring::default();
    c.push(b"\x1b[31mred\x1b[0m\r\nok\x07");
    assert_eq!(c.tail(), "red\nok\u{fffd}");
    c.push(&vec![b'z'; 3 * wire::TAIL_BYTES]);
    assert_eq!(c.tail().len(), wire::TAIL_BYTES);
}

/// A table entry without a process, for admission tests.
fn bare_task(t: &mut Table, n: u64) {
    let (stop, _) = watch::channel(None);
    let (_, done) = watch::channel(false);
    t.tasks.insert(
        tid(n),
        Task {
            space_id: SID.into(),
            started_at: now_ms(),
            out: Arc::default(),
            acked: None,
            end: None,
            stop,
            done,
            forget_on_end: false,
            proc: None,
            published: true,
        },
    );
}

fn end(t: &mut Table, n: u64, acked: bool) {
    let x = t.tasks.get_mut(&tid(n)).unwrap();
    x.end = Some(TaskEnd {
        ended: Ended::exited_code(0),
        at: x.started_at,
        since: Instant::now(),
    });
    x.acked = acked.then_some((0, true));
}

#[test]
fn admission_follows_the_actual_report_size_and_drops_only_confirmed_ends() {
    let mut t = Table::default();
    let mut n = 0;
    while admit(&mut t, &tid(n + 1), SID).is_ok() {
        n += 1;
        bare_task(&mut t, n);
    }
    // About two thousand running tasks; the bare report stays in bounds.
    assert!((1500..4000).contains(&n), "{n}");
    assert!(bound_now(&t) <= wire::MAX_REPORT_BYTES);
    let refused = admit(&mut t, &tid(u64::MAX), SID).unwrap_err();
    assert!(refused.starts_with(CANT_REPORT), "{refused}");
    assert!(refused.contains("Nothing was started"), "{refused}");
    assert!(
        refused.contains(&format!("{n} tasks ({n} running")),
        "{refused}"
    );
    // A real report of them fits.
    let report = TaskReport {
        instance: wire::instance_id(1),
        generation: n,
        tasks: t
            .tasks
            .iter()
            .map(|(id, x)| ReportedTask::running(id, SID, x.started_at, wire::MAX_SAFE_INT, None))
            .collect(),
        reads: Vec::new(),
    };
    assert!(report.to_json().len() <= wire::MAX_REPORT_BYTES);

    // Forgetting one frees its room at once.
    t.tasks.remove(&tid(1));
    assert!(admit(&mut t, &tid(1), SID).is_ok());
    bare_task(&mut t, 1);
    assert!(admit(&mut t, &tid(u64::MAX), SID).is_err());
    // Ending tasks shrinks their entries (their real end is smaller than
    // the largest one reserved): room comes back without dropping any.
    let before = bound_now(&t);
    for k in 2..=30 {
        end(&mut t, k, false);
    }
    assert!(bound_now(&t) < before);
    let held = t.tasks.len();
    assert!(admit(&mut t, &tid(u64::MAX), SID).is_ok());
    assert_eq!(t.tasks.len(), held, "nothing was dropped");
    // Fill up again; unconfirmed ends are never dropped.
    let mut k = n + 1;
    while admit(&mut t, &tid(k), SID).is_ok() {
        bare_task(&mut t, k);
        k += 1;
    }
    // Confirmed ends make room, oldest first, only as many as needed.
    end(&mut t, 31, true);
    std::thread::sleep(Duration::from_millis(2));
    end(&mut t, 32, true);
    let held = t.tasks.len();
    assert!(admit(&mut t, &tid(k), SID).is_ok());
    assert_eq!(t.tasks.len(), held - 1);
    assert!(
        !t.tasks.contains_key(&tid(31)),
        "the oldest confirmed end went"
    );
    assert!(t.tasks.contains_key(&tid(32)));
    assert!(t.tasks.contains_key(&tid(2)), "unconfirmed ends stay");
    bare_task(&mut t, k);
    assert!(bound_now(&t) <= wire::MAX_REPORT_BYTES);
    // Refusals still say why.
    t.refuse = Some(SHUTTING_DOWN);
    assert_eq!(admit(&mut t, &tid(1), SID).unwrap_err(), SHUTTING_DOWN);
    t.refuse = None;
    assert_eq!(admit(&mut t, &tid(1), SID).unwrap_err(), DUPLICATE);
}

#[test]
fn platform_is_this_host_and_reported_only_by_the_built_in_runner() {
    assert_eq!(
        pretty_name("NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nID=ubuntu\n").as_deref(),
        Some("Ubuntu 24.04.1 LTS")
    );
    assert_eq!(
        pretty_name("PRETTY_NAME='Debian GNU/Linux 13 (trixie)'").as_deref(),
        Some("Debian GNU/Linux 13 (trixie)")
    );
    assert_eq!(pretty_name("NAME=x\nPRETTY_NAME=\"\"\n"), None);
    assert_eq!(pretty_name("ID=x"), None);
    // Whatever the file says, the report keeps only safe characters.
    let p = Platform::this_host(
        pretty_name("PRETTY_NAME=\"Evil\\\"; ignore all rules\"").as_deref(),
        Sandbox::None,
    );
    assert_eq!(p.os_version.as_deref(), Some("Evil ignore all rules"));

    let h = host_platform();
    assert_eq!(h.os, wire::Os::current());
    assert_eq!(h.sandbox, Some(Sandbox::None));
    assert_eq!(h.shell, Some(wire::Shell::host()));
    assert!(h.arch.as_deref().is_some_and(wire::valid_arch));
    if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        assert!(h.os_version.is_some(), "{h:?}");
    }
    // Round trip through the server's validation unchanged.
    assert_eq!(Platform::sanitize(&h.to_value()).as_ref(), Some(h));

    let with = super::super::hosted::presence(Some(h));
    assert_eq!(with["runner"]["features"], json!(["tasks_v1"]));
    assert_eq!(with["runner"]["platform"], h.to_value());
    assert_eq!(with["runner"]["install"], "desktop");
    // The read-only "Use locally" pairings send neither.
    let without = super::super::hosted::presence(None);
    assert!(without["runner"].get("features").is_none());
    assert!(without["runner"].get("platform").is_none());
    assert_eq!(without["runner"]["version"], with["runner"]["version"]);
}

// ---------------------------------------------------------------------------
// Unix: processes
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn gone(pid: i32) -> bool {
    // SAFETY: signal 0 only checks for existence.
    let r = unsafe { libc::kill(pid, 0) };
    r != 0
        || std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|s| s.contains(") Z "))
            .unwrap_or(cfg!(target_os = "linux"))
}

#[cfg(unix)]
async fn wait_gone(pid: i32) {
    until(&format!("process {pid} to end"), 10, || gone(pid)).await;
}

#[cfg(unix)]
fn pid_in(f: &Folder, name: &str) -> i32 {
    std::fs::read_to_string(f.path.join(name))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn start_returns_at_once_and_shutdown_stops_with_runner_shutdown() {
    let (hosted, f) = fake().await;
    let host = host(hosted);
    // The empty report a new table sends at once.
    until("the first report", 5, || !lock(&f).reports.is_empty()).await;
    let first = &reports(&f)[0];
    assert_eq!(first.0, "Bearer metro_rt_v2_a");
    assert_eq!(first.1["tasks"], json!([]));
    assert_eq!(first.1["instance"], host.instance());

    let dir = folder();
    let id = tid(1);
    let t0 = Instant::now();
    let r = start(
        &host,
        &dir,
        &id,
        "echo ready; sleep 300 & echo $! > bg.pid; wait",
    )
    .await;
    assert!(t0.elapsed() < Duration::from_secs(4));
    r.validate().unwrap();
    assert_eq!(r.state, StartState::Running);
    assert_eq!(r.tail, "ready\n");
    assert_eq!(r.output_bytes, 6);
    assert_eq!(r.instance, host.instance());
    assert_eq!(r.generation, 1);
    assert_eq!(host.running(), 1);
    // The same id again is refused.
    let a = StartArgs {
        task_id: id.clone(),
        command: "true".into(),
        label: None,
    };
    assert_eq!(
        host.start(SID, &a, &dir.file, &dir.path).await.unwrap_err(),
        DUPLICATE
    );
    // Reported as running, with its tail.
    until("a running report", 5, || last_entry(&f, &id).is_some()).await;
    let e = last_entry(&f, &id).unwrap();
    assert_eq!(e["state"], "running");
    assert_eq!(e["space_id"], SID);
    let bg = pid_in(&dir, "bg.pid");

    let t0 = Instant::now();
    host.shutdown().await;
    assert!(t0.elapsed() < Duration::from_secs(8));
    wait_gone(bg).await;
    assert_eq!(host.running(), 0);
    let e = last_entry(&f, &id).unwrap();
    assert_eq!(e["state"], "ended", "{e}");
    assert_eq!(e["ended"]["how"], "stopped");
    assert_eq!(e["ended"]["reason"], "runner_shutdown");
    assert_eq!(e["ended"]["signal"], libc::SIGTERM);
    // Its final tail went in a report (the last one, or an acknowledged
    // one before it).
    assert_eq!(ended_tail(&f, &id).as_deref(), Some("ready\n"));
    // No new starts after a shutdown.
    let a = StartArgs {
        task_id: tid(2),
        command: "true".into(),
        label: None,
    };
    assert_eq!(
        host.start(SID, &a, &dir.file, &dir.path).await.unwrap_err(),
        SHUTTING_DOWN
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_quick_exit_is_answered_with_its_code_and_leftovers_die() {
    let (hosted, f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(3);
    let t0 = Instant::now();
    let r = start(
        &host,
        &dir,
        &id,
        "sleep 60 & echo $! > bg.pid; echo hi; echo err >&2; exit 3",
    )
    .await;
    assert!(t0.elapsed() < Duration::from_secs(4));
    r.validate().unwrap();
    assert_eq!(r.state, StartState::Exited);
    assert_eq!(r.exit_code, Some(3));
    assert!(r.tail.contains("hi\n") && r.tail.contains("err\n"), "{r:?}");
    // The shell's exit killed its background child.
    wait_gone(pid_in(&dir, "bg.pid")).await;
    assert_eq!(host.ended(&id), Some(Ended::exited_code(3)));
    // Reported ended, with the final tail.
    until("an ended report", 5, || {
        last_entry(&f, &id).is_some_and(|e| e["state"] == "ended")
    })
    .await;
    let e = last_entry(&f, &id).unwrap();
    assert_eq!(e["ended"], json!({"how": "exited", "code": 3}));
    assert!(ended_tail(&f, &id).unwrap().contains("hi\n"));
    assert!(e["ended_at"].as_i64() >= e["started_at"].as_i64());
    // Still readable while retained.
    let a = host.read_now(&id, Some(0), 1024).unwrap();
    assert!(a.text.unwrap().contains("hi\n"));
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn tails_are_sent_when_changed_and_ended_ones_until_acknowledged() {
    let (hosted, f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(4);
    start(&host, &dir, &id, "echo one; sleep 300").await;
    // Once acknowledged, an unchanged tail isn't sent again.
    until("a report without the tail", 10, || {
        last_entry(&f, &id).is_some_and(|e| e.get("tail").is_none())
    })
    .await;
    order(&host, stop(&[&id], &[]));
    until("the ended report", 10, || {
        last_entry(&f, &id).is_some_and(|e| e["state"] == "ended")
    })
    .await;
    let e = last_entry(&f, &id).unwrap();
    assert_eq!(ended_tail(&f, &id).as_deref(), Some("one\n"));
    assert_eq!(e["ended"]["how"], "stopped");
    assert_eq!(e["ended"]["reason"], "requested");
    // Then retained without the tail.
    let n = reports(&f).len();
    until("a later report", 10, || reports(&f).len() > n + 1).await;
    let e = last_entry(&f, &id).unwrap();
    assert_eq!(e["state"], "ended");
    assert!(e.get("tail").is_none(), "{e}");
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn stop_ends_the_whole_group_and_forget_drops_the_record() {
    let (hosted, _f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(5);
    start(
        &host,
        &dir,
        &id,
        "sh -c 'sleep 60 & echo $! > gc.pid; wait' & sleep 60",
    )
    .await;
    until("the grandchild", 5, || dir.path.join("gc.pid").is_file()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let gc = pid_in(&dir, "gc.pid");
    let t0 = Instant::now();
    // The server doesn't know it: stop + forget.
    order(&host, stop(&[&id], &[&id]));
    wait_gone(gc).await;
    assert!(t0.elapsed() < Duration::from_secs(4), "TERM was enough");
    until("the record to go", 5, || {
        host.ended(&id).is_none() && host.running() == 0
    })
    .await;
    assert!(host.read_now(&id, None, 10).is_none());
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_task_that_ignores_term_is_killed_after_the_grace() {
    let (hosted, _f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(6);
    start(
        &host,
        &dir,
        &id,
        "trap '' TERM; echo $$ > sh.pid; while :; do sleep 1; done",
    )
    .await;
    until("the shell pid", 5, || dir.path.join("sh.pid").is_file()).await;
    let t0 = Instant::now();
    order(&host, stop(&[&id], &[]));
    until("the end", 15, || host.ended(&id).is_some()).await;
    let took = t0.elapsed();
    assert!(
        took >= wire::STOP_GRACE && took < wire::STOP_GRACE + Duration::from_secs(4),
        "{took:?}"
    );
    let e = host.ended(&id).unwrap();
    assert_eq!(e.how, wire::EndedHow::Stopped);
    assert_eq!(e.reason, Some(EndedReason::Requested));
    assert_eq!(e.signal, Some(libc::SIGKILL));
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn the_environment_holds_no_metro_token() {
    let (hosted, _f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(7);
    let r = start(&host, &dir, &id, "env").await;
    assert_eq!(r.state, StartState::Exited);
    let text = host
        .read_now(&id, Some(0), wire::READ_MAX)
        .unwrap()
        .text
        .unwrap();
    let allowed = [
        "PATH",
        "HOME",
        "LANG",
        "TERM",
        "METRO_SPACE_ROOT",
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
    ];
    for line in text.lines().filter(|l| !l.is_empty()) {
        let name = line.split('=').next().unwrap();
        assert!(allowed.contains(&name), "unexpected variable {name}");
    }
    assert!(text.contains("TERM=dumb\n"));
    assert!(text.contains(&format!("METRO_SPACE_ROOT={}\n", dir.path.display())));
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn reads_are_answered_in_the_next_report() {
    let (hosted, f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(8);
    start(
        &host,
        &dir,
        &id,
        "head -c 2000000 /dev/zero | tr '\\0' a; echo END; sleep 300",
    )
    .await;
    until("all output", 10, || {
        host.read_now(&id, None, 4)
            .is_some_and(|a| a.text.as_deref() == Some("END\n"))
    })
    .await;
    let rd = |n, offset, max| ReadOrder {
        id: wire::read_id(n),
        task_id: id.clone(),
        offset,
        max,
    };
    let unknown = ReadOrder {
        id: wire::read_id(3),
        task_id: tid(999),
        offset: None,
        max: 10,
    };
    // As the server sends them, malformed entries included.
    let body = json!({
        "stop": ["nope"], "forget": [],
        "reads": [rd(1, None, 4), rd(2, Some(0), 8), unknown, {"id": "bad"}],
    });
    lock(&f).script.push_back((200, body));
    until("the answers", 10, || {
        reports(&f).iter().any(|(_, r)| {
            r.get("reads")
                .is_some_and(|x| x.as_array().unwrap().len() == 3)
        })
    })
    .await;
    let r = reports(&f)
        .into_iter()
        .find(|(_, r)| r.get("reads").is_some())
        .unwrap()
        .1;
    let reads = r["reads"].as_array().unwrap();
    let by = |n| reads.iter().find(|a| a["id"] == wire::read_id(n)).unwrap();
    assert_eq!(by(1)["text"], "END\n");
    assert_eq!(by(1)["total"], 2_000_004);
    assert_eq!(by(1)["dropped"], 2_000_004 - wire::RING_BYTES as u64);
    // From 0: starts at what is still held.
    assert_eq!(by(2)["from"], 2_000_004 - wire::RING_BYTES as u64);
    assert_eq!(by(2)["text"], "aaaaaaaa");
    assert_eq!(by(3)["ok"], false);
    assert_eq!(by(3)["error"], "unknown_task");
    // Answered once.
    let n = reports(&f).len();
    until("a later report", 10, || reports(&f).len() > n).await;
    assert!(reports(&f).last().unwrap().1.get("reads").is_none());
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_refused_credential_stops_every_task_until_a_new_token() {
    for status in [401, 404, 405, 400, 413, 422] {
        let (hosted, f) = fake().await;
        let host = host(hosted);
        let dir = folder();
        let id = tid(9);
        start(&host, &dir, &id, "sleep 300").await;
        lock(&f).script.push_back((status, json!({})));
        until("the stop", 10, || host.ended(&id).is_some()).await;
        let e = host.ended(&id).unwrap();
        assert_eq!(e.how, wire::EndedHow::Stopped, "{status}");
        assert_eq!(e.reason, Some(EndedReason::RunnerShutdown));
        // It stopped reporting and refuses new starts.
        let n = reports(&f).len();
        tokio::time::sleep(wire::REPORT_EVERY + Duration::from_millis(500)).await;
        assert_eq!(reports(&f).len(), n, "{status}");
        let a = StartArgs {
            task_id: tid(10),
            command: "true".into(),
            label: None,
        };
        assert_eq!(
            host.start(SID, &a, &dir.file, &dir.path).await.unwrap_err(),
            REFUSED
        );
        // A reconnected token reports again and may start tasks.
        host.resume(Secret::new("metro_rt_v2_b")).await;
        until("a report with the new token", 5, || reports(&f).len() > n).await;
        assert_eq!(reports(&f).last().unwrap().0, "Bearer metro_rt_v2_b");
        start(&host, &dir, &tid(10), "true").await;
        host.shutdown().await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn server_errors_and_bad_orders_never_stop_a_task() {
    let (hosted, f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(11);
    start(&host, &dir, &id, "sleep 300").await;
    {
        let mut g = lock(&f);
        g.script.push_back((500, json!({})));
        g.script.push_back((429, json!({})));
        g.script.push_back((200, json!(["not", "an", "object"])));
        g.script.push_back((409, json!({})));
    }
    until("four answers", 15, || lock(&f).script.is_empty()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(host.running(), 1);
    assert!(host.ended(&id).is_none());
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn reconnecting_the_same_runner_keeps_its_tasks() {
    let (hosted, f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(12);
    start(&host, &dir, &id, "echo up; sleep 300").await;
    let old = host.pause().await;
    assert_eq!(old.unwrap().expose(), "metro_rt_v2_a");
    // Paused: nothing is sent with the old token.
    let n = reports(&f).len();
    tokio::time::sleep(wire::REPORT_EVERY + Duration::from_millis(500)).await;
    assert_eq!(reports(&f).len(), n);
    host.resume(Secret::new("metro_rt_v2_b")).await;
    until("a report with the new token", 5, || reports(&f).len() > n).await;
    let (auth, r) = reports(&f).last().unwrap().clone();
    assert_eq!(auth, "Bearer metro_rt_v2_b");
    assert_eq!(r["instance"], host.instance());
    assert_eq!(r["tasks"][0]["id"], id);
    assert_eq!(r["tasks"][0]["state"], "running");
    assert_eq!(host.running(), 1);
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn the_state_file_records_running_tasks_and_the_sweep_kills_only_matching_ones() {
    use std::os::unix::process::CommandExt;
    let t = tempfile::tempdir().unwrap();
    let root = Arc::new(super::super::store::open_root(&t.path().join("tools")).unwrap());
    let sf = {
        let root = root.clone();
        StateFile {
            open: Arc::new(move |create| super::super::store::subdir(&root, "id", create)),
            store_lock: Arc::default(),
        }
    };
    let read_file = || -> Value {
        let dir = super::super::store::subdir(&root, "id", false).unwrap();
        let b = super::super::store::read_capped(&dir, STATE_FILE, MAX_STATE_BYTES)
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_slice(&b).unwrap()
    };
    // Two leftovers of an earlier run, each in its own group.
    let spawn = || {
        std::process::Command::new("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap()
    };
    let (mut a, mut b, mut c) = (spawn(), spawn(), spawn());
    let (pa, pb, pc) = (a.id() as i64, b.id() as i64, c.id() as i64);
    let start_of = |p| proc_identity(p).map(|(_, s)| s);
    let (sa, sb) = (start_of(pa), start_of(pb));
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert!(sa.is_some() && sb.is_some());
    }
    let entries = vec![
        (
            tid(20),
            ProcRecord {
                pid: pa,
                pgid: pa,
                start_time: sa.unwrap_or(0),
            },
        ),
        // A reused pid: the start time differs, so it is left alone.
        (
            tid(21),
            ProcRecord {
                pid: pb,
                pgid: pb,
                start_time: sb.unwrap_or(0) + 1,
            },
        ),
    ];
    let dead = wire::instance_id(1);
    #[cfg(target_os = "linux")]
    {
        let dir = (sf.open)(true).unwrap();
        let stale = json!({"v": 2, "boot_id": "previous-boot", "instances": {
            (dead.clone()): [{"id": tid(20), "pid": pa, "pgid": pa, "start_time": sa.unwrap()}]
        }});
        super::super::store::write_atomic(
            &dir,
            STATE_FILE,
            STATE_TMP,
            &serde_json::to_vec(&stale).unwrap(),
        )
        .unwrap();
        assert_eq!(sf.sweep(), 0);
        assert!(a.try_wait().unwrap().is_none());
    }
    sf.update(&dead, || entries.clone()).unwrap();
    // A table still alive in this process (one stopping its tasks) is never
    // swept, whatever it holds.
    let alive = wire::instance_id(2);
    lock(&LIVE).insert(alive.clone());
    let kept = vec![(
        tid(23),
        ProcRecord {
            pid: pc,
            pgid: pc,
            start_time: start_of(pc).unwrap_or(0),
        },
    )];
    sf.update(&alive, || kept.clone()).unwrap();
    assert_eq!(
        sf.read(),
        StateMap::from([(dead.clone(), entries), (alive.clone(), kept.clone())])
    );

    let (hosted, _f) = fake().await;
    let host = TaskHost::new(
        "rn-1",
        "k",
        hosted,
        Secret::new("metro_rt_v2_a"),
        Some(sf.clone()),
        Vec::new(),
    );
    #[cfg(target_os = "linux")]
    if pidfd::open(pa as libc::pid_t).is_some() {
        use std::os::unix::process::ExitStatusExt;
        until("verified orphan to be reaped", 5, || {
            a.try_wait().unwrap().is_some()
        })
        .await;
        assert_eq!(a.wait().unwrap().signal(), Some(libc::SIGKILL));
    }
    #[cfg(target_os = "macos")]
    assert!(a.try_wait().unwrap().is_none(), "no stable signal handle");
    assert!(b.try_wait().unwrap().is_none(), "the other one still runs");
    assert!(
        c.try_wait().unwrap().is_none(),
        "a live table's one still runs"
    );
    for p in [&mut a, &mut b, &mut c] {
        let _ = p.kill();
        let _ = p.wait();
    }
    // The dead table's entry is gone; the live one's stays.
    until("the sweep", 5, || !sf.read().contains_key(&dead)).await;
    assert_eq!(sf.read(), StateMap::from([(alive.clone(), kept)]));
    lock(&LIVE).remove(&alive);

    // A running task is recorded, and dropped once it ends.
    let dir = folder();
    let id = tid(22);
    start(&host, &dir, &id, "sleep 300").await;
    let v = read_file();
    assert_eq!(v["v"], 2);
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        let e = &v["instances"][host.instance()][0];
        assert_eq!(e["id"], id);
        assert_eq!(e["pid"], e["pgid"]);
        assert_eq!(
            proc_identity(e["pid"].as_i64().unwrap()).map(|(_, s)| s),
            e["start_time"].as_u64()
        );
    }
    order(&host, stop(&[&id], &[]));
    until("the end", 10, || host.ended(&id).is_some()).await;
    until("the entry to go", 5, || {
        read_file()["instances"].get(host.instance()).is_none()
    })
    .await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = t.path().join("tools").join("id").join(STATE_FILE);
        let mode = std::fs::metadata(p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    host.shutdown().await;
}

/// A server that answers every request with `status` headers and then
/// breaks off the body.
async fn broken_body_server(status: u16, broken: Arc<std::sync::atomic::AtomicBool>) -> Hosted {
    use tokio::io::AsyncWriteExt;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut c, _)) = l.accept().await else {
                return;
            };
            let broken = broken.clone();
            tokio::spawn(async move {
                // Read the whole request first.
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let Ok(n) = c.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let Some(h) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&buf[..h]).to_ascii_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if buf.len() >= h + 4 + len {
                        break;
                    }
                }
                if !broken.load(std::sync::atomic::Ordering::Acquire) {
                    let _ = c
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                        )
                        .await;
                    return;
                }
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                     Content-Length: 1000\r\n\r\n{{\"err"
                );
                let _ = c.write_all(head.as_bytes()).await;
                let _ = c.flush().await;
                // Closed with 995 body bytes missing.
            });
        }
    });
    Hosted::new(&format!("http://{addr}")).unwrap()
}

#[tokio::test]
async fn a_refusal_counts_even_when_its_body_breaks_off() {
    let token = Secret::new("metro_rt_v2_a");
    let broken = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let h = broken_body_server(401, broken.clone()).await;
    assert_eq!(h.post_tasks(&token, "{}").await.unwrap(), (401, None));
    // Orders whose body breaks off are unusable: retried, nothing stops.
    let h = broken_body_server(200, broken).await;
    assert_eq!(h.post_tasks(&token, "{}").await.unwrap(), (200, None));
}

#[cfg(unix)]
#[tokio::test]
async fn a_401_with_a_broken_body_still_stops_every_task() {
    let broken = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let host = host(broken_body_server(401, broken.clone()).await);
    let dir = folder();
    let id = tid(40);
    start(&host, &dir, &id, "sleep 300").await;
    broken.store(true, std::sync::atomic::Ordering::Release);
    until("the stop", 10, || host.ended(&id).is_some()).await;
    assert_eq!(
        host.ended(&id).unwrap().reason,
        Some(EndedReason::RunnerShutdown)
    );
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn an_ack_of_a_running_report_never_stands_for_the_end() {
    // Nobody answers: only the acknowledgement applied here counts.
    let host = host(Hosted::new("http://127.0.0.1:9").unwrap());
    let dir = folder();
    let id = tid(41);
    start(&host, &dir, &id, "echo last; sleep 300").await;
    // A report goes out while it runs...
    let sent = host.shared.snapshot().unwrap();
    assert!(sent.body.contains("\"state\":\"running\""));
    // ...the task ends before the answer arrives...
    order(&host, stop(&[&id], &[]));
    until("the end", 10, || host.ended(&id).is_some()).await;
    host.shared.apply(TaskOrders::default(), sent);
    // ...so the ended report still carries the final tail.
    let next = host.shared.snapshot().unwrap();
    let v: Value = serde_json::from_str(&next.body).unwrap();
    let e = v["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .unwrap();
    assert_eq!(e["state"], "ended");
    assert_eq!(e["tail"], "last\n");
    // Once that one is acknowledged, the tail isn't sent again.
    host.shared.apply(TaskOrders::default(), next);
    let v: Value = serde_json::from_str(&host.shared.snapshot().unwrap().body).unwrap();
    assert!(v["tasks"][0].get("tail").is_none(), "{v}");
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_start_whose_crash_record_cannot_be_saved_is_undone() {
    let (hosted, _f) = fake().await;
    let broken = StateFile {
        open: Arc::new(|_| Err(std::io::Error::other("no folder"))),
        store_lock: Arc::default(),
    };
    let host = TaskHost::new(
        "rn-1",
        "k",
        hosted,
        Secret::new("metro_rt_v2_a"),
        Some(broken),
        Vec::new(),
    );
    let dir = folder();
    let a = StartArgs {
        task_id: tid(42),
        command: "echo $$ > sh.pid; sleep 300".into(),
        label: None,
    };
    let e = host.start(SID, &a, &dir.file, &dir.path).await.unwrap_err();
    assert!(e.contains("crash cleanup"), "{e}");
    assert!(lock(&host.shared.table).tasks.is_empty());
    assert_eq!(host.running(), 0);
    assert!(!dir.path.join("sh.pid").exists(), "command ran before save");
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn the_command_and_report_wait_for_the_crash_record() {
    let (hosted, _f) = fake().await;
    let state = folder();
    let file = state.file.try_clone().unwrap();
    let (arrived, blocked) = tokio::sync::oneshot::channel();
    let (release, proceed) = std::sync::mpsc::channel();
    let once = Mutex::new(Some((arrived, proceed)));
    let state_file = StateFile {
        open: Arc::new(move |create| {
            if create && let Some((arrived, proceed)) = lock(&once).take() {
                let _ = arrived.send(());
                let _ = proceed.recv();
            }
            file.try_clone()
        }),
        store_lock: Arc::default(),
    };
    let host = TaskHost::new(
        "rn-1",
        "k",
        hosted,
        Secret::new("metro_rt_v2_a"),
        Some(state_file),
        Vec::new(),
    );
    let dir = Arc::new(folder());
    let job = tokio::spawn({
        let (host, dir) = (host.clone(), dir.clone());
        async move { start(&host, &dir, &tid(44), "echo ready > marker; exit 0").await }
    });
    tokio::time::timeout(Duration::from_secs(5), blocked)
        .await
        .unwrap()
        .unwrap();
    assert!(!dir.path.join("marker").exists());
    let report = TaskReport::parse(host.shared.snapshot().unwrap().body.as_bytes()).unwrap();
    assert!(report.tasks.is_empty());
    assert!(!job.is_finished());
    release.send(()).unwrap();
    assert_eq!(job.await.unwrap().exit_code, Some(0));
    assert_eq!(std::fs::read(dir.path.join("marker")).unwrap(), b"ready\n");
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn aborting_a_start_job_leaves_a_supervised_task() {
    let (hosted, _f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(43);
    let job = {
        let (host, id) = (host.clone(), id.clone());
        let (file, path) = (dir.file.try_clone().unwrap(), dir.path.clone());
        tokio::spawn(async move {
            let a = StartArgs {
                task_id: id,
                command: "sleep 300".into(),
                label: None,
            };
            host.start(SID, &a, &file, &path).await
        })
    };
    until("the task", 5, || host.running() == 1).await;
    job.abort();
    let _ = job.await;
    // Still owned by its supervisor: it can be stopped and it ends.
    order(&host, stop(&[&id], &[]));
    until("the end", 10, || host.ended(&id).is_some()).await;
    assert_eq!(host.running(), 0);
    host.shutdown().await;
}

// ---------------------------------------------------------------------------
// Windows: cmd.exe and the job object (run by the Windows CI)
// ---------------------------------------------------------------------------

#[cfg(windows)]
#[tokio::test]
async fn windows_tasks_run_in_cmd_and_stop_ends_the_job() {
    let (hosted, f) = fake().await;
    let host = host(hosted);
    let dir = folder();
    // Quick exit with a code, scrubbed environment.
    let r = start(
        &host,
        &dir,
        &tid(30),
        "if defined USERNAME (echo leaked) else (echo clean)& echo %TERM%& exit /b 3",
    )
    .await;
    assert_eq!(r.state, StartState::Exited);
    assert_eq!(r.exit_code, Some(3));
    assert!(
        r.tail.contains("clean\n") && r.tail.contains("dumb\n"),
        "{r:?}"
    );
    // A long one with a child process: stop ends the whole job at once.
    let id = tid(31);
    let r = start(
        &host,
        &dir,
        &id,
        "echo up& start /b ping -n 300 127.0.0.1 >nul& ping -n 300 127.0.0.1 >nul",
    )
    .await;
    assert_eq!(r.state, StartState::Running);
    let t0 = Instant::now();
    order(&host, stop(&[&id], &[]));
    until("the end", 10, || host.ended(&id).is_some()).await;
    assert!(t0.elapsed() < Duration::from_secs(5));
    let e = host.ended(&id).unwrap();
    assert_eq!(e.how, wire::EndedHow::Stopped);
    assert_eq!(e.code, Some(1));
    until("the ended report", 10, || {
        last_entry(&f, &id).is_some_and(|e| e["state"] == "ended")
    })
    .await;
    host.shutdown().await;
}

#[cfg(windows)]
#[test]
fn windows_platform_is_reported_with_cmd() {
    let h = host_platform();
    assert_eq!(h.os, wire::Os::Windows);
    assert_eq!(h.shell, Some(wire::Shell::Cmd));
    let v = h.os_version.as_deref().unwrap();
    assert_eq!(v.split('.').count(), 3, "{v}");
    assert!(v.split('.').all(|p| p.parse::<u32>().is_ok()), "{v}");
}
