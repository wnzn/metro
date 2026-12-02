//! A personal Chat's agent with a runner: which workspace tools it is offered
//! (the person's switches, the runner's policy, an organization runner's own
//! sandbox rule), how a call is checked again when it happens, who may
//! approve a command, and that people's Chats on one runner stay apart. A
//! scripted model drives the real Rig tool loop; the runner is scripted too.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::routing::post;
use metro_server::auth::{AuthFailure, AuthFuture, HumanAuth, UserIdentity};
use metro_server::db::Db;
use metro_server::{AppState, Config, Limits, ModelConfig, router};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::sync::Notify;

const ALICE: &str = "alice-token";
const BOB: &str = "bob-token";
/// Carol is an organization admin.
const CAROL: &str = "carol-token";
const PROTOCOL: &str = "X-Metro-Runner-Protocol";

struct FakeAuth(HashMap<String, UserIdentity>);

impl HumanAuth for FakeAuth {
    fn identity<'a>(&'a self, bearer: &'a str) -> AuthFuture<'a> {
        Box::pin(async move {
            self.0
                .get(bearer)
                .cloned()
                .ok_or_else(|| AuthFailure::Rejected("unknown token".to_owned()))
        })
    }
    fn namespace(&self) -> &str {
        "dev"
    }
}

/// What the scripted model was asked, and a gate for "slow:" turns.
#[derive(Clone, Default)]
struct Model {
    seen: Arc<Mutex<Vec<Value>>>,
    release: Arc<Notify>,
}

