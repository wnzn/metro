//! Chosen folders per assignment: one runner serves different Spaces (and a
//! Chat) from different folders, checks each folder again before every job,
//! and never falls back to the default folder.

mod common;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{MockServer, Resp, config};
use metro_runner::client::ServerClient;
use metro_runner::confine::Workspace;
use metro_runner::folders::FolderPolicy;
use metro_runner::runner::{Runner, Step};
use metro_runner::spaces::SpaceRoots;
use metro_runner::tools::Registry;
use serde_json::{Value, json};

const V2: &str = "metro_rt_v2_test-credential";
const DEDICATED: &str = "metro_rt_test-dedicated";

struct World {
    _d: tempfile::TempDir,
    base: PathBuf,
    home: PathBuf,
}

/// base/ws (METRO_WORKSPACE), base/home/{a,b,c}, each with a marker file.
fn world() -> World {
    let d = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(d.path()).unwrap();
    std::fs::create_dir_all(base.join("ws/spaces/s-a")).unwrap();
    std::fs::write(base.join("ws/spaces/s-a/default-a"), "default of a").unwrap();
    let home = base.join("home");
    for n in ["a", "b", "c"] {
        std::fs::create_dir_all(home.join(n)).unwrap();
        std::fs::write(
            home.join(n).join(format!("marker-{n}")),
            format!("folder {n}"),
        )
        .unwrap();
    }
    World { _d: d, base, home }
}

fn runner(server: &str, w: &World, token: &str, extra: &[(&str, &str)]) -> Runner {
    let mut e: Vec<(&str, &str)> = vec![("METRO_RUNNER_TOKEN", token)];
    e.extend_from_slice(extra);
    let cfg = Arc::new(config(&w.base.join("ws"), &e));
    let policy = Arc::new(FolderPolicy::for_config(&cfg, |_| None).unwrap());
    let client = ServerClient::with(server, cfg.token.expose(), Duration::from_secs(5));
    let mut r = if token == V2 {
        let roots = SpaceRoots::open(&cfg.workspace).unwrap();
        Runner::per_space(
            client,
            cfg.clone(),
            Arc::new(roots),
            Duration::from_millis(10),
        )
    } else {
        let ws = Workspace::open(&cfg.workspace).unwrap();
        Runner::new(
            client,
            Registry::standard(cfg.clone(), Arc::new(ws)),
            Duration::from_millis(10),
        )
    };
    r.result_backoff =
        metro_runner::util::Backoff::new(Duration::from_millis(5), Duration::from_millis(20));
    r.with_folders(policy, cfg)
}

fn scripted(claims: Vec<Value>) -> MockServer {
    let next = std::sync::Mutex::new(claims.into_iter());
    MockServer::start(move |req, _| {
        if req.path == "/v1/runner/claim" {
            match next.lock().unwrap().next() {
                Some(b) => Resp::new(200, &b.to_string()),
                None => Resp::new(204, ""),
            }
        } else {
            Resp::new(200, "{}")
        }
    })
}

fn job(id: &str, tool: &str, args: Value, space: &str) -> Value {
    json!({"id": id, "tool": tool, "arguments": args, "space_id": space})
}

fn with_folder(mut j: Value, folder: &Path, others: &[(&str, &Path)]) -> Value {
    j["folder"] = json!(folder);
    j["others"] = others
        .iter()
        .map(|(s, f)| json!({"scope": s, "folder": f}))
        .collect();
    j
}

fn results(srv: &MockServer) -> Vec<Value> {
    srv.requests()
        .iter()
        .filter(|r| r.path.ends_with("/result"))
        .map(|r| serde_json::from_str(&r.body).unwrap())
        .collect()
}

fn run_all(r: &mut Runner, n: usize) {
    for _ in 0..n {
        assert!(matches!(r.step(), Step::Ran { reported: true, .. }));
    }
}

fn ok(v: &Value) -> bool {
    v["ok"].as_bool().unwrap()
}
fn out(v: &Value) -> &str {
    v["output"].as_str().unwrap()
}

