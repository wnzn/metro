//! Tool dispatch, check subprocess and stdio MCP through the registry.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{config, fixture};
use metro_runner::confine::Workspace;
use metro_runner::tools::Registry;
use serde_json::{Value, json};

fn registry(ws: &std::path::Path, extra: &[(&str, &str)]) -> Registry {
    let cfg = config(ws, extra);
    let w = Workspace::open(&cfg.workspace).unwrap();
    Registry::standard(Arc::new(cfg), Arc::new(w))
}

fn mcp_argv(mode: &str) -> String {
    serde_json::to_string(&[
        "python3",
        "-I",
        fixture("fake_mcp.py").to_str().unwrap(),
        mode,
    ])
    .unwrap()
}

fn have_python() -> bool {
    std::process::Command::new("python3")
        .arg("-c")
        .arg("1")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn registry_names() {
    let ws = tempfile::tempdir().unwrap();
    let r = registry(ws.path(), &[]);
    assert_eq!(
        r.names(),
        vec![
            "project.context",
            "skill.read",
            "workspace.check",
            "workspace.list",
            "workspace.mcp",
            "workspace.mcp_list",
            "workspace.read",
            "workspace.shell",
            "workspace.write"
        ]
    );
}

#[test]
fn list_defaults_to_root_and_validates_args() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("a"), "1").unwrap();
    let r = registry(ws.path(), &[]);
    let out = r.dispatch("workspace.list", &json!({}));
    assert!(out.ok, "{}", out.output);
    let v: Value = serde_json::from_str(&out.output).unwrap();
    assert_eq!(v["path"], ".");
    let entry = &v["entries"][0];
    assert_eq!(
        (&entry["name"], &entry["type"], &entry["size"]),
        (&json!("a"), &json!("file"), &json!(1))
    );
    // `files_v1`: the time it last changed, seconds since the epoch.
    assert!(
        entry["modified"]
            .as_i64()
            .is_some_and(|m| m > 1_000_000_000)
    );

    assert!(!r.dispatch("workspace.list", &json!({"path": 5})).ok);
    assert!(
        !r.dispatch("workspace.list", &json!({"path": ".", "recursive": true}))
            .ok
    );
    assert!(!r.dispatch("workspace.list", &json!([])).ok);
    assert!(!r.dispatch("workspace.read", &json!({})).ok);
    assert!(
        !r.dispatch("workspace.read", &json!({"path": "/etc/passwd"}))
            .ok
    );
    assert!(
        !r.dispatch("workspace.check", &json!({"argv": ["sh"]})).ok,
        "check takes no arguments"
    );
}

#[test]
fn check_not_configured() {
    let ws = tempfile::tempdir().unwrap();
    let r = registry(ws.path(), &[]);
    let out = r.dispatch("workspace.check", &json!({}));
    assert!(!out.ok);
    assert!(out.output.contains("METRO_CHECK_ARGV"));
    let out = r.dispatch("workspace.mcp_list", &json!({}));
    assert!(!out.ok && out.output.contains("METRO_MCP_ARGV"));
}