/// A person's message `do:<tool>:<json>` makes the model call that tool; the
/// next turn quotes the tool's answer. `slow:` first waits to be released.
async fn mock_model(m: Model) -> ModelConfig {
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let m = m.clone();
            async move {
                m.seen.lock().unwrap().push(body.clone());
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let tool_reply = messages.iter().rev().find(|x| x["role"] == "tool");
                let message = match tool_reply {
                    Some(reply) => {
                        let text = match &reply["content"] {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        json!({"role": "assistant", "content": format!("tool said: {text}")})
                    }
                    None => {
                        let text = messages
                            .iter()
                            .rev()
                            .find(|x| x["role"] == "user")
                            .map(|x| match &x["content"] {
                                Value::String(s) => s.clone(),
                                Value::Array(parts) => parts
                                    .iter()
                                    .filter_map(|p| p["text"].as_str())
                                    .collect::<Vec<_>>()
                                    .join(" "),
                                other => other.to_string(),
                            })
                            .unwrap_or_default();
                        if text.contains("slow:") {
                            m.release.notified().await;
                        }
                        match text.split("do:").nth(1) {
                            Some(rest) => {
                                let (name, tail) = rest.split_once(':').unwrap_or((rest, "{}"));
                                // The JSON object that follows, by its braces.
                                let mut depth = 0;
                                let mut end = 0;
                                for (i, c) in tail.char_indices() {
                                    match c {
                                        '{' => depth += 1,
                                        '}' => {
                                            depth -= 1;
                                            if depth == 0 {
                                                end = i + 1;
                                                break;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                let args = if end > 0 { &tail[..end] } else { "{}" };
                                json!({"role": "assistant", "content": null, "tool_calls": [{
                                    "id": "call_1", "type": "function",
                                    "function": {"name": name.trim(), "arguments": args}}]})
                            }
                            None => json!({"role": "assistant", "content": "ok"}),
                        }
                    }
                };
                let finish = if message["tool_calls"].is_array() {
                    "tool_calls"
                } else {
                    "stop"
                };
                Json(json!({
                    "id": "chatcmpl-1", "object": "chat.completion", "created": 0, "model": "mock",
                    "choices": [{"index": 0, "message": message, "finish_reason": finish}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    ModelConfig {
        base_url,
        model: "mock".into(),
        api_key: "test-key".into(),
    }
}

struct Server {
    base: String,
    http: reqwest::Client,
    model: Model,
}

impl Server {
    async fn start() -> Arc<Self> {
        let user = |id: &str, name: &str| UserIdentity {
            id: id.to_owned(),
            actor: name.to_owned(),
        };
        let auth = Arc::new(FakeAuth(HashMap::from([
            (ALICE.to_owned(), user("alice", "Alice")),
            (BOB.to_owned(), user("bob", "Bob")),
            (CAROL.to_owned(), user("carol", "Carol")),
        ])));
        let model = Model::default();
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model: Some(mock_model(model.clone()).await),
            limits: Limits {
                claim_timeout: Duration::from_secs(5),
                run_timeout: Duration::from_secs(5),
                agent_timeout: Duration::from_secs(30),
                ..Limits::default()
            },
            org_admins: vec!["carol".to_owned()],
        };
        let state = AppState::new(config, Db::open_in_memory().unwrap(), auth)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        metro_server::task_wakes::resume(state.clone())
            .await
            .unwrap();
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        Arc::new(Self {
            base,
            http: reqwest::Client::new(),
            model,
        })
    }

    async fn send(
        &self,
        method: reqwest::Method,
        token: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let r = req.send().await.unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn get(&self, token: &str, path: &str) -> (StatusCode, Value) {
        self.send(reqwest::Method::GET, token, path, None).await
    }

    async fn post(&self, token: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(reqwest::Method::POST, token, path, Some(body))
            .await
    }

    async fn patch(&self, token: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(reqwest::Method::PATCH, token, path, Some(body))
            .await
    }

    async fn register(&self, token: &str, visibility: &str) -> (String, String) {
        let (status, body) = self
            .post(
                token,
                "/v1/runners",
                json!({"name": "Runner", "visibility": visibility}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        (
            body["runner"]["id"].as_str().unwrap().to_owned(),
            body["token"].as_str().unwrap().to_owned(),
        )
    }

    /// One claim as a runner makes it: its features and, when given, its
    /// sandbox (`docker` or `none`).
    async fn claim_once(
        &self,
        runner: &str,
        features: &[&str],
        sandbox: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut presence = json!({"features": features});
        if let Some(s) = sandbox {
            presence["platform"] = json!({"os": "linux", "shell": "sh", "sandbox": s});
        }
        let r = self
            .http
            .post(format!("{}/v1/runner/claim", self.base))
            .bearer_auth(runner)
            .header(PROTOCOL, "2")
            .json(&json!({"runner": presence}))
            .send()
            .await
            .unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn claim(&self, runner: &str, features: &[&str], sandbox: Option<&str>) -> Value {
        for _ in 0..400 {
            match self.claim_once(runner, features, sandbox).await {
                (StatusCode::OK, job) => return job,
                (StatusCode::NO_CONTENT, _) => tokio::time::sleep(Duration::from_millis(20)).await,
                (other, body) => panic!("claim returned {other}: {body}"),
            }
        }
        panic!("no job to claim");
    }

    async fn answer(&self, runner: &str, job: &Value, ok: bool, output: &str) {
        let id = job["id"].as_str().unwrap();
        let r = self
            .http
            .post(format!("{}/v1/runner/jobs/{id}/result", self.base))
            .bearer_auth(runner)
            .header(PROTOCOL, "2")
            .json(&json!({"ok": ok, "output": output}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    /// Attach `runner` to `user`'s Chat, say what the runner is (`features`,
    /// `sandbox`) and choose `folder` with the runner's answer.
    async fn setup(
        self: &Arc<Self>,
        user: &str,
        runner: &str,
        token: &str,
        features: &[&str],
        sandbox: Option<&str>,
        folder: &str,
    ) {
        let (status, body) = self
            .post(
                user,
                "/v1/chat/runner/attach",
                json!({"runner_id": runner, "assignment_revision": null}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            self.claim_once(token, features, sandbox).await.0,
            StatusCode::NO_CONTENT
        );
        let revision = self.get(user, "/v1/chat/runner").await.1["assignment_revision"].clone();
        let (me, u, f) = (self.clone(), user.to_owned(), folder.to_owned());
        let request = tokio::spawn(async move {
            me.post(
                &u,
                "/v1/chat/runner/folder",
                json!({"folder": f, "assignment_revision": revision}),
            )
            .await
        });
        let job = self.claim(token, features, sandbox).await;
        assert_eq!(job["tool"], "folder.check");
        self.answer(token, &job, true, &json!({"folder": folder}).to_string())
            .await;
        let (status, body) = request.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn events(&self, user: &str) -> Vec<Value> {
        self.get(user, "/v1/chat/events").await.1["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    async fn say(&self, user: &str, text: &str) {
        let (status, body) = self
            .post(user, "/v1/chat/messages", json!({"text": text}))
            .await;
        assert!(status.is_success(), "{body}");
    }

    async fn wait(&self, user: &str, pred: impl Fn(&Value) -> bool) -> Vec<Value> {
        for _ in 0..600 {
            let events = self.events(user).await;
            if events.iter().any(&pred) {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no matching event: {:#?}", self.events(user).await);
    }

    /// The tool names the model was offered in its last request.
    fn offered(&self) -> Vec<String> {
        let seen = self.model.seen.lock().unwrap();
        let last = seen.last().expect("the model was asked");
        let mut names: Vec<String> = last["tools"]
            .as_array()
            .map(|t| {
                t.iter()
                    .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn last_prompt(&self) -> String {
        let seen = self.model.seen.lock().unwrap();
        let last = seen.last().expect("the model was asked");
        last["messages"][0]["content"].to_string()
    }
}

const FEATURES: &[&str] = &["folders_v1", "tasks_v1"];
const WAIVER: &[&str] = &["folders_v1", "tasks_v1", "chat_unsandboxed_shell"];

/// Ask once and wait for the agent's reply to it; returns it.
async fn ask(s: &Server, user: &str, text: &str) -> String {
    let mark = s
        .events(user)
        .await
        .iter()
        .filter_map(|e| e["id"].as_i64())
        .max()
        .unwrap_or(0);
    s.say(user, text).await;
    let events = s
        .wait(user, |e| {
            e["kind"] == "agent" && e["id"].as_i64().is_some_and(|id| id > mark)
        })
        .await;
    events
        .iter()
        .rev()
        .find(|e| e["kind"] == "agent")
        .map(|e| e["text"].as_str().unwrap().to_owned())
        .unwrap()
}

#[tokio::test]
async fn a_personal_runner_gives_the_chat_its_workspace_tools_and_the_person_approves_commands() {
    let s = Server::start().await;
    let (rid, rt) = s.register(ALICE, "personal").await;
    s.setup(ALICE, &rid, &rt, FEATURES, Some("none"), "/home/ann/proj")
        .await;

    // Everything on by default; never workspace.check.
    let reply_task = {
        let (me,) = (s.clone(),);
        tokio::spawn(async move { ask(&me, ALICE, r#"look do:workspace_list:{}"#).await })
    };
    let job = s.claim(&rt, FEATURES, Some("none")).await;
    assert_eq!(job["tool"], "workspace.list");
    assert_eq!(job["scope"], "chat");
    assert!(job["space_id"].as_str().unwrap().starts_with("c-"));
    assert_eq!(job["folder"], "/home/ann/proj");
    s.answer(&rt, &job, true, "src\nREADME.md").await;
    assert!(reply_task.await.unwrap().contains("README.md"));
    let offered = s.offered();
    for t in [
        "workspace_list",
        "workspace_read",
        "workspace_write",
        "workspace_shell",
    ] {
        assert!(offered.contains(&t.to_owned()), "{offered:?}");
    }
    assert!(!offered.contains(&"workspace_check".to_owned()));
    // The calls are in the Chat, as events of its owner alone.
    let events = s.events(ALICE).await;
    assert!(events.iter().any(|e| e["kind"] == "tool_call"));
    assert!(events.iter().any(|e| e["kind"] == "tool_result"));
    assert!(s.events(BOB).await.is_empty());
    // The path of the folder never reaches the model.
    assert!(
        !s.last_prompt().contains("/home/ann"),
        "{}",
        s.last_prompt()
    );

    // A command waits for the Chat's owner. Nobody else can see or decide it:
    // not a person with no such approval, not the organization's admin.
    let me = s.clone();
    let shell =
        tokio::spawn(
            async move { ask(&me, ALICE, r#"run do:workspace_shell:{"command":"ls"}"#).await },
        );
    let events = s.wait(ALICE, |e| e["kind"] == "shell_approval").await;
    let approval: Value = serde_json::from_str(
        events
            .iter()
            .rev()
            .find(|e| e["kind"] == "shell_approval")
            .unwrap()["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let id = approval["approval_id"].as_str().unwrap().to_owned();
    assert_eq!(approval["command"], "ls");
    let path = format!("/v1/chat/shell-approvals/{id}");
    for who in [BOB, CAROL] {
        let (status, _) = s.post(who, &path, json!({"decision": "approve"})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{who}");
    }
    let (status, body) = s.get(ALICE, "/v1/chat/shell-approvals").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["approvals"][0]["can_decide"], true);
    assert_eq!(
        s.get(BOB, "/v1/chat/shell-approvals").await.1["approvals"],
        json!([])
    );
    let (status, body) = s.post(ALICE, &path, json!({"decision": "approve"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = s.post(ALICE, &path, json!({"decision": "approve"})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let job = s.claim(&rt, FEATURES, Some("none")).await;
    assert_eq!(job["tool"], "workspace.shell");
    assert_eq!(job["arguments"]["command"], "ls");
    s.answer(&rt, &job, true, "exit: 0\nfine").await;
    assert!(shell.await.unwrap().contains("fine"));
}

#[tokio::test]
async fn the_persons_switches_and_the_runners_off_policy_take_tools_away() {
    let s = Server::start().await;
    let (rid, rt) = s.register(ALICE, "personal").await;
    s.setup(ALICE, &rid, &rt, FEATURES, Some("none"), "/p")
        .await;
    let (status, view) = s
        .patch(
            ALICE,
            "/v1/chat/runner/tools",
            json!({"tools": {"workspace.write": false, "workspace.shell": false}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let write = view["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "workspace.write")
        .unwrap();
    assert_eq!(
        (write["enabled"].clone(), write["available"].clone()),
        (json!(false), json!(false))
    );
    let (status, _) = s
        .patch(
            ALICE,
            "/v1/chat/runner/tools",
            json!({"tools": {"workspace.check": false}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(ask(&s, ALICE, "hello").await, "ok");
    let offered = s.offered();
    assert!(offered.contains(&"workspace_list".to_owned()));
    assert!(
        !offered.contains(&"workspace_write".to_owned()),
        "{offered:?}"
    );
    assert!(
        !offered.contains(&"workspace_shell".to_owned()),
        "{offered:?}"
    );
    // Back on.
    s.patch(
        ALICE,
        "/v1/chat/runner/tools",
        json!({"tools": {"workspace.write": true, "workspace.shell": true}}),
    )
    .await;
    // The runner's policy `off` takes commands away, with the reason.
    let (status, _) = s
        .send(
            reqwest::Method::PUT,
            ALICE,
            &format!("/v1/runners/{rid}/shell-policy"),
            Some(json!({"shell_mode": "off", "approver": "owner"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    ask(&s, ALICE, "again").await;
    assert!(!s.offered().contains(&"workspace_shell".to_owned()));
    let view = s.get(ALICE, "/v1/chat/runner").await.1;
    let withheld = view["workspace"]["withheld"].to_string();
    assert!(withheld.contains("turned off on this runner"), "{withheld}");
}

#[tokio::test]
async fn an_organization_runner_gives_a_chat_commands_only_with_a_sandbox_or_its_operators_waiver()
{
    let s = Server::start().await;
    let (rid, rt) = s.register(CAROL, "organization").await;

    // Without a Docker sandbox: list, read and write stay; commands, tasks
    // and MCP are off, with the reason in the prompt and in GET.
    s.setup(ALICE, &rid, &rt, FEATURES, Some("none"), "/srv/alice")
        .await;
    ask(&s, ALICE, "hello").await;
    let offered = s.offered();
    assert_eq!(
        offered
            .iter()
            .filter(|n| n.starts_with("workspace_"))
            .count(),
        3,
        "{offered:?}"
    );
    assert!(!offered.contains(&"workspace_shell".to_owned()));
    let prompt = s.last_prompt();
    assert!(prompt.contains("without a Docker sandbox"), "{prompt}");
    assert!(
        !prompt.contains("workspace_shell"),
        "a withheld tool is not named: {prompt}"
    );
    let view = s.get(ALICE, "/v1/chat/runner").await.1;
    assert_eq!(view["workspace"]["state"], "ready");
    let withheld = view["workspace"]["withheld"].to_string();
    assert!(withheld.contains("chat_unsandboxed_shell"), "{withheld}");
    assert!(withheld.contains("MCP servers need"), "{withheld}");
    let shell_tool = view["workspace"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "workspace.shell")
        .unwrap()
        .clone();
    assert_eq!(shell_tool["available"], false);

    // The operator's waiver, in the runner's own claim, gives commands and
    // tasks back; MCP stays off.
    assert_eq!(
        s.claim_once(&rt, WAIVER, Some("none")).await.0,
        StatusCode::NO_CONTENT
    );
    ask(&s, ALICE, "hello again").await;
    let offered = s.offered();
    assert!(
        offered.contains(&"workspace_shell".to_owned()),
        "{offered:?}"
    );
    assert!(!offered.iter().any(|n| n.contains("mcp")), "{offered:?}");
    let withheld = s.get(ALICE, "/v1/chat/runner").await.1["workspace"]["withheld"].to_string();
    assert!(!withheld.contains("chat_unsandboxed_shell"), "{withheld}");

    // With a sandbox (and no waiver) it is back to nothing withheld for
    // shell, and the prompt says what Docker means for the network.
    assert_eq!(
        s.claim_once(&rt, FEATURES, Some("docker")).await.0,
        StatusCode::NO_CONTENT
    );
    ask(&s, ALICE, "and again").await;
    assert!(s.offered().contains(&"workspace_shell".to_owned()));
    assert!(s.last_prompt().contains("container"), "{}", s.last_prompt());
    assert_eq!(
        s.get(ALICE, "/v1/chat/runner").await.1["workspace"]["sandbox"]["docker"],
        true
    );

    // A runner that never said (no platform in its claim) is not offered
    // commands, and an older one is no different.
    assert_eq!(
        s.claim_once(&rt, FEATURES, None).await.0,
        StatusCode::NO_CONTENT
    );
    ask(&s, ALICE, "once more").await;
    assert!(!s.offered().contains(&"workspace_shell".to_owned()));
    assert!(
        s.last_prompt().contains("hasn't said whether"),
        "{}",
        s.last_prompt()
    );
}

#[tokio::test]
async fn the_sandbox_is_checked_again_when_the_command_is_called() {
    let s = Server::start().await;
    let (rid, rt) = s.register(CAROL, "organization").await;
    s.setup(ALICE, &rid, &rt, FEATURES, Some("docker"), "/srv/alice")
        .await;
    // The run starts while the runner has a sandbox, and the model is slow.
    let me = s.clone();
    let turn = tokio::spawn(async move {
        ask(&me, ALICE, r#"slow: do:workspace_shell:{"command":"ls"}"#).await
    });
    for _ in 0..200 {
        if !s.model.seen.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // The first request had the shell tool.
    assert!(s.offered().contains(&"workspace_shell".to_owned()));
    // The runner now says it has none (the operator changed it and
    // restarted), before the model answers.
    assert_eq!(
        s.claim_once(&rt, FEATURES, Some("none")).await.0,
        StatusCode::NO_CONTENT
    );
    s.model.release.notify_one();
    let reply = turn.await.unwrap();
    assert!(
        reply.contains("workspace.shell is off in this Chat"),
        "{reply}"
    );
    assert!(reply.contains("Docker sandbox"), "{reply}");
    // No approval was asked and no job reached the runner.
    assert!(
        !s.events(ALICE)
            .await
            .iter()
            .any(|e| e["kind"] == "shell_approval")
    );
    assert_eq!(
        s.claim_once(&rt, FEATURES, Some("none")).await.0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn two_peoples_chats_on_one_organization_runner_stay_apart() {
    let s = Server::start().await;
    let (rid, rt) = s.register(CAROL, "organization").await;
    s.setup(ALICE, &rid, &rt, FEATURES, Some("docker"), "/srv/alice")
        .await;
    s.setup(BOB, &rid, &rt, FEATURES, Some("docker"), "/srv/bob")
        .await;
    // Each Chat's job names only its own scope and folder; the runner is told
    // the other folder (to keep them apart), nobody else is.
    let (me, you) = (s.clone(), s.clone());
    let a = tokio::spawn(async move { ask(&me, ALICE, "do:workspace_list:{}").await });
    let b = tokio::spawn(async move { ask(&you, BOB, "do:workspace_list:{}").await });
    let mut seen = Vec::new();
    for _ in 0..2 {
        let job = s.claim(&rt, FEATURES, Some("docker")).await;
        s.answer(
            &rt,
            &job,
            true,
            &format!("listing of {}", job["folder"].as_str().unwrap()),
        )
        .await;
        seen.push(job);
    }
    assert_ne!(seen[0]["space_id"], seen[1]["space_id"]);
    for job in &seen {
        let me = job["folder"].as_str().unwrap();
        let other = if me == "/srv/alice" {
            "/srv/bob"
        } else {
            "/srv/alice"
        };
        assert_eq!(job["scope"], "chat");
        assert_eq!(job["others"].as_array().unwrap().len(), 1);
        assert_eq!(job["others"][0]["folder"], other);
    }
    let (ra, rb) = (a.await.unwrap(), b.await.unwrap());
    assert!(
        ra.contains("/srv/alice") && !ra.contains("/srv/bob"),
        "{ra}"
    );
    assert!(
        rb.contains("/srv/bob") && !rb.contains("/srv/alice"),
        "{rb}"
    );

    // A command in Alice's Chat waits for Alice; Bob and the admin don't
    // have it.
    let me = s.clone();
    let shell =
        tokio::spawn(
            async move { ask(&me, ALICE, r#"do:workspace_shell:{"command":"id"}"#).await },
        );
    let events = s.wait(ALICE, |e| e["kind"] == "shell_approval").await;
    let approval: Value = serde_json::from_str(
        events
            .iter()
            .rev()
            .find(|e| e["kind"] == "shell_approval")
            .unwrap()["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let path = format!(
        "/v1/chat/shell-approvals/{}",
        approval["approval_id"].as_str().unwrap()
    );
    // Even with the runner set to let members approve, nobody but the owner.
    s.send(
        reqwest::Method::PUT,
        CAROL,
        &format!("/v1/runners/{rid}/shell-policy"),
        Some(json!({"shell_mode": "approve", "approver": "members"})),
    )
    .await;
    for who in [BOB, CAROL] {
        assert_eq!(
            s.post(who, &path, json!({"decision": "approve"})).await.0,
            StatusCode::NOT_FOUND
        );
    }
    assert!(
        !s.events(BOB)
            .await
            .iter()
            .any(|e| e["kind"] == "shell_approval")
    );
    assert_eq!(
        s.post(ALICE, &path, json!({"decision": "deny"})).await.0,
        StatusCode::OK
    );
    assert!(shell.await.unwrap().contains("denied"), "denied");
}

const INSTANCE: &str = "ri-00000000000000aa";

impl Server {
    async fn report(&self, token: &str, body: Value) -> Value {
        let r = self
            .http
            .post(format!("{}/v1/runner/tasks", self.base))
            .bearer_auth(token)
            .header(PROTOCOL, "2")
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = r.status();
        let body: Value = r.json().await.unwrap_or(Value::Null);
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[tokio::test]
async fn a_task_started_in_chat_comes_back_to_that_conversation_as_a_turn_of_its_own() {
    let s = Server::start().await;
    let (rid, rt) = s.register(ALICE, "personal").await;
    let features = &["folders_v1", "tasks_v1"];
    s.setup(ALICE, &rid, &rt, features, Some("none"), "/home/ann/proj")
        .await;
    s.report(&rt, json!({"instance": INSTANCE, "gen": 0, "tasks": []}))
        .await;

    // The task tools are offered (switch on, tasks_v1, policy not off), and
    // starting one needs the owner's approval like a command.
    let me = s.clone();
    let turn = tokio::spawn(async move {
        ask(
            &me,
            ALICE,
            r#"start do:workspace_task_start:{"command":"npm run dev","label":"dev server"}"#,
        )
        .await
    });
    let events = s.wait(ALICE, |e| e["kind"] == "shell_approval").await;
    let approval: Value = serde_json::from_str(
        events
            .iter()
            .find(|e| e["kind"] == "shell_approval")
            .unwrap()["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(approval["background"], true);
    assert_eq!(approval["command"], "npm run dev");
    let offered = s.offered();
    for t in [
        "workspace_task_start",
        "workspace_task_list",
        "workspace_task_output",
        "workspace_task_stop",
    ] {
        assert!(offered.contains(&t.to_owned()), "{offered:?}");
    }
    assert!(
        s.last_prompt().contains("task_ended"),
        "{}",
        s.last_prompt()
    );
    let path = format!(
        "/v1/chat/shell-approvals/{}",
        approval["approval_id"].as_str().unwrap()
    );
    assert_eq!(
        s.post(BOB, &path, json!({"decision": "approve"})).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        s.post(ALICE, &path, json!({"decision": "approve"})).await.0,
        StatusCode::OK
    );
    let job = s.claim(&rt, features, Some("none")).await;
    assert_eq!(job["tool"], "workspace.task_start");
    assert_eq!(job["scope"], "chat");
    assert_eq!(job["folder"], "/home/ann/proj");
    let tid = job["arguments"]["task_id"].as_str().unwrap().to_owned();
    let sid = job["space_id"].as_str().unwrap().to_owned();
    let running = |bytes: i64| {
        json!({"instance": INSTANCE, "gen": 1, "tasks": [{"id": tid, "space_id": sid,
               "state": "running", "started_at": 1_764_633_600_000i64, "output_bytes": bytes}]})
    };
    s.report(&rt, running(0)).await;
    s.answer(
        &rt,
        &job,
        true,
        &json!({"task_id": tid, "instance": INSTANCE, "gen": 1, "state": "running",
                "tail": "ready", "output_bytes": 5})
        .to_string(),
    )
    .await;
    let reply = turn.await.unwrap();
    assert!(
        reply.contains(&format!("Started background task {tid}")),
        "{reply}"
    );

    // It is listed for its owner alone, and only its owner can stop it.
    let (status, list) = s.get(ALICE, "/v1/chat/tasks").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["tasks"][0]["id"], tid.as_str());
    assert_eq!(list["tasks"][0]["room_name"], "Chat");
    assert_eq!(list["tasks"][0]["agent"]["name"], "Metro");
    assert_eq!(s.get(BOB, "/v1/chat/tasks").await.1["tasks"], json!([]));
    let (status, _) = s
        .post(BOB, &format!("/v1/chat/tasks/{tid}/stop"), json!({}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // It fails. The end is an event in the Chat and wakes the agent in a
    // turn of its own, as the person, with the end as its trigger.
    let before = s.model.seen.lock().unwrap().len();
    s.report(
        &rt,
        json!({"instance": INSTANCE, "gen": 1, "tasks": [{"id": tid, "space_id": sid,
               "state": "ended", "started_at": 1_764_633_600_000i64, "output_bytes": 9,
               "tail": "boom", "ended": {"how": "exited", "code": 1},
               "ended_at": 1_764_633_700_000i64}]}),
    )
    .await;
    let events = s.wait(ALICE, |e| e["kind"] == "task_ended").await;
    let end = events.iter().find(|e| e["kind"] == "task_ended").unwrap();
    let payload: Value = serde_json::from_str(end["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["task_id"], tid.as_str());
    assert_eq!(payload["exit_code"], 1, "{payload}");
    assert_eq!(payload["wake"], "run");
    // Nobody else sees it.
    assert!(
        !s.events(BOB)
            .await
            .iter()
            .any(|e| e["kind"] == "task_ended")
    );
    let end_id = end["id"].as_i64().unwrap();
    s.wait(ALICE, |e| {
        e["kind"] == "agent" && e["id"].as_i64().is_some_and(|i| i > end_id)
    })
    .await;
    let seen = s.model.seen.lock().unwrap().clone();
    assert!(seen.len() > before, "the agent was woken");
    let wake = seen[before..]
        .iter()
        .find(|r| r.to_string().contains("task_ended"))
        .unwrap();
    let prompt = wake["messages"][0]["content"].to_string();
    assert!(
        prompt.contains("started this turn because a background task ended"),
        "{prompt}"
    );
    assert!(
        prompt.contains("Alice"),
        "it acts for the Chat's owner: {prompt}"
    );
    let user = wake["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .to_string();
    assert!(user.contains(&tid) && user.contains("boom"), "{user}");
    let (_, list) = s.get(ALICE, "/v1/chat/tasks?state=ended").await;
    assert_eq!(list["tasks"][0]["state"], "exited");
}

#[tokio::test]
async fn the_chat_owner_browses_reads_and_saves_files_in_the_chosen_folder_and_nobody_else_can() {
    let s = Server::start().await;
    // Nobody has a runner yet: Bob has nothing to browse.
    let (status, body) = s.get(BOB, "/v1/chat/files").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "runner_not_configured", "{body}");

    let (rid, rt) = s.register(ALICE, "personal").await;
    s.setup(ALICE, &rid, &rt, FEATURES, Some("none"), "/home/ann/proj")
        .await;
    // Someone else's Chat has its own (no) runner: still nothing for Bob.
    assert_eq!(
        s.get(BOB, "/v1/chat/files?path=.").await.0,
        StatusCode::CONFLICT
    );

    // A listing, as a job on the Chat's runner, in the chosen folder.
    let me = s.clone();
    let list = tokio::spawn(async move { me.get(ALICE, "/v1/chat/files?path=src").await });
    let job = s.claim(&rt, FEATURES, Some("none")).await;
    assert_eq!(job["tool"], "workspace.list");
    assert_eq!(job["scope"], "chat");
    assert_eq!(job["folder"], "/home/ann/proj");
    s.answer(
        &rt,
        &job,
        true,
        &json!({"path": "src", "entries": [{"name": "a.rs", "type": "file", "size": 3}], "truncated": false})
            .to_string(),
    )
    .await;
    let (status, listing) = list.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{listing}");
    assert_eq!(listing["entries"][0]["name"], "a.rs");

    // A file, with the hash a checked save needs.
    let me = s.clone();
    let read =
        tokio::spawn(async move { me.get(ALICE, "/v1/chat/files/content?path=src/a.rs").await });
    let job = s.claim(&rt, FEATURES, Some("none")).await;
    assert_eq!(job["tool"], "workspace.read");
    s.answer(&rt, &job, true, "fn a() {}\n").await;
    let (status, file) = read.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{file}");
    assert_eq!(file["editable"], true);
    let sha = file["sha256"].as_str().unwrap().to_owned();

    assert_eq!(
        s.get(ALICE, "/v1/chat/runner").await.1["files_check"],
        false
    );
    // A checked save needs a runner that can check; this one can't yet.
    let body = json!({"path": "src/a.rs", "content": "fn b() {}\n", "expected_sha256": sha});
    let (status, refused) = s
        .send(
            reqwest::Method::PUT,
            ALICE,
            "/v1/chat/files/content",
            Some(body.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "conflict_check_unsupported", "{refused}");
    // Once it says it can, the same save goes through as a job.
    let features = &["folders_v1", "tasks_v1", "files_v1"];
    assert_eq!(
        s.claim_once(&rt, features, Some("none")).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(s.get(ALICE, "/v1/chat/runner").await.1["files_check"], true);
    let me = s.clone();
    let save = tokio::spawn(async move {
        me.send(
            reqwest::Method::PUT,
            ALICE,
            "/v1/chat/files/content",
            Some(body),
        )
        .await
    });
    let job = s.claim(&rt, features, Some("none")).await;
    assert_eq!(job["tool"], "workspace.write");
    assert_eq!(job["arguments"]["expected_sha256"], sha.as_str());
    assert_eq!(job["folder"], "/home/ann/proj");
    s.answer(&rt, &job, true, "ok").await;
    let (status, saved) = save.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{saved}");

    // The runner's switches for the agent don't take the owner's own files
    // away, and detaching does.
    let revision = s.get(ALICE, "/v1/chat/runner").await.1["assignment_revision"].clone();
    let (status, body) = s
        .post(
            ALICE,
            "/v1/chat/runner/detach",
            json!({"assignment_revision": revision}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(s.get(ALICE, "/v1/chat/files").await.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_command_approved_under_docker_is_refused_when_the_runner_restarted_without_it() {
    let s = Server::start().await;
    let (rid, rt) = s.register(CAROL, "organization").await;
    s.setup(ALICE, &rid, &rt, FEATURES, Some("docker"), "/srv/alice")
        .await;
    let me = s.clone();
    let turn =
        tokio::spawn(
            async move { ask(&me, ALICE, r#"do:workspace_shell:{"command":"ls"}"#).await },
        );
    let events = s.wait(ALICE, |e| e["kind"] == "shell_approval").await;
    let approval: Value = serde_json::from_str(
        events
            .iter()
            .find(|e| e["kind"] == "shell_approval")
            .unwrap()["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    // The runner is still the one that had a sandbox when Alice approves:
    // the call is allowed and queued for it.
    let path = format!(
        "/v1/chat/shell-approvals/{}",
        approval["approval_id"].as_str().unwrap()
    );
    assert_eq!(
        s.post(ALICE, &path, json!({"decision": "approve"})).await.0,
        StatusCode::OK
    );
    // The job is queued and nobody has claimed it. The runner now restarts
    // without Docker and its first claim is the one that would take the job.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        s.claim_once(&rt, FEATURES, Some("none")).await.0,
        StatusCode::NO_CONTENT,
        "nothing is handed to a runner without the sandbox"
    );
    let reply = turn.await.unwrap();
    assert!(reply.contains("refused at claim"), "{reply}");
    assert!(reply.contains("Docker sandbox"), "{reply}");
    // And a later claim, with or without the waiver, finds nothing left to run.
    assert_eq!(
        s.claim_once(&rt, WAIVER, Some("none")).await.0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn a_chat_gets_its_tools_at_once_in_the_default_folder_without_choosing_one() {
    let s = Server::start().await;
    let (rid, rt) = s.register(ALICE, "personal").await;
    let (status, body) = s
        .post(
            ALICE,
            "/v1/chat/runner/attach",
            json!({"runner_id": rid, "assignment_revision": null}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        s.claim_once(&rt, FEATURES, Some("none")).await.0,
        StatusCode::NO_CONTENT
    );
    // No folder chosen, nothing about one in the way.
    let view = s.get(ALICE, "/v1/chat/runner").await.1;
    assert_eq!(view["folder"], json!({"custom": false}));
    assert_eq!(view["workspace"]["state"], "ready", "{view}");
    let me = s.clone();
    let turn = tokio::spawn(async move { ask(&me, ALICE, "do:workspace_list:{}").await });
    let job = s.claim(&rt, FEATURES, Some("none")).await;
    assert_eq!(job["tool"], "workspace.list");
    assert_eq!(job["scope"], "chat");
    assert!(job["folder"].is_null(), "{job}");
    s.answer(
        &rt,
        &job,
        true,
        "{\"path\":\".\",\"entries\":[],\"truncated\":false}",
    )
    .await;
    turn.await.unwrap();
    let offered = s.offered();
    for t in [
        "workspace_list",
        "workspace_read",
        "workspace_write",
        "workspace_shell",
    ] {
        assert!(offered.contains(&t.to_owned()), "{offered:?}");
    }
    assert!(
        !s.last_prompt().contains("needs a folder"),
        "{}",
        s.last_prompt()
    );
}
