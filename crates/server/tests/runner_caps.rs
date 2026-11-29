//! Runner MCP servers and skills over real HTTP: the runner's report, the
//! Space owner's toggles (members read, outsiders 404, non-owners 403), the
//! built-in runner's one-Space rule for MCP, and what an agent run offers
//! and sends to the runner.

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

const ALICE: &str = "alice-token";
const BOB: &str = "bob-token";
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

fn auth() -> Arc<FakeAuth> {
    let user = |id: &str, actor: &str| UserIdentity {
        id: id.to_owned(),
        actor: actor.to_owned(),
    };
    Arc::new(FakeAuth(HashMap::from([
        (ALICE.to_owned(), user("alice", "Alice")),
        (BOB.to_owned(), user("bob", "Bob")),
        (CAROL.to_owned(), user("carol", "Carol")),
    ])))
}

struct Server {
    base: String,
    http: reqwest::Client,
}

impl Server {
    async fn start(model: Option<ModelConfig>) -> Self {
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model,
            limits: Limits {
                claim_timeout: Duration::from_secs(5),
                run_timeout: Duration::from_secs(5),
                agent_timeout: Duration::from_secs(30),
                ..Limits::default()
            },
            org_admins: Vec::new(),
        };
        let state = AppState::new(config, Db::open_in_memory().unwrap(), auth())
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        Self {
            base,
            http: reqwest::Client::new(),
        }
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
            .bearer_auth(token)
            .header(PROTOCOL, "2");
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

    async fn space(&self, token: &str, name: &str) -> String {
        let (status, space) = self.post(token, "/v1/spaces", json!({"name": name})).await;
        assert_eq!(status, StatusCode::CREATED, "{space}");
        space["id"].as_str().unwrap().to_owned()
    }