#[test]
fn check_reports_exit_and_streams() {
    let ws = tempfile::tempdir().unwrap();
    let argv = r#"["/bin/sh","-c","echo out; echo err >&2; exit 3"]"#;
    let r = registry(ws.path(), &[("METRO_CHECK_ARGV", argv)]);
    let out = r.dispatch("workspace.check", &json!({}));
    assert!(!out.ok);
    assert_eq!(
        out.output,
        "exit: 3\n--- stdout ---\nout\n--- stderr ---\nerr\n"
    );

    let r = registry(ws.path(), &[("METRO_CHECK_ARGV", r#"["/bin/true"]"#)]);
    let out = r.dispatch("workspace.check", &json!({}));
    assert!(out.ok, "{}", out.output);
}

#[test]
fn check_timeout() {
    let ws = tempfile::tempdir().unwrap();
    let r = registry(
        ws.path(),
        &[
            ("METRO_CHECK_ARGV", r#"["/bin/sleep","30"]"#),
            ("METRO_CHECK_TIMEOUT_SECS", "1"),
        ],
    );
    let t = Instant::now();
    let out = r.dispatch("workspace.check", &json!({}));
    assert!(!out.ok);
    assert!(out.output.contains("timed out"), "{}", out.output);
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
fn mcp_list_paginates() {
    if !have_python() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let ws = tempfile::tempdir().unwrap();
    let r = registry(ws.path(), &[("METRO_MCP_ARGV", &mcp_argv("normal"))]);
    let out = r.dispatch("workspace.mcp_list", &json!({}));
    assert!(out.ok, "{}", out.output);
    let v: Value = serde_json::from_str(&out.output).unwrap();
    let names: Vec<_> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["echo", "fail", "env", "page2"]);
    assert!(v[0]["inputSchema"].is_object());
}

#[test]
fn mcp_call_paths() {
    if !have_python() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let ws = tempfile::tempdir().unwrap();
    let r = registry(ws.path(), &[("METRO_MCP_ARGV", &mcp_argv("normal"))]);

    let out = r.dispatch(
        "workspace.mcp",
        &json!({"name": "echo", "arguments": {"text": "hey"}}),
    );
    assert_eq!((out.ok, out.output.as_str()), (true, "echo:hey"));

    let out = r.dispatch("workspace.mcp", &json!({"name": "fail", "arguments": {}}));
    assert_eq!((out.ok, out.output.as_str()), (false, "it broke"));

    let out = r.dispatch("workspace.mcp", &json!({"name": "nope", "arguments": {}}));
    assert!(!out.ok && out.output.contains("-32602"), "{}", out.output);

    // No inherited secrets, cwd is the workspace.
    // SAFETY: test-only env mutation before spawning.
    unsafe { std::env::set_var("METRO_RUNNER_TOKEN", "should-not-leak") };
    let out = r.dispatch("workspace.mcp", &json!({"name": "env", "arguments": {}}));
    assert!(out.ok);
    let canon = std::fs::canonicalize(ws.path()).unwrap();
    assert_eq!(out.output, format!("cwd={} keys=", canon.display()));

    assert!(
        !r.dispatch("workspace.mcp", &json!({"name": "echo", "arguments": [1]}))
            .ok
    );
    assert!(!r.dispatch("workspace.mcp", &json!({"arguments": {}})).ok);
}

/// The calling Space gets the MCP server's error; the capability report,
/// which every Space of the runner reads, gets only Metro's category.
#[test]
fn mcp_server_errors_reach_the_job_but_never_the_report() {
    if !have_python() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let ws = tempfile::tempdir().unwrap();
    let cfg = Arc::new(config(
        ws.path(),
        &[("METRO_MCP_ARGV", &mcp_argv("normal"))],
    ));
    let w = Workspace::open(&cfg.workspace).unwrap();
    let r = Registry::standard(cfg.clone(), Arc::new(w));
    let marker = "secret-plan-MARKER.md";
    let out = r.dispatch("workspace.mcp", &json!({"name": marker, "arguments": {}}));
    assert!(!out.ok && out.output.contains(marker), "{}", out.output);
    let report = cfg.caps.report(None);
    let json = report.to_json();
    assert!(!json.contains("MARKER"), "{json}");
    assert_eq!(report.mcp_servers[0].reason.as_deref(), Some("call_failed"));
    assert!(report.validate().is_ok());
}

#[test]
fn mcp_failures_fail_cleanly() {
    if !have_python() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let ws = tempfile::tempdir().unwrap();

    let r = registry(ws.path(), &[("METRO_MCP_ARGV", &mcp_argv("badversion"))]);
    let out = r.dispatch("workspace.mcp_list", &json!({}));
    assert!(
        !out.ok && out.output.contains("unsupported MCP protocol version"),
        "{}",
        out.output
    );

    let r = registry(ws.path(), &[("METRO_MCP_ARGV", &mcp_argv("notools"))]);
    let out = r.dispatch("workspace.mcp_list", &json!({}));
    assert!(
        !out.ok && out.output.contains("'tools' capability"),
        "{}",
        out.output
    );

    let r = registry(ws.path(), &[("METRO_MCP_ARGV", &mcp_argv("crash"))]);
    let out = r.dispatch("workspace.mcp_list", &json!({}));
    assert!(
        !out.ok && out.output.contains("exited") && out.output.contains("fatal: boom"),
        "{}",
        out.output
    );

    let r = registry(
        ws.path(),
        &[
            ("METRO_MCP_ARGV", &mcp_argv("hang")),
            ("METRO_MCP_TIMEOUT_SECS", "1"),
        ],
    );
    let t = Instant::now();
    let out = r.dispatch("workspace.mcp_list", &json!({}));
    assert!(
        !out.ok && out.output.contains("timed out"),
        "{}",
        out.output
    );
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());

    let r = registry(ws.path(), &[("METRO_MCP_ARGV", r#"["/nonexistent/mcp"]"#)]);
    let out = r.dispatch("workspace.mcp_list", &json!({}));
    assert!(
        !out.ok && out.output.contains("failed to start"),
        "{}",
        out.output
    );
}

/// Opt-in interop check against a real MCP server, e.g.
/// `METRO_TEST_REAL_MCP_ARGV='["uvx","mcp-server-time"]'`.
#[test]
fn real_mcp_server_interop() {
    let Some(argv) = std::env::var("METRO_TEST_REAL_MCP_ARGV")
        .ok()
        .filter(|s| !s.is_empty())
    else {
        eprintln!("skipping: METRO_TEST_REAL_MCP_ARGV not set");
        return;
    };
    let ws = tempfile::tempdir().unwrap();
    let r = registry(
        ws.path(),
        &[("METRO_MCP_ARGV", &argv), ("METRO_MCP_TIMEOUT_SECS", "90")],
    );
    let out = r.dispatch("workspace.mcp_list", &json!({}));
    assert!(out.ok, "{}", out.output);
    let tools: Value = serde_json::from_str(&out.output).unwrap();
    assert!(!tools.as_array().unwrap().is_empty());
    eprintln!(
        "real MCP tools: {}",
        tools
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    if let (Ok(name), Ok(args)) = (
        std::env::var("METRO_TEST_REAL_MCP_TOOL"),
        std::env::var("METRO_TEST_REAL_MCP_ARGS"),
    ) {
        let args: Value = serde_json::from_str(&args).unwrap();
        let out = r.dispatch("workspace.mcp", &json!({"name": name, "arguments": args}));
        eprintln!("real MCP call ok={} output={}", out.ok, out.output);
        assert!(out.ok, "{}", out.output);
    }
}

/// A runner config file outside the workspace, with `json` in it.
fn runner_config(json: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("metro-runner.json"), json).unwrap();
    d
}

fn server(mode: &str, env: &str) -> String {
    format!(r#"{{"argv": {}, "env": {env}}}"#, mcp_argv(mode))
}

#[test]
fn named_mcp_servers_from_the_runner_config() {
    if !have_python() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let ws = tempfile::tempdir().unwrap();
    let conf = runner_config(&format!(
        r#"{{"mcp_servers": {{"alpha": {}, "beta": {}}}}}"#,
        server("normal", r#"{"MCP_LEVEL": "one"}"#),
        server("second", "{}")
    ));
    let path = conf.path().join("metro-runner.json");
    let cfg = config(
        ws.path(),
        &[("METRO_RUNNER_CONFIG", path.to_str().unwrap())],
    );
    assert_eq!(cfg.caps.server_names(), ["alpha", "beta"]);
    let caps = cfg.caps.clone();
    let w = Workspace::open(&cfg.workspace).unwrap();
    let r = Registry::standard(Arc::new(cfg), Arc::new(w));

    let get = |server: &str| {
        r.dispatch(
            "workspace.mcp",
            &json!({"server": server, "name": "getenv", "arguments": {"key": "MCP_LEVEL"}}),
        )
    };
    assert_eq!(get("alpha").output, "normal:one");
    assert_eq!(get("beta").output, "second:<unset>");
    let out = get("gamma");
    assert!(
        !out.ok && out.output.contains("alpha, beta"),
        "{}",
        out.output
    );
    // Two servers and none named: refused, never a guess.
    let out = r.dispatch("workspace.mcp_list", &json!({}));
    assert!(!out.ok && out.output.contains("`server`"), "{}", out.output);

    let out = r.dispatch("workspace.mcp_list", &json!({"server": "beta"}));
    assert!(out.ok, "{}", out.output);
    let report = caps.report(None);
    assert_eq!(report.mcp_servers[1].tool_count, Some(4));
    assert_eq!(report.mcp_servers[1].tools[0], "echo");
    assert!(!report.to_json().contains("MCP_LEVEL"));
}

#[test]
fn legacy_argv_is_the_default_server_beside_the_file() {
    if !have_python() {
        eprintln!("skipping: python3 not available");
        return;
    }
    let ws = tempfile::tempdir().unwrap();
    let conf = runner_config(&format!(
        r#"{{"mcp_servers": {{"beta": {}}}}}"#,
        server("second", "{}")
    ));
    let path = conf.path().join("metro-runner.json");
    let r = registry(
        ws.path(),
        &[
            ("METRO_RUNNER_CONFIG", path.to_str().unwrap()),
            ("METRO_MCP_ARGV", &mcp_argv("normal")),
        ],
    );
    // An older server sends no `server`: the legacy one answers, as before.
    let out = r.dispatch("workspace.mcp", &json!({"name": "getenv", "arguments": {}}));
    assert_eq!(out.output, "normal:<unset>");
    let out = r.dispatch(
        "workspace.mcp",
        &json!({"server": "beta", "name": "getenv", "arguments": {}}),
    );
    assert_eq!(out.output, "second:<unset>");
}

#[test]
fn runner_config_is_refused_inside_the_workspace_or_when_invalid() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("metro-runner.json"), "{}").unwrap();
    let inside = ws.path().join("metro-runner.json");
    let lookup = |extra: &[(&str, &str)]| {
        let w = ws.path().to_str().unwrap().to_owned();
        let m: std::collections::HashMap<String, String> = extra
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .chain([
                ("METRO_RUNNER_TOKEN".to_string(), "tok".to_string()),
                ("METRO_WORKSPACE".to_string(), w),
            ])
            .collect();
        metro_runner::config::Config::from_lookup(|k| m.get(k).cloned())
    };
    let e = lookup(&[("METRO_RUNNER_CONFIG", inside.to_str().unwrap())]).unwrap_err();
    assert!(e.0.contains("agents can write"), "{e}");
    // A dedicated runner never reads a default file from its workspace.
    assert!(lookup(&[]).unwrap().runner_config.is_none());
    let conf = runner_config(
        r#"{"mcp_servers": {"a": {"argv": ["x"], "env": {"K": "sekrit", "K": "2"}}}}"#,
    );
    let p = conf.path().join("metro-runner.json");
    let e = lookup(&[("METRO_RUNNER_CONFIG", p.to_str().unwrap())]).unwrap_err();
    assert!(e.0.contains("duplicate") && !e.0.contains("sekrit"), "{e}");
    let conf = runner_config(&format!(
        r#"{{"skills_dir": {:?}}}"#,
        ws.path().to_str().unwrap()
    ));
    let p = conf.path().join("metro-runner.json");
    assert!(lookup(&[("METRO_RUNNER_CONFIG", p.to_str().unwrap())]).is_err());
    assert!(lookup(&[("METRO_RUNNER_CONFIG", "/definitely/missing.json")]).is_err());
    // Legacy and file `default` together are ambiguous.
    let conf = runner_config(r#"{"mcp_servers": {"default": {"argv": ["x"]}}}"#);
    let p = conf.path().join("metro-runner.json");
    assert!(
        lookup(&[
            ("METRO_RUNNER_CONFIG", p.to_str().unwrap()),
            ("METRO_MCP_ARGV", r#"["y"]"#)
        ])
        .is_err()
    );
}

#[test]
fn skills_are_listed_and_read_without_following_links() {
    let ws = tempfile::tempdir().unwrap();
    let skills = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    let s = skills.path().join("pdf-forms");
    std::fs::create_dir_all(s.join("scripts")).unwrap();
    std::fs::write(
        s.join("SKILL.md"),
        "---\nname: pdf-forms\ndescription: Fill PDF forms.\n---\n# How\nSee scripts/fill.py\n",
    )
    .unwrap();
    std::fs::write(s.join("scripts/fill.py"), "print(1)\n").unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), s.join("leak.txt")).unwrap();
    std::os::unix::fs::symlink("scripts/fill.py", s.join("inner.py")).unwrap();
    std::os::unix::fs::symlink(outside.path(), skills.path().join("linked")).unwrap();
    let conf = runner_config(&format!(
        r#"{{"skills_dir": {:?}}}"#,
        skills.path().to_str().unwrap()
    ));
    let path = conf.path().join("metro-runner.json");
    let cfg = config(
        ws.path(),
        &[("METRO_RUNNER_CONFIG", path.to_str().unwrap())],
    );
    let report = cfg.caps.report(None);
    assert_eq!(report.skills.len(), 1);
    assert_eq!(report.skills[0].description, "Fill PDF forms.");
    let w = Workspace::open(&cfg.workspace).unwrap();
    let r = Registry::standard(Arc::new(cfg), Arc::new(w));

    let read = |args: Value| r.dispatch("skill.read", &args);
    let out = read(json!({"name": "pdf-forms"}));
    assert!(out.ok && out.output.contains("# How"), "{}", out.output);
    let out = read(json!({"name": "pdf-forms", "path": "scripts/fill.py"}));
    assert_eq!((out.ok, out.output.as_str()), (true, "print(1)\n"));
    let out = read(json!({"name": "pdf-forms", "path": "scripts"}));
    assert!(out.ok && out.output.contains("fill.py"), "{}", out.output);
    for bad in [
        json!({"name": "pdf-forms", "path": "leak.txt"}),
        json!({"name": "pdf-forms", "path": "inner.py"}),
        json!({"name": "pdf-forms", "path": "../pdf-forms/SKILL.md"}),
        json!({"name": "pdf-forms", "path": "/etc/passwd"}),
        json!({"name": "linked", "path": "secret.txt"}),
        json!({"name": "../x"}),
        json!({"name": "pdf-forms", "extra": 1}),
        json!({}),
    ] {
        let out = read(bad.clone());
        assert!(!out.ok, "{bad}: {}", out.output);
        assert!(
            !out.output.contains("secret\n") && out.output != "secret",
            "{bad}"
        );
    }
    // No skills folder: a clear refusal.
    let r = registry(ws.path(), &[]);
    let out = r.dispatch("skill.read", &json!({"name": "pdf-forms"}));
    assert!(!out.ok && out.output.contains("no skills folder"));
}

#[test]
fn project_context_and_project_skills_stay_in_the_job_folder() {
    use std::os::unix::fs::symlink;
    let ws = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(ws.path()).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let o = outside.path();
    std::fs::write(o.join("secret.txt"), "SECRET-OUTSIDE").unwrap();
    std::fs::create_dir_all(o.join("evil")).unwrap();
    std::fs::write(
        o.join("evil/SKILL.md"),
        "---\nname: evil\ndescription: E\n---\nSECRET-OUTSIDE",
    )
    .unwrap();
    std::fs::write(root.join("AGENTS.md"), "Use tabs.").unwrap();
    std::fs::write(root.join("CLAUDE.md"), "ignored").unwrap();
    let skills = root.join(".agents/skills");
    std::fs::create_dir_all(skills.join("review/notes")).unwrap();
    std::fs::write(
        skills.join("review/SKILL.md"),
        "---\nname: review\ndescription: Review a change.\n---\n# Steps",
    )
    .unwrap();
    std::fs::write(skills.join("review/notes/a.md"), "note a").unwrap();
    symlink(o.join("secret.txt"), skills.join("review/leak.txt")).unwrap();
    symlink(o.join("evil"), skills.join("evil")).unwrap();
    let r = registry(&root, &[]);

    let out = r.dispatch("project.context", &json!({}));
    assert!(out.ok, "{}", out.output);
    let v: Value = serde_json::from_str(&out.output).unwrap();
    assert_eq!(
        v,
        json!({
            "instructions": {"file": "AGENTS.md", "text": "Use tabs.", "bytes": 9, "truncated": false},
            "skills": [{"name": "review", "description": "Review a change."}],
            "skipped": [{"name": "evil", "reason": "link"}],
        })
    );
    assert!(!out.output.contains(&*root.to_string_lossy()));
    assert!(!r.dispatch("project.context", &json!({"path": "/"})).ok);

    let read = |args: Value| r.dispatch("skill.read", &args);
    let out = read(json!({"name": "review", "source": "project"}));
    assert!(out.ok && out.output.ends_with("# Steps"), "{}", out.output);
    let out = read(json!({"name": "review", "source": "project", "path": "notes/a.md"}));
    assert_eq!((out.ok, out.output.as_str()), (true, "note a"));
    let out = read(json!({"name": "review", "source": "project", "path": "notes"}));
    assert!(out.ok && out.output.contains("a.md"), "{}", out.output);
    for bad in [
        json!({"name": "evil", "source": "project"}),
        json!({"name": "review", "source": "project", "path": "leak.txt"}),
        json!({"name": "review", "source": "project", "path": "../../../AGENTS.md"}),
        json!({"name": "review", "source": "project", "path": "/etc/passwd"}),
        json!({"name": "../../x", "source": "project"}),
        json!({"name": "missing", "source": "project"}),
        json!({"name": "review", "source": "elsewhere"}),
    ] {
        let out = read(bad.clone());
        assert!(!out.ok, "{bad}: {}", out.output);
        assert!(!out.output.contains("SECRET"), "{bad}: {}", out.output);
    }
    // Without `source` it is still the runner's own skills folder.
    let out = read(json!({"name": "review"}));
    assert!(
        !out.ok && out.output.contains("no skills folder"),
        "{}",
        out.output
    );
    // `.agents` itself a link: no project skill can be read through it.
    let ws2 = tempfile::tempdir().unwrap();
    let root2 = std::fs::canonicalize(ws2.path()).unwrap();
    symlink(root.join(".agents"), root2.join(".agents")).unwrap();
    let r2 = registry(&root2, &[]);
    let out = r2.dispatch(
        "skill.read",
        &json!({"name": "review", "source": "project"}),
    );
    assert!(!out.ok, "{}", out.output);
    let out = r2.dispatch("project.context", &json!({}));
    assert!(
        out.ok && out.output.contains(r#"{"name":".agents","reason":"link"}"#),
        "{}",
        out.output
    );
}