#[test]
fn one_runner_serves_two_spaces_and_a_chat_each_from_its_own_folder() {
    let w = world();
    let (a, b, c) = (w.home.join("a"), w.home.join("b"), w.home.join("c"));
    let srv = scripted(vec![
        with_folder(
            job("j1", "workspace.list", json!({}), "s-a"),
            &a,
            &[("s-b", &b), ("c-chat", &c)],
        ),
        with_folder(
            job("j2", "workspace.list", json!({}), "s-b"),
            &b,
            &[("s-a", &a)],
        ),
        // The Chat's folder: write, read and a command's working folder.
        with_folder(
            job(
                "j3",
                "workspace.write",
                json!({"path": "notes.txt", "content": "hi"}),
                "c-chat",
            ),
            &c,
            &[("s-a", &a)],
        ),
        with_folder(
            job(
                "j4",
                "workspace.shell",
                json!({"command": "pwd; ls"}),
                "c-chat",
            ),
            &c,
            &[("s-a", &a)],
        ),
        // Neither Space can reach the other's folder, nor the default one.
        with_folder(
            job(
                "j5",
                "workspace.read",
                json!({"path": "../b/marker-b"}),
                "s-a",
            ),
            &a,
            &[("s-b", &b)],
        ),
        with_folder(
            job("j6", "workspace.read", json!({"path": "default-a"}), "s-a"),
            &a,
            &[],
        ),
    ]);
    let mut r = runner(&srv.url, &w, V2, &[]);
    run_all(&mut r, 6);
    let res = results(&srv);
    assert!(ok(&res[0]) && out(&res[0]).contains("marker-a") && !out(&res[0]).contains("marker-b"));
    assert!(ok(&res[1]) && out(&res[1]).contains("marker-b") && !out(&res[1]).contains("marker-a"));
    assert!(ok(&res[2]), "{}", out(&res[2]));
    assert_eq!(std::fs::read_to_string(c.join("notes.txt")).unwrap(), "hi");
    assert!(ok(&res[3]), "{}", out(&res[3]));
    assert!(out(&res[3]).contains(c.to_str().unwrap()) && out(&res[3]).contains("marker-c"));
    assert!(!ok(&res[4]), "{}", out(&res[4]));
    assert!(
        !ok(&res[5]),
        "the default folder is not reachable: {}",
        out(&res[5])
    );
}

#[test]
fn a_folder_that_fails_the_check_fails_the_job_and_never_runs_in_the_default_folder() {
    let w = world();
    let a = w.home.join("a");
    let b = w.home.join("b");
    symlink(&a, w.home.join("link")).unwrap();
    std::fs::create_dir_all(a.join("inner")).unwrap();
    let default = w.base.join("ws/spaces/s-a");
    let claims = vec![
        // Overlaps another assignment's folder (inside it).
        with_folder(
            job("j1", "workspace.list", json!({}), "s-b"),
            &a.join("inner"),
            &[("s-a", &a)],
        ),
        // Around another assignment's folder.
        with_folder(
            job("j2", "workspace.list", json!({}), "s-b"),
            &w.home,
            &[("s-a", &a)],
        ),
        // A link.
        with_folder(
            job("j3", "workspace.list", json!({}), "s-b"),
            &w.home.join("link"),
            &[],
        ),
        // Missing, relative, the default folder (protected), a root.
        with_folder(
            job("j4", "workspace.list", json!({}), "s-b"),
            &w.home.join("gone"),
            &[],
        ),
        with_folder(
            job("j5", "workspace.list", json!({}), "s-b"),
            Path::new("relative/x"),
            &[],
        ),
        with_folder(job("j6", "workspace.list", json!({}), "s-b"), &default, &[]),
        with_folder(
            job("j7", "workspace.list", json!({}), "s-b"),
            Path::new("/"),
            &[],
        ),
        // A fine one right after: the runner keeps working.
        with_folder(
            job("j8", "workspace.list", json!({}), "s-b"),
            &b,
            &[("s-a", &a)],
        ),
    ];
    let srv = scripted(claims);
    let mut r = runner(&srv.url, &w, V2, &[]);
    run_all(&mut r, 8);
    let res = results(&srv);
    for (i, r) in res.iter().take(7).enumerate() {
        assert!(!ok(r), "job {}: {}", i + 1, out(r));
        assert!(
            out(r).contains("can't be used"),
            "job {}: {}",
            i + 1,
            out(r)
        );
        // Nothing of the default folder, nor of another assignment, leaks.
        assert!(
            !out(r).contains("default-a") && !out(r).contains("s-a"),
            "{}",
            out(r)
        );
    }
    assert!(ok(&res[7]) && out(&res[7]).contains("marker-b"));
}

