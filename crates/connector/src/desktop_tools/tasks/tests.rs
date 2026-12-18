use super::*;
use serde_json::{Value, json};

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
#[cfg(target_os = "linux")]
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
    let host = TaskHost::new(
        "rn-1",
        "k",
        hosted,
        Secret::new("metro_rt_v2_a"),
        None,
        Vec::new(),
    );
    legacy(&host, "metro_rt_v2_a");
    host
}

fn legacy(host: &TaskHost, token: &str) {
    assert!(host.observe_claim(host.claim_stamp(&Secret::new(token)), PagingOffer::Absent));
}

/// Orders as the server would send them, applied now.
fn order(host: &TaskHost, orders: TaskOrders) {
    host.shared.apply_orders(orders);
}

fn legacy_receipt(id: &str) -> LegacyReply {
    LegacyReply::parse(&serde_json::to_vec(&json!({"terminal_ids": [id]})).unwrap()).unwrap()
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
    let (_, done) = watch::channel(None);
    t.tasks.insert(
        tid(n),
        Task {
            space_id: SID.into(),
            started_at: now_ms(),
            out: Arc::default(),
            running_ack: None,
            terminal_confirmed: false,
            end: None,
            stop,
            done,
            forget_on_end: false,
            registration: Some(0),
        },
    );
}