    async fn add(&self, owner: &str, space: &str, user: &str) {
        let (status, body) = self
            .post(
                owner,
                &format!("/v1/spaces/{space}/members"),
                json!({"user_id": user}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    async fn dedicated(&self, owner: &str, space: &str) -> String {
        let (status, body) = self
            .post(
                owner,
                &format!("/v1/spaces/{space}/runner-token"),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["token"].as_str().unwrap().to_owned()
    }

    async fn caps(&self, token: &str, space: &str) -> (StatusCode, Value) {
        self.get(token, &format!("/v1/spaces/{space}/capabilities"))
            .await
    }

    async fn report(&self, runner: &str, report: Value) -> StatusCode {
        self.post(runner, "/v1/runner/capabilities", report).await.0
    }

    async fn claim(&self, runner: &str) -> Value {
        for _ in 0..400 {
            let (status, body) = self.post(runner, "/v1/runner/claim", json!({})).await;
            match status {
                StatusCode::OK => return body,
                StatusCode::NO_CONTENT => tokio::time::sleep(Duration::from_millis(20)).await,
                other => panic!("claim returned {other}: {body}"),
            }
        }
        panic!("no job to claim");
    }
}

fn sample_report() -> Value {
    json!({
        "mcp_servers": [
            {"name": "github", "status": "ok", "tool_count": 2, "tools": ["search", "issue"]},
            {"name": "notes", "status": "configured"},
            {"name": "sandboxed", "status": "disabled", "reason": "sandbox_required"}
        ],
        "skills": [
            {"name": "pdf-forms", "description": "Fill PDF forms."},
            {"name": "release", "description": "Cut a release."}
        ],
        "skill_issues": ["drafts: front matter has no description"]
    })
}

#[tokio::test]
async fn reports_toggles_and_access_rules() {
    let s = Server::start(None).await;
    let a = s.space(ALICE, "Caps").await;
    s.add(ALICE, &a, "bob").await;
    let path = format!("/v1/spaces/{a}/capabilities");

    // No runner yet.
    let (status, v) = s.caps(BOB, &a).await;
    assert_eq!(status, StatusCode::OK);
    assert!(v["runner"].is_null() && v["reported_at"].is_null());
    assert_eq!(v["mcp"]["available"], false);
    assert_eq!(v["can_manage"], false);

    let token = s.dedicated(ALICE, &a).await;
    // Bounded and validated; unknown fields are refused.
    for bad in [
        json!({"mcp_servers": [{"name": "Bad", "status": "ok"}]}),
        json!({"mcp_servers": [{"name": "a", "status": "ok", "argv": ["x"]}]}),
        json!({"skills": [{"name": "a", "description": ""}]}),
        json!([]),
    ] {
        assert_eq!(
            s.report(&token, bad.clone()).await,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    let huge = json!({"skill_issues": ["x".repeat(300 * 1024)]});
    assert_eq!(s.report(&token, huge).await, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        s.report("metro_rt_nope", sample_report()).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(s.report(&token, sample_report()).await, StatusCode::OK);

    let (_, v) = s.caps(BOB, &a).await;
    assert_eq!(v["runner"]["kind"], "dedicated");
    assert!(v["reported_at"].is_string());
    assert_eq!(v["mcp"], json!({"available": true, "reason": null}));
    assert_eq!(v["mcp_servers"][0]["name"], "github");
    assert_eq!(v["mcp_servers"][0]["enabled"], true);
    assert_eq!(v["mcp_servers"][0]["tools"], json!(["search", "issue"]));
    assert_eq!(v["mcp_servers"][2]["status"], "disabled");
    assert_eq!(
        v["skills"][1],
        json!({"name": "release", "description": "Cut a release.", "enabled": true})
    );
    assert_eq!(
        v["skill_issues"][0],
        "drafts: front matter has no description"
    );

    // Only the owner toggles; outsiders don't learn the Space exists.
    let off = json!({"mcp_servers": {"notes": false}, "skills": {"release": false}});
    assert_eq!(
        s.patch(BOB, &path, off.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        s.patch(CAROL, &path, off.clone()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(s.caps(CAROL, &a).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        s.caps(CAROL, "s-0000000000000000").await.0,
        StatusCode::NOT_FOUND
    );
    for bad in [
        json!({"mcp_servers": {"Notes": false}}),
        json!({"skills": {"a--b": false}}),
        json!({"other": {}}),
        json!({"skills": {"a": "no"}}),
    ] {
        assert!(
            s.patch(ALICE, &path, bad.clone()).await.0.is_client_error(),
            "{bad}"
        );
    }
    let (status, v) = s.patch(ALICE, &path, off).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["can_manage"], true);
    assert_eq!(v["mcp_servers"][1]["enabled"], false);
    assert_eq!(v["skills"][1]["enabled"], false);
    let (_, v) = s.caps(BOB, &a).await;
    assert_eq!(v["skills"][1]["enabled"], false);
    let (_, v) = s
        .patch(ALICE, &path, json!({"skills": {"release": true}}))
        .await;
    assert_eq!(v["skills"][1]["enabled"], true);

    // A new dedicated token: the old report no longer describes the runner,
    // the owner's toggles stay.
    let token2 = s.dedicated(ALICE, &a).await;
    let (_, v) = s.caps(BOB, &a).await;
    assert!(v["reported_at"].is_null() && v["mcp_servers"] == json!([]));
    assert_eq!(s.report(&token2, sample_report()).await, StatusCode::OK);
    let (_, v) = s.caps(BOB, &a).await;
    assert_eq!(v["mcp_servers"][1]["enabled"], false);
}

/// A report's reasons are Metro's fixed categories: free text from an older
/// or modified runner (which could hold an MCP server's output about one
/// Space) is never shown in another Space the runner serves.
#[tokio::test]
async fn reasons_from_runners_are_fixed_categories() {
    let s = Server::start(None).await;
    let a = s.space(ALICE, "Reasons").await;
    let token = s.dedicated(ALICE, &a).await;
    let marker = "secret-plan-MARKER.md";
    let report = json!({
        "mcp_servers": [
            {"name": "a", "status": "error", "reason": format!("MCP tools/call failed: [-1] {marker}")},
            {"name": "b", "status": "disabled", "reason": marker},
            {"name": "c", "status": "error", "reason": "timed_out"},
            {"name": "d", "status": "ok", "reason": marker}
        ],
        "config_error": "the runner config file can't be used: mcp_servers.x: bad name"
    });
    assert_eq!(s.report(&token, report).await, StatusCode::OK);
    let (_, v) = s.caps(ALICE, &a).await;
    assert!(!v.to_string().contains("MARKER"), "{v}");
    let reasons: Vec<&Value> = v["mcp_servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["reason"])
        .collect();
    assert_eq!(
        reasons,
        [
            &json!("failed"),
            &json!("disabled"),
            &json!("timed_out"),
            &Value::Null
        ]
    );
    // Why the owner sees nothing configured.
    assert_eq!(
        v["config_error"],
        "the runner config file can't be used: mcp_servers.x: bad name"
    );
}

#[tokio::test]
async fn the_built_in_runner_runs_mcp_only_for_one_space() {
    let s = Server::start(None).await;
    let a = s.space(ALICE, "One").await;
    let b = s.space(ALICE, "Two").await;
    let (status, body) = s
        .post(
            ALICE,
            "/v1/runners",
            json!({"name": "This computer", "visibility": "personal", "built_in": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (rid, token) = (
        body["runner"]["id"].as_str().unwrap().to_owned(),
        body["token"].as_str().unwrap().to_owned(),
    );
    for sid in [&a, &b] {
        let (status, body) = s
            .post(
                ALICE,
                &format!("/v1/spaces/{sid}/runner/attach-if-empty"),
                json!({"runner_id": rid}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    assert_eq!(s.report(&token, sample_report()).await, StatusCode::OK);
    let (_, v) = s.caps(ALICE, &a).await;
    assert_eq!(v["runner"]["built_in"], true);
    assert_eq!(v["mcp"]["available"], false);
    assert!(
        v["mcp"]["reason"]
            .as_str()
            .unwrap()
            .contains("exactly one Space")
    );
    // Skills work on every runner.
    assert_eq!(v["skills"].as_array().unwrap().len(), 2);
    let (status, _) = s
        .send(
            reqwest::Method::DELETE,
            ALICE,
            &format!("/v1/spaces/{b}/runner"),
            None,
        )
        .await;
    assert!(status.is_success());
    let (_, v) = s.caps(ALICE, &a).await;
    assert_eq!(v["mcp"]["available"], true);
}

// ---- an agent run ----

enum Reply {
    Text(String),
    Tool(&'static str, Value),
}

struct MockModel {
    config: ModelConfig,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl MockModel {
    async fn start(script: impl Fn(&Value, usize) -> Reply + Send + Sync + 'static) -> Self {
        let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
        let seen = requests.clone();
        let script = Arc::new(script);
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                let (seen, script) = (seen.clone(), script.clone());
                async move {
                    let n = {
                        let mut g = seen.lock().unwrap();
                        g.push(body.clone());
                        g.len()
                    };
                    let (message, finish) = match script(&body, n) {
                        Reply::Text(text) => (json!({"role": "assistant", "content": text}), "stop"),
                        Reply::Tool(name, args) => (
                            json!({"role": "assistant", "content": null, "tool_calls": [{
                                "id": format!("call_{n}"),
                                "type": "function",
                                "function": {"name": name, "arguments": args.to_string()}
                            }]}),
                            "tool_calls",
                        ),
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
        Self {
            config: ModelConfig {
                base_url,
                model: "mock".into(),
                api_key: "test-key".into(),
            },
            requests,
        }
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

fn tool<'a>(request: &'a Value, name: &str) -> Option<&'a Value> {
    request["tools"]
        .as_array()?
        .iter()
        .find(|t| t["function"]["name"] == name)
}

fn last_tool_reply(request: &Value) -> String {
    let messages = request["messages"].as_array().unwrap();
    let reply = messages.iter().rev().find(|m| m["role"] == "tool").unwrap();
    match &reply["content"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[tokio::test]
async fn runs_offer_enabled_servers_and_skills_and_name_the_server() {
    // 1: a turned-off server (refused before any job), 2: an enabled one,
    // 3: a skill, 4: done.
    let model = MockModel::start(|_, n| match n {
        1 => Reply::Tool(
            "workspace_mcp",
            json!({"server": "notes", "name": "x", "arguments": {}}),
        ),
        2 => Reply::Tool(
            "workspace_mcp",
            json!({"server": "github", "name": "search", "arguments": {"q": "x"}}),
        ),
        3 => Reply::Tool("skill_read", json!({"name": "pdf-forms"})),
        _ => Reply::Text("done".into()),
    })
    .await;
    let s = Server::start(Some(model.config.clone())).await;
    let a = s.space(ALICE, "Run").await;
    let token = s.dedicated(ALICE, &a).await;
    assert_eq!(s.report(&token, sample_report()).await, StatusCode::OK);
    let (status, _) = s
        .patch(
            ALICE,
            &format!("/v1/spaces/{a}/capabilities"),
            json!({"mcp_servers": {"notes": false}, "skills": {"release": false}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = s
        .post(
            ALICE,
            &format!("/v1/spaces/{a}/rooms/lobby/messages"),
            json!({"text": "go", "invoke_agent": true}),
        )
        .await;
    assert!(status.is_success(), "{body}");

    let job = s.claim(&token).await;
    assert_eq!(job["tool"], "workspace.mcp");
    assert_eq!(
        job["arguments"],
        json!({"server": "github", "name": "search", "arguments": {"q": "x"}})
    );
    s.post(
        &token,
        &format!("/v1/runner/jobs/{}/result", job["id"].as_str().unwrap()),
        json!({"ok": true, "output": "found"}),
    )
    .await;
    let job = s.claim(&token).await;
    assert_eq!(job["tool"], "skill.read");
    assert_eq!(job["arguments"], json!({"name": "pdf-forms"}));
    s.post(
        &token,
        &format!("/v1/runner/jobs/{}/result", job["id"].as_str().unwrap()),
        json!({"ok": true, "output": "# PDF"}),
    )
    .await;
    for _ in 0..200 {
        if model.requests().len() >= 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let reqs = model.requests();
    assert!(reqs.len() >= 4, "{}", reqs.len());
    let first = &reqs[0];
    // One enabled, usable server: it needs no name, and the prompt's tools
    // segment names it once.
    let mcp = tool(first, "workspace_mcp").expect("workspace_mcp offered");
    let params = &mcp["function"]["parameters"];
    assert!(params["properties"].get("server").is_none(), "{params}");
    let system = first["messages"][0]["content"].to_string();
    assert_eq!(
        system.matches("MCP server \\\"github\\\"").count(),
        1,
        "{system}"
    );
    let skill = tool(first, "skill_read").expect("skill_read offered");
    assert_eq!(
        skill["function"]["parameters"]["properties"]["name"]["enum"],
        json!(["pdf-forms"])
    );
    let system = first["messages"].to_string();
    assert!(system.contains("- pdf-forms: Fill PDF forms."), "{system}");
    assert!(
        !system.contains("Cut a release"),
        "a turned-off skill is never listed"
    );
    // The turned-off server was refused without reaching the runner.
    assert!(
        last_tool_reply(&reqs[1]).contains("not enabled"),
        "{}",
        last_tool_reply(&reqs[1])
    );
    assert!(last_tool_reply(&reqs[2]).contains("found"));
    assert!(last_tool_reply(&reqs[3]).contains("# PDF"));
}