#[test]
fn a_chat_without_a_choice_works_in_its_own_private_default_folder_and_a_runner_without_folders_refuses_it()
 {
    let w = world();
    let mut write = job(
        "j1",
        "workspace.write",
        json!({"path": "hello.txt", "content": "from the chat"}),
        "c-chat",
    );
    write["scope"] = json!("chat");
    let mut list = job("j2", "workspace.list", json!({}), "c-chat");
    list["scope"] = json!("chat");
    // Another assignment's default never shows in it.
    let other = job("j3", "workspace.list", json!({}), "s-a");
    let mut chat_again = job("j4", "workspace.list", json!({}), "c-chat");
    chat_again["scope"] = json!("chat");
    let srv = scripted(vec![write, list, other, chat_again]);
    let mut r = runner(&srv.url, &w, V2, &[]);
    run_all(&mut r, 4);
    let res = results(&srv);
    assert!(ok(&res[0]), "{}", out(&res[0]));
    assert!(
        ok(&res[1]) && out(&res[1]).contains("hello.txt"),
        "{}",
        out(&res[1])
    );
    assert!(
        ok(&res[2]) && !out(&res[2]).contains("hello.txt"),
        "{}",
        out(&res[2])
    );
    let root = w.base.join("ws/spaces/c-chat");
    assert_eq!(
        std::fs::read_to_string(root.join("hello.txt")).unwrap(),
        "from the chat"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        // Created by the same call as a Space's default folder (its mode).
        assert_eq!(mode(&root), 0o755);
    }
    // A runner that was never given folder support refuses every Chat job
    // (and every folder job) instead of running it in a folder it can't vouch for.
    let mut plain_folder = job("j5", "workspace.list", json!({}), "s-a");
    plain_folder["folder"] = json!(w.home.join("a"));
    let mut chat = job("j6", "workspace.list", json!({}), "c-chat");
    chat["scope"] = json!("chat");
    let srv = scripted(vec![chat, plain_folder]);
    let mut r = runner(&srv.url, &w, V2, &[]);
    r.folders = None;
    run_all(&mut r, 2);
    let res = results(&srv);
    for r in &res {
        assert!(
            !ok(r) && out(r).contains("can't serve chosen folders"),
            "{}",
            out(r)
        );
    }
}

#[test]
fn no_choice_can_equal_contain_or_sit_inside_a_chats_default_folder() {
    let w = world();
    let default = w.base.join("ws/spaces/c-chat");
    std::fs::create_dir_all(default.join("inner")).unwrap();
    // The Chat's own default and every folder around or inside it (the
    // runner's workspace is protected, so nobody can choose into it).
    let targets = [
        default.clone(),
        default.join("inner"),
        w.base.join("ws/spaces"),
        w.base.join("ws"),
        w.base.clone(),
    ];
    let mut claims = Vec::new();
    for (i, t) in targets.iter().enumerate() {
        claims.push(with_folder(
            job(&format!("j{i}"), "workspace.list", json!({}), "s-b"),
            t,
            &[],
        ));
    }
    // And the same through the folder checks the server asks before it
    // stores a choice.
    claims.push(job(
        "jc",
        "folder.check",
        json!({"scope": "c-other", "folder": default, "others": []}),
        "c-other",
    ));
    let n = claims.len();
    let srv = scripted(claims);
    let mut r = runner(&srv.url, &w, V2, &[]);
    run_all(&mut r, n);
    for r in results(&srv) {
        assert!(
            !ok(&r),
            "a choice touching a Chat's default folder was accepted"
        );
    }
}