fn end(t: &mut Table, n: u64, confirmed: bool) {
    let x = t.tasks.get_mut(&tid(n)).unwrap();
    x.end = Some(TaskEnd {
        ended: Ended::exited_code(0),
        at: x.started_at,
        since: Instant::now(),
    });
    x.terminal_confirmed = confirmed;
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
    assert_eq!(
        with["runner"]["features"],
        json!(["tasks_v1", "files_v1", "folders_v1", "project_v1"])
    );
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

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
#[tokio::test]
async fn tails_are_sent_when_changed_and_ended_ones_until_receipted() {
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
    // A receipt-free 200 keeps the final tail owed.
    let n = reports(&f).len();
    until("a later report", 10, || reports(&f).len() > n).await;
    assert_eq!(last_entry(&f, &id).unwrap()["tail"], "one\n");
    lock(&f)
        .script
        .push_back((200, json!({"terminal_ids": [id]})));
    // Only the receipt lets subsequent reports omit the final tail.
    until("a terminal report without the tail", 10, || {
        last_entry(&f, &id).is_some_and(|e| e["state"] == "ended" && e.get("tail").is_none())
    })
    .await;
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

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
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
        legacy(&host, "metro_rt_v2_b");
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
    legacy(&host, "metro_rt_v2_b");
    until("a report with the new token", 5, || reports(&f).len() > n).await;
    let (auth, r) = reports(&f).last().unwrap().clone();
    assert_eq!(auth, "Bearer metro_rt_v2_b");
    assert_eq!(r["instance"], host.instance());
    assert_eq!(r["tasks"][0]["id"], id);
    assert_eq!(r["tasks"][0]["state"], "running");
    assert_eq!(host.running(), 1);
    host.shutdown().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_journal_records_live_tasks_and_recovers_only_matching_processes() {
    use std::os::unix::{fs::PermissionsExt, process::CommandExt};
    let state = folder();
    let file = state.file.try_clone().unwrap();
    let sf = StateFile {
        open: Arc::new(move |_| file.try_clone()),
        store_lock: Arc::default(),
    };
    let spawn = || {
        std::process::Command::new("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap()
    };
    let (mut a, mut b, mut c) = (spawn(), spawn(), spawn());
    let process = |child: &std::process::Child, delta| {
        let pid = i64::from(child.id());
        let (pgid, start_time) = proc_identity(pid).unwrap();
        ProcRecord {
            pid,
            pgid,
            start_time: start_time + delta,
        }
    };
    let dead = wire::instance_id(1);
    let alive = wire::instance_id(2);
    lock(&LIVE).insert(alive.clone());
    sf.save(&dead, &tid(20), process(&a, 0)).unwrap();
    sf.save(&dead, &tid(21), process(&b, 1)).unwrap();
    sf.save(&alive, &tid(23), process(&c, 0)).unwrap();
    sf.sweep().unwrap();
    #[cfg(target_os = "linux")]
    if pidfd::open(a.id() as libc::pid_t).is_some() {
        use std::os::unix::process::ExitStatusExt;
        until("verified orphan to be reaped", 5, || {
            a.try_wait().unwrap().is_some()
        })
        .await;
        assert_eq!(a.wait().unwrap().signal(), Some(libc::SIGKILL));
    }
    #[cfg(target_os = "macos")]
    assert!(a.try_wait().unwrap().is_none());
    assert!(b.try_wait().unwrap().is_none());
    assert!(c.try_wait().unwrap().is_none());
    let journal = state.path.join(journal::DIR);
    assert!(journal.join(format!("{dead}_{}.json", tid(21))).exists());
    for p in [&mut a, &mut b, &mut c] {
        let _ = p.kill();
        let _ = p.wait();
    }
    lock(&LIVE).remove(&alive);

    let (hosted, _f) = fake().await;
    let host = TaskHost::new(
        "rn-1",
        "k",
        hosted,
        Secret::new("metro_rt_v2_a"),
        Some(sf),
        Vec::new(),
    );
    let dir = folder();
    let id = tid(22);
    start(&host, &dir, &id, "sleep 300").await;
    let file = journal.join(format!("{}_{id}.json", host.instance()));
    let v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["v"], 3);
    let p = &v["process"];
    assert_eq!(
        proc_identity(p["pid"].as_i64().unwrap()),
        Some((
            p["pgid"].as_i64().unwrap(),
            p["start_time"].as_u64().unwrap()
        ))
    );
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    order(&host, stop(&[&id], &[]));
    until("the record to go", 5, || !file.exists()).await;
    assert!(host.shutdown().await);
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

#[cfg(target_os = "linux")]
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
    host.shared.apply(legacy_receipt(&id), sent);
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
    // Once the exact terminal entry is receipted, the tail isn't sent again.
    host.shared.apply(legacy_receipt(&id), next);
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
    let started = job.await.unwrap();
    #[cfg(target_os = "linux")]
    assert_eq!(started.exit_code, Some(0));
    assert!(report.generation < started.generation);
    let final_report = TaskReport::parse(host.shared.snapshot().unwrap().body.as_bytes()).unwrap();
    assert_eq!(final_report.generation, started.generation);
    assert_eq!(std::fs::read(dir.path.join("marker")).unwrap(), b"ready\n");
    #[cfg(target_os = "linux")]
    assert!(host.shutdown().await);
    #[cfg(not(target_os = "linux"))]
    {
        assert!(!host.shutdown().await);
        let record = format!("{}_{}.json", host.instance(), started.task_id);
        assert!(state.path.join(journal::DIR).join(record).exists());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn quick_exit_with_an_unknown_group_probe_preserves_status_and_journal() {
    let (hosted, _) = fake().await;
    let state = folder();
    let file = state.file.try_clone().unwrap();
    let sf = StateFile {
        open: Arc::new(move |_| file.try_clone()),
        store_lock: Arc::default(),
    };
    let host = TaskHost::new(
        "rn-1",
        "k",
        hosted,
        Secret::new("metro_rt_v2_a"),
        Some(sf),
        Vec::new(),
    );
    let work = folder();
    let args = StartArgs {
        task_id: tid(57),
        command: "exit 0".into(),
        label: None,
    };
    let outcome = host
        .start_observed(
            SID,
            &args,
            &work.file,
            &work.path,
            Arc::new(TaskObservation::with_unknown_probe()),
        )
        .await
        .unwrap();
    let parsed = StartResult::parse(outcome.to_json().as_bytes()).unwrap();
    assert_eq!(parsed.state, StartState::Exited);
    assert_eq!(parsed.exit_code, Some(0));
    assert!(parsed.signal.is_none());
    assert!(!host.shutdown().await);
    let record = format!("{}_{}.json", host.instance(), args.task_id);
    assert!(state.path.join(journal::DIR).join(record).is_file());
}

#[test]
fn missing_exit_status_is_not_an_exited_start_result() {
    let unknown = TaskObservation::default();
    assert!(start_exit(&unknown, false).is_err());
    assert_eq!(
        start_exit(&unknown, true).unwrap(),
        (StartState::Running, None, None)
    );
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

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_slow_ordinary_report_does_not_prevent_the_final_report_or_stop_confirmation() {
    let ordinary = Arc::new(Notify::new());
    let last = Arc::new(Mutex::new(None));
    let app = axum::Router::new().route(
        wire::TASKS_PATH,
        axum::routing::post({
            let (ordinary, last) = (ordinary.clone(), last.clone());
            move |body: axum::body::Bytes| {
                let (ordinary, last) = (ordinary.clone(), last.clone());
                async move {
                    let report = TaskReport::parse(&body).unwrap();
                    if report.tasks.is_empty() {
                        ordinary.notify_one();
                        std::future::pending::<()>().await;
                    }
                    *lock(&last) = Some(report);
                    // The process stopped regardless of report delivery.
                    axum::http::StatusCode::SERVICE_UNAVAILABLE
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let host = host(Hosted::new(&format!("http://{addr}")).unwrap());
    tokio::time::timeout(Duration::from_secs(5), ordinary.notified())
        .await
        .unwrap();
    let dir = folder();
    start(&host, &dir, &tid(54), "sleep 300").await;
    assert!(
        host.shutdown_with(Duration::from_secs(2), Duration::from_secs(2))
            .await
    );
    let report = lock(&last);
    let entry = &report.as_ref().unwrap().tasks[0];
    assert_eq!(
        entry.ended.unwrap().reason,
        Some(EndedReason::RunnerShutdown)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn passing_the_inner_process_deadline_does_not_confirm_shutdown() {
    let (hosted, _) = fake().await;
    let host = host(hosted);
    let dir = folder();
    let id = tid(55);
    start(&host, &dir, &id, "trap '' TERM; while :; do sleep 1; done").await;
    assert!(
        !host
            .shutdown_with(Duration::from_millis(40), Duration::from_secs(1))
            .await
    );
    assert_eq!(host.running(), 1);
    until("process to be reaped", 10, || host.running() == 0).await;
}

#[tokio::test]
async fn expired_unacknowledged_output_keeps_only_the_tail_and_absolute_end_offset() {
    let host = host(Hosted::new("http://127.0.0.1:9").unwrap());
    let id = tid(56);
    let output = vec![b'x'; wire::RING_BYTES + 12];
    {
        let mut table = lock(&host.shared.table);
        bare_task(&mut table, 56);
        lock(&table.tasks[&id].out).push(&output);
        end(&mut table, 56, false);
        table
            .tasks
            .get_mut(&id)
            .unwrap()
            .end
            .as_mut()
            .unwrap()
            .since = Instant::now() - wire::RETAIN_ENDED;
    }
    host.shared.expire();
    let report = host.shared.snapshot().unwrap();
    let tail = TaskReport::parse(report.body.as_bytes()).unwrap().tasks[0]
        .tail
        .clone()
        .unwrap();
    assert_eq!(tail, "x".repeat(wire::TAIL_BYTES));
    {
        let table = lock(&host.shared.table);
        let ring = lock(&table.tasks[&id].out);
        assert_eq!(ring.buf.capacity(), 0);
        let answer = ring.answer(&ReadOrder {
            id: wire::read_id(9),
            task_id: id.clone(),
            offset: Some(0),
            max: 60,
        });
        let end = Some(output.len() as u64);
        assert_eq!((answer.from, answer.to, answer.dropped), (end, end, end));
        assert_eq!(answer.text.as_deref(), Some(""));
    }
    host.shared
        .apply(LegacyReply::parse(b"{}").unwrap(), report);
    host.shared.expire();
    let retry = host.shared.snapshot().unwrap();
    assert_eq!(
        TaskReport::parse(retry.body.as_bytes()).unwrap().tasks[0].tail,
        Some(tail.clone())
    );
    // A delayed receipt for the old local registration releases nothing.
    lock(&host.shared.table)
        .tasks
        .get_mut(&id)
        .unwrap()
        .registration = Some(1);
    host.shared.apply(legacy_receipt(&id), retry);
    host.shared.expire();
    let retry = host.shared.snapshot().unwrap();
    assert_eq!(
        TaskReport::parse(retry.body.as_bytes()).unwrap().tasks[0].tail,
        Some(tail)
    );
    host.shared.apply(legacy_receipt(&id), retry);
    host.shared.expire();
    assert!(!lock(&host.shared.table).tasks.contains_key(&id));
}

#[tokio::test]
async fn four_large_legacy_reads_drain_beside_a_near_full_snapshot() {
    let host = host(Hosted::new("http://127.0.0.1:9").unwrap());
    host.stop_channel().await;
    let s = &host.shared;
    let raw = vec![0xff; wire::RING_BYTES + 32];
    let count = {
        let mut table = lock(&s.table);
        for n in 1..=3 {
            bare_task(&mut table, n);
        }
        lock(&table.tasks[&tid(1)].out).push(&raw);
        lock(&table.tasks[&tid(3)].out).push(b"ok");
        // Fill most of the mandatory budget with owed terminal metadata.
        // Equal-length IDs and the same outcome make the entry size stable.
        bare_task(&mut table, 4);
        end(&mut table, 4, false);
        let entry = task_bound(&tid(4), &table.tasks[&tid(4)]);
        let extra = (BARE_BUDGET - bound_now(&table)) / entry;
        for n in 5..5 + extra as u64 {
            bare_task(&mut table, n);
            end(&mut table, n, false);
        }
        assert!(bound_now(&table) <= BARE_BUDGET);
        table.tasks.len()
    };
    let bare = s.snapshot().unwrap();
    let mut report = TaskReport::parse(bare.body.as_bytes()).unwrap();
    for task in &mut report.tasks {
        task.tail = None;
    }
    let room = wire::MAX_REPORT_BYTES - report.to_json().len();
    assert!((LEGACY_READ_ENVELOPE..wire::READ_MAX as usize).contains(&room));
    let order_for = |n, task, offset, max| ReadOrder {
        id: wire::read_id(n),
        task_id: tid(task),
        offset,
        max,
    };
    let large: Vec<_> = (1..=4)
        .map(|n| order_for(n, 1, Some(0), wire::READ_MAX))
        .collect();
    let later = [
        order_for(5, 2, None, wire::READ_MAX),
        order_for(6, 3, Some(0), 32),
    ];
    s.apply_orders(TaskOrders {
        reads: large.clone(),
        ..Default::default()
    });
    assert_eq!(lock(&s.table).answers.len(), 4);
    let mut seen = BTreeMap::new();
    let mut missed_ack = false;
    for _ in 0..24 {
        let sent = s.snapshot().unwrap();
        let report = TaskReport::parse(sent.body.as_bytes()).unwrap();
        assert!(sent.body.len() <= wire::MAX_REPORT_BYTES);
        assert_eq!(report.tasks.len(), count);
        if !missed_ack && !report.reads.is_empty() {
            // Losing a reply must not reconstruct a buffered answer from
            // newer output, even if the server repeats the read.
            lock(&lock(&s.table).tasks[&tid(1)].out).push(b"changed");
            s.apply_orders(TaskOrders {
                reads: large.clone(),
                ..Default::default()
            });
            for answer in &report.reads {
                assert_eq!(
                    lock(&s.table).answers.iter().find(|a| a.id == answer.id),
                    Some(answer)
                );
            }
            missed_ack = true;
            continue;
        }
        for answer in report.reads {
            assert!(seen.insert(answer.id.clone(), answer).is_none());
        }
        // Old peer: no terminal receipts, and later reads are retried when
        // the first four occupy the queue.
        let reply = json!({"reads": later});
        s.apply(
            LegacyReply::parse(&serde_json::to_vec(&reply).unwrap()).unwrap(),
            sent,
        );
        if seen.len() == 6 {
            break;
        }
    }
    assert!(missed_ack);
    for n in 1..=4 {
        let answer = &seen[&wire::read_id(n)];
        assert_eq!(answer.from, Some(32));
        assert_eq!(answer.to, Some(32 + u64::from(LEGACY_READ_MAX)));
        assert_eq!(answer.total, Some(raw.len() as u64));
        assert_eq!(answer.dropped, Some(32));
        assert_eq!(
            answer.text.as_ref().unwrap().len(),
            3 * LEGACY_READ_MAX as usize
        );
    }
    let empty = &seen[&wire::read_id(5)];
    assert_eq!(
        (empty.from, empty.to, empty.total, empty.dropped),
        (Some(0), Some(0), Some(0), Some(0))
    );
    assert_eq!(empty.text.as_deref(), Some(""));
    assert_eq!(seen[&wire::read_id(6)].text.as_deref(), Some("ok"));
    assert!(lock(&s.table).answers.is_empty());
}

#[tokio::test]
async fn legacy_ack_with_repeated_read_does_not_requeue_or_wake() {
    let host = host(Hosted::new("http://127.0.0.1:9").unwrap());
    host.stop_channel().await;
    let s = &host.shared;
    // Drain the initial legacy-mode notification, if still outstanding.
    let woke = || async {
        tokio::select! {
            biased;
            _ = s.wake.notified() => true,
            _ = std::future::ready(()) => false,
        }
    };
    let _ = woke().await;
    let task = tid(1);
    {
        let mut table = lock(&s.table);
        bare_task(&mut table, 1);
        bare_task(&mut table, 2);
        end(&mut table, 2, false);
    }
    let order = ReadOrder {
        id: wire::read_id(1),
        task_id: task.clone(),
        offset: None,
        max: 32,
    };
    s.apply_orders(TaskOrders {
        reads: vec![order.clone()],
        ..Default::default()
    });
    assert!(!woke().await, "orders use the normal report cadence");
    let reply =
        serde_json::to_vec(&json!({"stop": [task], "forget": [tid(2)], "reads": [order]})).unwrap();
    for expected in [1, 0, 0] {
        let sent = s.snapshot().unwrap();
        assert_eq!(sent.answers.len(), expected);
        s.apply(LegacyReply::parse(&reply).unwrap(), sent);
        assert!(!woke().await);
    }
    let table = lock(&s.table);
    assert_eq!(
        *table.tasks[&task].stop.borrow(),
        Some(EndedReason::Requested)
    );
    assert!(!table.tasks.contains_key(&tid(2)));
    assert_eq!(table.recent_read_acks.len(), 1);
}

#[tokio::test]
async fn legacy_null_offset_read_pages_from_the_original_tail_start_to_eof() {
    let host = host(Hosted::new("http://127.0.0.1:9").unwrap());
    host.stop_channel().await;
    let s = &host.shared;
    let raw: Vec<_> = (0..100_000).map(|i| b'a' + (i % 23) as u8).collect();
    {
        let mut table = lock(&s.table);
        bare_task(&mut table, 1);
        lock(&table.tasks[&tid(1)].out).push(&raw);
    }
    let total = raw.len() as u64;
    let start = total - u64::from(wire::READ_MAX);
    let mut next = start;
    let mut text = Vec::new();
    // Include an empty read at EOF after consuming the whole interval.
    for i in 0..=wire::READ_MAX.div_ceil(LEGACY_READ_MAX) {
        s.apply_orders(TaskOrders {
            reads: vec![ReadOrder {
                id: wire::read_id(u64::from(i) + 1),
                task_id: tid(1),
                offset: (i != 0).then_some(next),
                max: wire::READ_MAX,
            }],
            ..Default::default()
        });
        let sent = s.snapshot().unwrap();
        let report = TaskReport::parse(sent.body.as_bytes()).unwrap();
        let [answer] = report.reads.as_slice() else {
            panic!("expected exactly one read answer");
        };
        let end = (next + u64::from(LEGACY_READ_MAX)).min(total);
        assert_eq!((answer.from, answer.to), (Some(next), Some(end)));
        assert_eq!((answer.total, answer.dropped), (Some(total), Some(0)));
        text.extend_from_slice(answer.text.as_ref().unwrap().as_bytes());
        next = end;
        s.apply(LegacyReply::parse(b"{}").unwrap(), sent);
    }
    assert_eq!(next, total);
    assert_eq!(text, raw[start as usize..]);
}

#[tokio::test]
async fn paged_reads_keep_the_full_requested_range() {
    let host = host(Hosted::new("http://127.0.0.1:9").unwrap());
    host.stop_channel().await;
    let s = &host.shared;
    let raw = vec![0xff; wire::READ_MAX as usize];
    {
        let mut table = lock(&s.table);
        table.paged = true;
        bare_task(&mut table, 1);
        lock(&table.tasks[&tid(1)].out).push(&raw);
    }
    s.apply_orders(TaskOrders {
        reads: vec![ReadOrder {
            id: wire::read_id(1),
            task_id: tid(1),
            offset: None,
            max: wire::READ_MAX,
        }],
        ..Default::default()
    });
    let table = lock(&s.table);
    assert_eq!(table.answers[0].from, Some(0));
    assert_eq!(table.answers[0].to, Some(raw.len() as u64));
    assert_eq!(table.answers[0].text.as_ref().unwrap().len(), 3 * raw.len());
}

#[tokio::test]
async fn saturated_legacy_reports_make_progress_on_all_three_payload_groups() {
    let host = host(Hosted::new("http://127.0.0.1:9").unwrap());
    host.stop_channel().await;
    let s = &host.shared;
    let tail = vec![b'"'; wire::TAIL_BYTES];
    {
        let mut table = lock(&s.table);
        for n in 1..=200 {
            bare_task(&mut table, n);
            lock(&table.tasks[&tid(n)].out).push(&tail);
            if n <= 100 {
                end(&mut table, n, false);
            }
        }
    }
    let raw = vec![b'"'; wire::READ_MAX as usize];
    let reads: Vec<_> = (1..=wire::MAX_READS_PER_ORDER as u64)
        .map(|n| {
            ReadAnswer::ok(
                &ReadOrder {
                    id: wire::read_id(n),
                    task_id: tid(200),
                    offset: Some(0),
                    max: wire::READ_MAX,
                },
                0,
                &raw,
                u64::from(wire::READ_MAX),
                0,
            )
        })
        .collect();
    let (mut terminal_seen, mut running_seen, mut reads_seen) =
        (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for turn in 0..9 {
        {
            let mut table = lock(&s.table);
            // Keep all three groups saturated: no terminal receipts, new
            // live output and new demand as each read slot becomes free.
            for n in 101..=200 {
                lock(&table.tasks[&tid(n)].out).push(b"\"");
            }
            for read in &reads {
                if !table.answers.iter().any(|queued| queued.id == read.id) {
                    table.answers.push(read.clone());
                }
            }
        }
        let sent = s.snapshot().unwrap();
        assert!(sent.body.len() <= wire::MAX_REPORT_BYTES);
        let report = TaskReport::parse(sent.body.as_bytes()).unwrap();
        assert_eq!(report.tasks.len(), 200);
        assert!(report.tasks.iter().any(|entry| entry.tail.is_none()));
        let terminals: Vec<_> = report
            .tasks
            .iter()
            .filter(|e| e.is_ended() && e.tail.is_some())
            .collect();
        let running: Vec<_> = report
            .tasks
            .iter()
            .filter(|e| !e.is_ended() && e.tail.is_some())
            .collect();
        match turn % 3 {
            0 => assert!(!terminals.is_empty()),
            1 => assert!(!running.is_empty()),
            _ => assert!(!report.reads.is_empty()),
        }
        assert_eq!(sent.terminals.len(), terminals.len());
        assert_eq!(sent.running.len(), running.len());
        assert_eq!(sent.answers, report.reads);
        terminal_seen.extend(terminals.into_iter().map(|e| e.id.clone()));
        running_seen.extend(running.into_iter().map(|e| e.id.clone()));
        reads_seen.extend(report.reads.into_iter().map(|answer| answer.id));
        s.apply(LegacyReply::parse(b"{}").unwrap(), sent);
    }
    assert_eq!(terminal_seen.len(), 100);
    assert_eq!(running_seen.len(), 100);
    assert_eq!(reads_seen.len(), reads.len());
    assert!(
        lock(&s.table)
            .tasks
            .values()
            .all(|task| !task.terminal_confirmed)
    );
}

#[tokio::test]
async fn receipt_free_legacy_reports_rotate_final_tails_without_dropping_metadata() {
    let host = host(Hosted::new("http://127.0.0.1:9").unwrap());
    host.stop_channel().await;
    let s = &host.shared;
    let tail = vec![b'"'; wire::TAIL_BYTES];
    {
        let mut t = lock(&s.table);
        for n in 1..=150 {
            bare_task(&mut t, n);
            lock(&t.tasks[&tid(n)].out).push(&tail);
            end(&mut t, n, false);
        }
    }
    let mut seen = BTreeSet::new();
    for _ in 0..3 {
        let sent = s.snapshot().unwrap();
        assert!(sent.body.len() <= wire::MAX_REPORT_BYTES);
        let report = TaskReport::parse(sent.body.as_bytes()).unwrap();
        assert_eq!(report.tasks.len(), 150);
        assert!(report.tasks.iter().any(|e| e.tail.is_none()));
        let omitted = report.tasks.iter().find(|e| e.tail.is_none()).unwrap();
        // A claimed receipt for an entry whose tail did not fit is not proof.
        let reply = legacy_receipt(&omitted.id);
        for entry in report.tasks.into_iter().filter(|e| e.tail.is_some()) {
            seen.insert(entry.id);
        }
        s.apply(reply, sent);
    }
    assert_eq!(seen.len(), 150);
    assert!(
        lock(&s.table)
            .tasks
            .values()
            .all(|task| !task.terminal_confirmed)
    );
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
    assert!(
        std::env::var_os("CARGO_MANIFEST_DIR").is_some_and(|value| !value.is_empty()),
        "the parent must have CARGO_MANIFEST_DIR for this test to check scrubbing"
    );
    let r = start(
        &host,
        &dir,
        &tid(30),
        "(if defined CARGO_MANIFEST_DIR (echo leaked) else (echo clean))& echo %TERM%& exit /b 3",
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