#[test]
fn a_dedicated_runner_never_serves_a_chat_with_or_without_a_chosen_folder() {
    let w = world();
    let mut plain = job("j1", "workspace.list", json!({}), "c-chat");
    plain["scope"] = json!("chat");
    let mut chosen = with_folder(
        job("j2", "workspace.list", json!({}), "c-chat"),
        &w.home.join("a"),
        &[],
    );
    chosen["scope"] = json!("chat");
    let srv = scripted(vec![plain, chosen]);
    let mut r = runner(&srv.url, &w, DEDICATED, &[]);
    run_all(&mut r, 2);
    for res in results(&srv) {
        assert!(
            !ok(&res) && out(&res).contains("never serves a Chat"),
            "{}",
            out(&res)
        );
    }
}

#[test]
fn a_dedicated_runner_uses_the_chosen_folder_instead_of_its_workspace() {
    let w = world();
    std::fs::write(w.base.join("ws/dedicated-root"), "ws").unwrap();
    let a = w.home.join("a");
    let srv = scripted(vec![
        job("j1", "workspace.list", json!({}), "s-x"),
        with_folder(job("j2", "workspace.list", json!({}), "s-x"), &a, &[]),
        with_folder(
            job("j3", "workspace.list", json!({}), "s-x"),
            &w.home.join("nope"),
            &[],
        ),
    ]);
    let mut r = runner(&srv.url, &w, DEDICATED, &[]);
    run_all(&mut r, 3);
    let res = results(&srv);
    assert!(out(&res[0]).contains("dedicated-root"));
    assert!(
        ok(&res[1])
            && out(&res[1]).contains("marker-a")
            && !out(&res[1]).contains("dedicated-root")
    );
    assert!(!ok(&res[2]));
}

#[test]
fn the_folder_jobs_check_and_list_through_the_claim_loop() {
    let w = world();
    let a = w.home.join("a");
    std::fs::create_dir_all(a.join("sub")).unwrap();
    let srv = scripted(vec![
        job(
            "j1",
            "folder.check",
            json!({"scope": "s-a", "folder": format!("{}/./", a.display()), "others": []}),
            "s-a",
        ),
        job(
            "j2",
            "folder.check",
            json!({"scope": "s-b", "folder": a.join("sub"),
                   "others": [{"scope": "s-a", "folder": a}]}),
            "s-b",
        ),
        job(
            "j3",
            "folder.list",
            json!({"scope": "s-a", "path": a, "others": []}),
            "s-a",
        ),
    ]);
    let mut r = runner(&srv.url, &w, V2, &[]);
    run_all(&mut r, 3);
    let res = results(&srv);
    assert!(ok(&res[0]), "{}", out(&res[0]));
    assert_eq!(
        serde_json::from_str::<Value>(out(&res[0])).unwrap()["folder"],
        a.to_str().unwrap()
    );
    assert!(!ok(&res[1]));
    assert_eq!(
        serde_json::from_str::<Value>(out(&res[1])).unwrap()["code"],
        "folder_overlaps"
    );
    assert!(ok(&res[2]));
    let listing: Value = serde_json::from_str(out(&res[2])).unwrap();
    assert_eq!(listing["entries"], json!([{"name": "sub", "usable": true}]));
}

#[test]
fn folder_roots_limit_every_job_and_a_bad_root_stops_the_runner_from_starting() {
    let w = world();
    let a = w.home.join("a");
    let b = w.home.join("b");
    let conf = w.base.join("runner.json");
    std::fs::write(&conf, json!({"folder_roots": [a]}).to_string()).unwrap();
    let srv = scripted(vec![
        with_folder(job("j1", "workspace.list", json!({}), "s-a"), &a, &[]),
        with_folder(job("j2", "workspace.list", json!({}), "s-a"), &b, &[]),
        job(
            "j3",
            "folder.check",
            json!({"scope": "s-a", "folder": b, "others": []}),
            "s-a",
        ),
    ]);
    let mut r = runner(
        &srv.url,
        &w,
        V2,
        &[("METRO_RUNNER_CONFIG", conf.to_str().unwrap())],
    );
    run_all(&mut r, 3);
    let res = results(&srv);
    assert!(ok(&res[0]));
    assert!(
        !ok(&res[1]) && out(&res[1]).contains("allows"),
        "{}",
        out(&res[1])
    );
    assert_eq!(
        serde_json::from_str::<Value>(out(&res[2])).unwrap()["code"],
        "folder_outside_roots"
    );

    // A root that doesn't exist, and one inside the runner's own config area.
    for roots in [
        json!([w.home.join("missing")]),
        json!([w.base.join("ws/spaces")]),
    ] {
        std::fs::write(&conf, json!({"folder_roots": roots}).to_string()).unwrap();
        let cfg = config(
            &w.base.join("ws"),
            &[
                ("METRO_RUNNER_TOKEN", V2),
                ("METRO_RUNNER_CONFIG", conf.to_str().unwrap()),
            ],
        );
        let err = FolderPolicy::for_config(&cfg, |_| None)
            .err()
            .expect("startup error");
        assert!(err.contains("folder_roots"), "{err}");
    }
    // An empty list is a config error, not "nothing allowed" or "anything".
    std::fs::write(&conf, r#"{"folder_roots": []}"#).unwrap();
    let e = metro_runner::config::Config::from_lookup(|k| match k {
        "METRO_RUNNER_TOKEN" => Some(V2.to_owned()),
        "METRO_WORKSPACE" => Some(w.base.join("ws").to_string_lossy().into_owned()),
        "METRO_RUNNER_CONFIG" => Some(conf.to_string_lossy().into_owned()),
        _ => None,
    })
    .unwrap_err();
    assert!(e.to_string().contains("empty"), "{e}");
}

#[test]
fn project_context_runs_in_the_chosen_folder_only() {
    let w = world();
    std::fs::write(w.home.join("a/AGENTS.md"), "folder a rules").unwrap();
    std::fs::write(w.base.join("ws/spaces/s-a/AGENTS.md"), "default rules").unwrap();
    std::fs::create_dir_all(w.home.join("b/.agents/skills/only-b")).unwrap();
    std::fs::write(
        w.home.join("b/.agents/skills/only-b/SKILL.md"),
        "---\nname: only-b\ndescription: B.\n---\nbody of b",
    )
    .unwrap();
    let a = w.home.join("a");
    let b = w.home.join("b");
    let srv = scripted(vec![
        with_folder(
            job("1", "project.context", json!({}), "s-a"),
            &a,
            &[("s-b", &b)],
        ),
        job("2", "project.context", json!({}), "s-a"),
        with_folder(
            job(
                "3",
                "skill.read",
                json!({"name": "only-b", "source": "project"}),
                "s-a",
            ),
            &a,
            &[("s-b", &b)],
        ),
        with_folder(
            job(
                "4",
                "skill.read",
                json!({"name": "only-b", "source": "project"}),
                "s-b",
            ),
            &b,
            &[("s-a", &a)],
        ),
    ]);
    let mut r = runner(&srv.url, &w, V2, &[]);
    run_all(&mut r, 4);
    let res = results(&srv);
    let ctx = |i: usize| -> Value { serde_json::from_str(out(&res[i])).unwrap() };
    assert!(ok(&res[0]) && ok(&res[1]));
    assert_eq!(ctx(0)["instructions"]["text"], "folder a rules");
    assert_eq!(ctx(0)["skills"], json!([]));
    assert_eq!(ctx(1)["instructions"]["text"], "default rules");
    // Space a can't reach b's project skill; b can.
    assert!(!ok(&res[2]), "{}", out(&res[2]));
    assert!(ok(&res[3]) && out(&res[3]).contains("body of b"));
}
