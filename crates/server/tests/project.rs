//! Project instructions and project skills (0.7.7) over real HTTP: a fake
//! runner that says `project_v1` answers `project.context` and
//! `skill.read`; a scripted model shows what each run was told.
//!
//! Covered: the capabilities view and the owner's switches (members read,
//! non-owners 403, outsiders and unknown ids 404), the composer's skill
//! list, one cached fetch shared by views and runs, the prompt segment and
//! project skills in runs, an offline or older runner (a one-line note, no
//! wait), skill invocation (409 `skill_unavailable`, the generic agent, a
//! named agent, never people-only, the SKILL.md block in the turn only),
//! personal Chat, and DMs refusing `skill`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
const MARKER: &str = "PROJECT-RULE-7f3a: run make check first";
/// What a runner says when it can't read a skill: OS text, never shown.
const RAW_FAILURE: &str = "skill.read flaky/SKILL.md: I/O error: Permission denied (os error 13)";
const SKILL_BODY: &str = "# Review\nCheck the diff line by line. SKILL-BODY-91c2";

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

// ---- a scripted model ----

struct MockModel {
    config: ModelConfig,
    requests: Arc<Mutex<Vec<Value>>>,
    gate: Arc<tokio::sync::Semaphore>,
}

impl MockModel {
    async fn start() -> Self {
        let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let (seen, g) = (requests.clone(), gate.clone());
        // A request whose last message is a person's text containing
        // `[tool]` waits for the gate, then reacts (so the run makes a second
        // call, where steering lands); anything else answers `done`.
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                let (seen, g) = (seen.clone(), g.clone());
                async move {
                    seen.lock().unwrap().push(body.clone());
                    let last = body["messages"].as_array().unwrap().last().unwrap().clone();
                    let waits = last["role"] == "user" && last["content"].to_string().contains("[tool]");
                    let (message, finish) = if waits {
                        g.acquire().await.unwrap().forget();
                        (json!({"role": "assistant", "content": null, "tool_calls": [{
                            "id": "call_1", "type": "function",
                            "function": {"name": "react_to_message", "arguments": "{\"emoji\":\"👍\"}"}}]}),
                         "tool_calls")
                    } else {
                        (json!({"role": "assistant", "content": "done"}), "stop")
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
            gate,
        }
    }

    fn open(&self) {
        self.gate.add_permits(1);
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    /// Wait for the `n`th request (1-based) and return it.
    async fn nth(&self, n: usize) -> Value {
        for _ in 0..400 {
            if let Some(r) = self.requests().get(n - 1) {
                return r.clone();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no model request {n}");
    }
}

fn system(request: &Value) -> String {
    match &request["messages"][0]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        other => other.to_string(),
    }
}

/// Everything the model got besides the system prompt.
fn turns(request: &Value) -> String {
    let messages = request["messages"].as_array().unwrap();
    serde_json::to_string(&messages[1..]).unwrap()
}

// ---- the server ----

struct Server {
    base: String,
    http: reqwest::Client,
}

impl Server {
    async fn start(model: Option<ModelConfig>) -> Arc<Self> {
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
        Arc::new(Self {
            base,
            http: reqwest::Client::new(),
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

    async fn claim_once(&self, runner: &str, features: &[&str]) -> (StatusCode, Value) {
        let r = self
            .http
            .post(format!("{}/v1/runner/claim", self.base))
            .bearer_auth(runner)
            .header(PROTOCOL, "2")
            .json(&json!({"runner": {"features": features}}))
            .send()
            .await
            .unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn answer(&self, runner: &str, job: &Value, ok: bool, output: &str) {
        let id = job["id"].as_str().unwrap();
        let (status, body) = self
            .post(
                runner,
                &format!("/v1/runner/jobs/{id}/result"),
                json!({"ok": ok, "output": output}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn events(&self, token: &str, space: &str, room: &str) -> Vec<Value> {
        let (status, body) = self
            .get(token, &format!("/v1/spaces/{space}/rooms/{room}/events"))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["events"].as_array().cloned().unwrap_or_default()
    }
}

/// Wait until `done` holds for the room's events.
async fn until(s: &Server, space: &str, room: &str, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    for _ in 0..400 {
        let events = s.events(BOB, space, room).await;
        if done(&events) {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "never: {}",
        serde_json::to_string(&s.events(BOB, space, room).await).unwrap()
    );
}

fn errors(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .filter(|e| e["kind"] == "error")
        .map(|e| e["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}

// ---- a fake runner ----

const PROJECT_FEATURES: &[&str] = &["tasks_v1", "files_v1", "folders_v1", "project_v1"];
const OLD_FEATURES: &[&str] = &["tasks_v1", "files_v1", "folders_v1"];

fn context() -> Value {
    json!({
        "instructions": {"file": "AGENTS.md", "text": MARKER, "bytes": MARKER.len(), "truncated": false},
        "skills": [
            {"name": "review", "description": "Project review."},
            {"name": "deploy", "description": "Deploy the site."},
            {"name": "flaky", "description": "Can't be read."}
        ],
        "skipped": [{"name": "broken", "reason": "invalid_front_matter"}]
    })
}

/// Claims with `features` and answers every job until dropped; remembers
/// each job it got.
struct FakeRunner {
    jobs: Arc<Mutex<Vec<Value>>>,
    claims: Arc<std::sync::atomic::AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl FakeRunner {
    fn start(s: &Arc<Server>, token: &str, features: &'static [&'static str]) -> Self {
        let jobs = Arc::new(Mutex::new(Vec::new()));
        let claims = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (s, token, seen, n) = (s.clone(), token.to_owned(), jobs.clone(), claims.clone());
        let task = tokio::spawn(async move {
            loop {
                let claimed = s.claim_once(&token, features).await;
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                match claimed {
                    (StatusCode::OK, job) => {
                        seen.lock().unwrap().push(job.clone());
                        let tool = job["tool"].as_str().unwrap_or_default().to_owned();
                        if tool == "skill.read" && job["arguments"]["name"] == "flaky" {
                            s.answer(&token, &job, false, RAW_FAILURE).await;
                            continue;
                        }
                        let output = match tool.as_str() {
                            "project.context" => context().to_string(),
                            "skill.read" if job["arguments"]["source"] == "project" => {
                                SKILL_BODY.to_owned()
                            }
                            "skill.read" => "# Runner review".to_owned(),
                            _ => "ok".to_owned(),
                        };
                        s.answer(&token, &job, true, &output).await;
                    }
                    _ => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        });
        Self { jobs, claims, task }
    }

    /// Started: it claimed at least once, so the server has seen it.
    async fn online(self) -> Self {
        for _ in 0..200 {
            if self.claims.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                return self;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the fake runner never claimed");
    }

    fn count(&self, tool: &str) -> usize {
        self.jobs
            .lock()
            .unwrap()
            .iter()
            .filter(|j| j["tool"] == tool)
            .count()
    }

    fn jobs(&self) -> Vec<Value> {
        self.jobs.lock().unwrap().clone()
    }
}

impl Drop for FakeRunner {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A Space with Bob as a member and a dedicated runner that reported one
/// runner skill (`review`, which a project skill shares its name with).
async fn setup(s: &Arc<Server>) -> (String, String) {
    let a = s.space(ALICE, "Project").await;
    s.add(ALICE, &a, "bob").await;
    let token = s.dedicated(ALICE, &a).await;
    let (status, _) = s
        .post(
            &token,
            "/v1/runner/capabilities",
            json!({"skills": [{"name": "review", "description": "Runner review."}]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    (a, token)
}

// ---- tests ----

#[tokio::test]
async fn the_owner_switches_project_context_members_read_and_views_share_one_fetch() {
    let s = Server::start(None).await;
    let (a, token) = setup(&s).await;
    let runner = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;
    let caps = format!("/v1/spaces/{a}/capabilities");

    let (status, v) = s.get(BOB, &caps).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let p = &v["project"];
    assert_eq!(p["available"], true, "{p}");
    assert_eq!(p["instructions_enabled"], true);
    assert_eq!(
        p["instructions"],
        json!({"file": "AGENTS.md", "bytes": MARKER.len(), "truncated": false})
    );
    assert_eq!(
        p["skills"][0],
        json!({"name": "review", "description": "Project review.", "enabled": true})
    );
    assert_eq!(p["skipped"][0]["reason"], "invalid_front_matter");
    assert!(!v.to_string().contains(MARKER), "never the text: {v}");

    // The composer's list, from the same cached fetch.
    let (status, list) = s.get(BOB, &format!("/v1/spaces/{a}/skills")).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list["skills"],
        json!([
            {"name": "review", "description": "Runner review.", "source": "runner", "command": "review"},
            {"name": "review", "description": "Project review.", "source": "project", "command": null},
            {"name": "deploy", "description": "Deploy the site.", "source": "project", "command": "deploy"},
            {"name": "flaky", "description": "Can't be read.", "source": "project", "command": "flaky"}
        ])
    );
    assert_eq!(list["project"], json!({"available": true, "reason": null}));
    assert_eq!(runner.count("project.context"), 1, "one fetch for both");

    // Only the owner switches; outsiders and unknown ids learn nothing.
    let off = json!({"project_instructions": false, "project_skills": {"deploy": false}});
    assert_eq!(
        s.patch(BOB, &caps, off.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        s.patch(CAROL, &caps, off.clone()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(s.get(CAROL, &caps).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        s.get(CAROL, &format!("/v1/spaces/{a}/skills")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        s.get(CAROL, "/v1/spaces/s-0000000000000000/skills").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        s.patch(ALICE, &caps, json!({"project_skills": {"Bad Name": false}}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (status, v) = s.patch(ALICE, &caps, off).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["project"]["instructions_enabled"], false);
    assert_eq!(v["project"]["skills"][1]["enabled"], false);
    let (_, v) = s.get(BOB, &caps).await;
    assert_eq!(v["project"]["instructions_enabled"], false);
    let (_, list) = s.get(BOB, &format!("/v1/spaces/{a}/skills")).await;
    let names: Vec<&str> = list["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["review", "review", "flaky"],
        "a turned-off skill isn't listed"
    );
    assert_eq!(runner.count("project.context"), 1, "still cached");

    // Back on (on is the default: the row goes).
    let (_, v) = s
        .patch(ALICE, &caps, json!({"project_instructions": true}))
        .await;
    assert_eq!(v["project"]["instructions_enabled"], true);
}

#[tokio::test]
async fn runs_get_the_instructions_segment_and_project_skills_unless_switched_off() {
    let model = MockModel::start().await;
    let s = Server::start(Some(model.config.clone())).await;
    let (a, token) = setup(&s).await;
    let runner = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;

    // A view first: the run reuses its fetch.
    assert_eq!(
        s.get(BOB, &format!("/v1/spaces/{a}/skills")).await.0,
        StatusCode::OK
    );
    let (status, body) = s
        .post(
            BOB,
            &format!("/v1/spaces/{a}/rooms/lobby/messages"),
            json!({"text": "hello", "invoke_agent": true}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let first = model.nth(1).await;
    let sys = system(&first);
    assert_eq!(sys.matches(MARKER).count(), 1, "{sys}");
    assert!(sys.contains(
        "Project instructions: the file below comes from this conversation's runner folder."
    ));
    assert!(sys.contains("file=\"AGENTS.md\">"), "{sys}");
    assert!(sys.contains("- review: Project review."), "{sys}");
    assert!(sys.contains("- deploy: Deploy the site."), "{sys}");
    let skill = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "skill_read")
        .expect("skill_read offered");
    assert_eq!(
        skill["function"]["parameters"]["properties"]["source"]["enum"],
        json!(["runner", "project"])
    );
    assert_eq!(runner.count("project.context"), 1, "the run used the cache");

    // Off: no segment and no project skills in the next run.
    let (status, _) = s
        .patch(
            ALICE,
            &format!("/v1/spaces/{a}/capabilities"),
            json!({"project_instructions": false, "project_skills": {"review": false, "deploy": false}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = s
        .post(
            BOB,
            &format!("/v1/spaces/{a}/rooms/lobby/messages"),
            json!({"text": "again", "invoke_agent": true}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let second = model.nth(2).await;
    let sys = system(&second);
    assert!(
        !sys.contains(MARKER) && !sys.contains("Project instructions"),
        "{sys}"
    );
    assert!(!sys.contains("Project review") && !sys.contains("Deploy the site"));
    assert!(
        sys.contains("- review: Runner review."),
        "the runner's own stays"
    );

    // Project text is never stored in the room (so never indexed).
    tokio::time::sleep(Duration::from_millis(200)).await;
    let events = s.events(BOB, &a, "lobby").await;
    assert!(!serde_json::to_string(&events).unwrap().contains(MARKER));
}

#[tokio::test]
async fn an_offline_or_older_runner_costs_one_line_and_no_wait() {
    let model = MockModel::start().await;
    let s = Server::start(Some(model.config.clone())).await;

    // Never claimed: offline.
    let (a, _token) = setup(&s).await;
    let started = Instant::now();
    let (status, body) = s
        .post(
            BOB,
            &format!("/v1/spaces/{a}/rooms/lobby/messages"),
            json!({"text": "hi", "invoke_agent": true}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let sys = system(&model.nth(1).await);
    assert!(started.elapsed() < Duration::from_secs(5), "no 10 s wait");
    assert!(
        sys.contains("are unavailable in this run: its runner is offline."),
        "{sys}"
    );
    let (_, v) = s.get(BOB, &format!("/v1/spaces/{a}/capabilities")).await;
    assert_eq!(v["project"]["available"], false);
    assert_eq!(v["project"]["reason"], "runner_offline");

    // Online but without project_v1: never asked.
    let (b, token) = setup(&s).await;
    let runner = FakeRunner::start(&s, &token, OLD_FEATURES).online().await;
    let started = Instant::now();
    let (status, body) = s
        .post(
            BOB,
            &format!("/v1/spaces/{b}/rooms/lobby/messages"),
            json!({"text": "hi", "invoke_agent": true}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let sys = system(&model.nth(2).await);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(sys.contains("Metro 0.7.7 or later"), "{sys}");
    let (_, list) = s.get(BOB, &format!("/v1/spaces/{b}/skills")).await;
    assert_eq!(list["project"]["reason"], "runner_unsupported");
    assert_eq!(
        list["skills"].as_array().unwrap().len(),
        1,
        "runner skills still"
    );
    assert_eq!(runner.count("project.context"), 0);
    // A project skill can't be invoked there.
    let (status, body) = s
        .post(
            BOB,
            &format!("/v1/spaces/{b}/rooms/lobby/messages"),
            json!({"text": "/deploy", "skill": {"name": "deploy", "source": "project"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "skill_unavailable");
}

#[tokio::test]
async fn an_invoked_skill_asks_the_generic_or_named_agent_with_its_text_in_that_turn_only() {
    let model = MockModel::start().await;
    let s = Server::start(Some(model.config.clone())).await;
    let (a, token) = setup(&s).await;
    let runner = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;
    let (status, body) = s
        .post(
            ALICE,
            &format!("/v1/spaces/{a}/agents"),
            json!({"name": "Coder", "handle": "coder", "description": "Writes code."}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let messages = format!("/v1/spaces/{a}/rooms/lobby/messages");

    // Not enabled (or unknown): 409 and nothing stored.
    let before = s.events(BOB, &a, "lobby").await.len();
    for skill in [
        json!({"name": "nope", "source": "project"}),
        json!({"name": "deploy", "source": "runner"}),
    ] {
        let (status, body) = s
            .post(BOB, &messages, json!({"text": "/x", "skill": skill}))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "skill_unavailable");
    }
    let (status, _) = s
        .post(
            BOB,
            &messages,
            json!({"text": "/x", "skill": {"name": "../x"}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(s.events(BOB, &a, "lobby").await.len(), before);
    // Outsiders still get 404, not the skill check.
    assert_eq!(
        s.post(
            CAROL,
            &messages,
            json!({"text": "/x", "skill": {"name": "nope"}})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // No mention: the generic agent (the default), with the SKILL.md.
    let (status, posted) = s
        .post(
            BOB,
            &messages,
            json!({"text": "/review the login flow", "skill": {"name": "review", "source": "project"}}),
        )
        .await;
    assert!(status.is_success(), "{posted}");
    assert_eq!(
        posted["skill"],
        json!({"name": "review", "source": "project"})
    );
    assert_eq!(posted["text"], "/review the login flow");
    let first = model.nth(1).await;
    assert!(system(&first).contains("(@agent)"), "the default agent");
    let turn = turns(&first);
    assert!(turn.contains("SKILL-BODY-91c2"), "{turn}");
    assert!(turn.contains("<skill-data id="), "{turn}");
    assert!(turn.contains("invoked the project skill /review"), "{turn}");
    let read = runner
        .jobs()
        .into_iter()
        .find(|j| j["tool"] == "skill.read")
        .expect("SKILL.md read from the runner");
    assert_eq!(
        read["arguments"],
        json!({"name": "review", "source": "project"})
    );

    // `@coder`: that agent, and the earlier skill is history by name only.
    let coder = "@coder /review this";
    let (status, body) = s
        .post(
            BOB,
            &messages,
            json!({"text": coder, "skill": {"name": "review"}}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let second = model.nth(2).await;
    assert!(system(&second).contains("(@coder)"), "{}", system(&second));
    let turn = turns(&second);
    assert!(
        turn.contains("# Runner review"),
        "the runner's skill: {turn}"
    );
    assert!(
        turn.contains("\\\"skill\\\":{\\\"name\\\":\\\"review\\\",\\\"source\\\":\\\"project\\\"}"),
        "{turn}"
    );
    assert_eq!(turn.matches("SKILL-BODY-91c2").count(), 0, "not in history");

    // People-only plus a skill is still a request to the generic agent.
    let (status, body) = s
        .post(
            BOB,
            &messages,
            json!({"text": "@alice /deploy", "skill": {"name": "deploy", "source": "project"}}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    assert!(
        body["mentions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == &json!({"kind": "agent"})),
        "{body}"
    );
    let third = model.nth(3).await;
    assert!(system(&third).contains("(@agent)"));
    assert!(turns(&third).contains("SKILL-BODY-91c2"));

    // Never stored, so never indexed: the room has the name, not the text.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let events = serde_json::to_string(&s.events(BOB, &a, "lobby").await).unwrap();
    assert!(!events.contains("SKILL-BODY-91c2") && !events.contains(MARKER));
}

#[tokio::test]
async fn chat_invokes_skills_on_its_own_runner_and_dms_refuse_them() {
    let model = MockModel::start().await;
    let s = Server::start(Some(model.config.clone())).await;

    // No Chat runner: nothing to invoke; a note can't invoke one.
    let (status, body) = s
        .post(
            ALICE,
            "/v1/chat/messages",
            json!({"text": "/deploy", "skill": {"name": "deploy", "source": "project"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "skill_unavailable");
    let (status, _) = s
        .post(
            ALICE,
            "/v1/chat/messages",
            json!({"text": "/deploy", "save_note": true, "skill": {"name": "deploy"}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, list) = s.get(ALICE, "/v1/chat/skills").await;
    assert_eq!(
        list,
        json!({"skills": [], "project": {"available": false, "reason": "no_runner"}})
    );

    // A personal runner attached to the Chat.
    let (status, body) = s
        .post(
            ALICE,
            "/v1/runners",
            json!({"name": "Box", "visibility": "personal"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (rid, token) = (
        body["runner"]["id"].as_str().unwrap().to_owned(),
        body["token"].as_str().unwrap().to_owned(),
    );
    let (status, body) = s
        .post(
            ALICE,
            "/v1/chat/runner/attach",
            json!({"runner_id": rid, "assignment_revision": null}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let runner = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;

    // Bob can't see Alice's Chat skills: his own Chat has none.
    let (_, list) = s.get(BOB, "/v1/chat/skills").await;
    assert_eq!(list["skills"], json!([]));
    let (status, list) = s.get(ALICE, "/v1/chat/skills").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["skills"].as_array().unwrap().len(), 3, "{list}");

    // The Chat owner's switches.
    let (status, v) = s
        .patch(
            ALICE,
            "/v1/chat/runner/capabilities",
            json!({"project_skills": {"review": false}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["project"]["skills"][0]["enabled"], false);
    assert_eq!(v["project"]["instructions_enabled"], true);
    let (status, body) = s
        .post(
            ALICE,
            "/v1/chat/messages",
            json!({"text": "/review", "skill": {"name": "review", "source": "project"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let (status, posted) = s
        .post(
            ALICE,
            "/v1/chat/messages",
            json!({"text": "/deploy now", "skill": {"name": "deploy", "source": "project"}}),
        )
        .await;
    assert!(status.is_success(), "{posted}");
    assert_eq!(posted["skill"]["name"], "deploy");
    let first = model.nth(1).await;
    let sys = system(&first);
    assert!(
        sys.contains(MARKER),
        "Chat runs get the instructions: {sys}"
    );
    assert!(sys.contains("- deploy: Deploy the site.") && !sys.contains("Project review"));
    assert!(turns(&first).contains("SKILL-BODY-91c2"));
    assert!(runner.count("project.context") >= 1);

    // DMs take no skill.
    let (status, dm) = s.post(ALICE, "/v1/dms", json!({"user_id": "bob"})).await;
    assert!(status.is_success(), "{dm}");
    let id = dm["id"].as_str().unwrap();
    let path = format!("/v1/dms/{id}/messages");
    let (status, _) = s
        .post(
            ALICE,
            &path,
            json!({"text": "/deploy", "skill": {"name": "deploy"}}),
        )
        .await;
    assert!(status.is_client_error(), "{status}");
    let (status, body) = s.post(ALICE, &path, json!({"text": "plain"})).await;
    assert!(
        status.is_success(),
        "the same DM takes a plain message: {body}"
    );
}

#[tokio::test]
async fn a_skill_that_cant_be_loaded_fails_the_run_visibly_and_is_never_steered() {
    let model = MockModel::start().await;
    let s = Server::start(Some(model.config.clone())).await;
    let (a, token) = setup(&s).await;
    let _runner = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;
    let messages = format!("/v1/spaces/{a}/rooms/lobby/messages");
    let flaky = json!({"name": "flaky", "source": "project"});

    // Enabled when sent, unreadable at run start: the run fails in the
    // room, naming the skill and why; the model is never asked.
    let (status, body) = s
        .post(
            BOB,
            &messages,
            json!({"text": "/flaky now", "skill": flaky}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let events = until(&s, &a, "lobby", |e| !errors(e).is_empty()).await;
    let error = &errors(&events)[0];
    assert_eq!(
        error,
        "The project skill /flaky couldn't be loaded: the runner couldn't read it."
    );
    let room = serde_json::to_string(&events).unwrap();
    assert!(
        !room.contains("Permission denied") && !room.contains("os error"),
        "the runner's own words stay in the log: {room}"
    );
    assert!(
        model.requests().is_empty(),
        "the model never answered without it"
    );

    // A run is going; the same sender's skill message would steer into it,
    // but its skill doesn't load: handed back, never steered, and its own
    // run start fails the same way.
    let (status, body) = s
        .post(
            BOB,
            &messages,
            json!({"text": "@agent [tool] go", "invoke_agent": true}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    model.nth(1).await;
    let (status, body) = s
        .post(
            BOB,
            &messages,
            json!({"text": "/flaky steer", "skill": flaky}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    model.open();
    let events = until(&s, &a, "lobby", |e| errors(e).len() == 2).await;
    assert!(
        events.iter().all(|e| e["kind"] != "steered"),
        "never steered"
    );
    assert!(errors(&events)[1].contains("/flaky couldn't be loaded"));
    let saw = serde_json::to_string(&model.requests()).unwrap();
    assert!(!saw.contains("flaky steer"), "never reached the model");
    assert_eq!(
        model.requests().len(),
        2,
        "only the running run's two calls"
    );
}

#[tokio::test]
async fn a_steered_skill_that_loads_joins_the_running_turn() {
    let model = MockModel::start().await;
    let s = Server::start(Some(model.config.clone())).await;
    let (a, token) = setup(&s).await;
    let _runner = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;
    let messages = format!("/v1/spaces/{a}/rooms/lobby/messages");
    let (status, body) = s
        .post(
            BOB,
            &messages,
            json!({"text": "@agent [tool] go", "invoke_agent": true}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    model.nth(1).await;
    let (status, body) = s
        .post(
            BOB,
            &messages,
            json!({"text": "/deploy steer", "skill": {"name": "deploy", "source": "project"}}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    model.open();
    let events = until(&s, &a, "lobby", |e| e.iter().any(|e| e["kind"] == "agent")).await;
    assert!(events.iter().any(|e| e["kind"] == "steered"), "steered");
    let second = turns(&model.nth(2).await);
    assert!(
        second.contains("deploy steer") && second.contains("SKILL-BODY-91c2"),
        "{second}"
    );
}

#[tokio::test]
async fn a_skill_replying_to_a_deleted_agent_asks_the_generic_agent_and_says_so() {
    let model = MockModel::start().await;
    let s = Server::start(Some(model.config.clone())).await;
    let (a, token) = setup(&s).await;
    let _runner = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;
    let (status, coder) = s
        .post(
            ALICE,
            &format!("/v1/spaces/{a}/agents"),
            json!({"name": "Coder", "handle": "coder", "description": "Writes code."}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{coder}");
    let aid = coder["id"].as_str().unwrap().to_owned();
    // Coder replies in the lobby; Bob opens a thread on that reply.
    let (status, body) = s
        .post(
            BOB,
            &format!("/v1/spaces/{a}/rooms/lobby/messages"),
            json!({"text": "@coder hi"}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let events = until(&s, &a, "lobby", |e| e.iter().any(|e| e["kind"] == "agent")).await;
    let reply = events.iter().find(|e| e["kind"] == "agent").unwrap()["id"]
        .as_i64()
        .unwrap();
    let (status, thread) = s
        .post(
            BOB,
            &format!("/v1/spaces/{a}/rooms/lobby/events/{reply}/thread"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{thread}");
    let tid = thread["id"].as_str().unwrap().to_owned();
    let (status, _) = s
        .send(
            reqwest::Method::DELETE,
            ALICE,
            &format!("/v1/spaces/{a}/agents/{aid}"),
            None,
        )
        .await;
    assert!(status.is_success(), "{status}");

    let (status, posted) = s
        .post(
            BOB,
            &format!("/v1/spaces/{a}/rooms/{tid}/messages"),
            json!({"text": "/review it", "reply_to": reply, "skill": {"name": "review"}}),
        )
        .await;
    assert!(status.is_success(), "{posted}");
    assert!(
        posted.to_string().contains(
            "The agent you replied to is no longer in this Space, so the default agent was \
             asked to reply instead."
        ) && !posted.to_string().contains("no agent was asked"),
        "the private notice: {posted}"
    );
    assert!(
        posted["mentions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == &json!({"kind": "agent"})),
        "{posted}"
    );
    let second = model.nth(2).await;
    assert!(
        system(&second).contains("(@agent)"),
        "the generic agent answers"
    );
    assert!(turns(&second).contains("# Runner review"));

    // Naming another agent: that one answers; the gone one wasn't asked.
    let (status, writer) = s
        .post(
            ALICE,
            &format!("/v1/spaces/{a}/agents"),
            json!({"name": "Writer", "handle": "writer", "description": "Writes prose."}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{writer}");
    let (status, posted) = s
        .post(
            BOB,
            &format!("/v1/spaces/{a}/rooms/{tid}/messages"),
            json!({"text": "@writer /review it", "reply_to": reply, "skill": {"name": "review"}}),
        )
        .await;
    assert!(status.is_success(), "{posted}");
    let notice = posted.to_string();
    assert!(
        notice.contains(
            "The agent you replied to is no longer in this Space, so it wasn't asked to reply."
        ) && !notice.contains("no agent was asked"),
        "{posted}"
    );
    let third = model.nth(3).await;
    assert!(
        system(&third).contains("(@writer)"),
        "the named agent answers"
    );
}

#[tokio::test]
async fn a_chat_skill_that_cant_be_loaded_fails_the_turn_visibly() {
    let model = MockModel::start().await;
    let s = Server::start(Some(model.config.clone())).await;
    let (status, body) = s
        .post(
            ALICE,
            "/v1/runners",
            json!({"name": "Box", "visibility": "personal"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (rid, token) = (
        body["runner"]["id"].as_str().unwrap().to_owned(),
        body["token"].as_str().unwrap().to_owned(),
    );
    let (status, body) = s
        .post(
            ALICE,
            "/v1/chat/runner/attach",
            json!({"runner_id": rid, "assignment_revision": null}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let _runner = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;
    let (status, body) = s
        .post(
            ALICE,
            "/v1/chat/messages",
            json!({"text": "/flaky", "skill": {"name": "flaky", "source": "project"}}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let mut error = None;
    for _ in 0..400 {
        let (_, v) = s.get(ALICE, "/v1/chat/events").await;
        if let Some(e) = v["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == "error")
        {
            error = Some(e["text"].as_str().unwrap().to_owned());
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let error = error.expect("a visible error in the Chat");
    assert_eq!(
        error,
        "The project skill /flaky couldn't be loaded: the runner couldn't read it."
    );
    assert!(model.requests().is_empty());
}

#[tokio::test]
async fn the_breakdown_counts_project_instructions_only_under_the_current_assignment() {
    let s = Server::start(None).await;
    let (a, token) = setup(&s).await;
    let first = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;
    let breakdown = format!("/v1/spaces/{a}/rooms/lobby/context");
    // The segment is always listed; counted means it has tokens.
    let counted = |v: &Value| {
        v["segments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["label"] == "project_instructions" && s["tokens"].as_u64().unwrap() > 0)
    };

    // Nothing cached yet: the breakdown never asks a runner.
    let (status, v) = s.get(BOB, &breakdown).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert!(!counted(&v), "{v}");
    assert_eq!(first.count("project.context"), 0);

    // A view fetches; the breakdown now counts the cached file.
    assert_eq!(
        s.get(BOB, &format!("/v1/spaces/{a}/capabilities")).await.0,
        StatusCode::OK
    );
    assert!(counted(&s.get(BOB, &breakdown).await.1));

    // The owner's switch applies at once, over the same cached context.
    let caps = format!("/v1/spaces/{a}/capabilities");
    s.patch(ALICE, &caps, json!({"project_instructions": false}))
        .await;
    assert!(!counted(&s.get(BOB, &breakdown).await.1));
    let (_, v) = s.get(BOB, &format!("/v1/spaces/{a}/skills")).await;
    assert_eq!(
        v["skills"].as_array().unwrap().len(),
        4,
        "skills still listed: {v}"
    );
    s.patch(ALICE, &caps, json!({"project_instructions": true}))
        .await;
    assert!(counted(&s.get(BOB, &breakdown).await.1));
    assert_eq!(first.count("project.context"), 1, "switches never refetch");

    // The runner changes (the token is rotated): the old entry no longer
    // counts, for the breakdown as for views and runs.
    drop(first);
    let token = s.dedicated(ALICE, &a).await;
    assert!(
        !counted(&s.get(BOB, &breakdown).await.1),
        "stale entry ignored"
    );
    let second = FakeRunner::start(&s, &token, PROJECT_FEATURES)
        .online()
        .await;
    let (_, v) = s.get(BOB, &caps).await;
    assert_eq!(v["project"]["available"], true, "{v}");
    assert_eq!(
        second.count("project.context"),
        1,
        "refetched for the new assignment"
    );
    assert!(counted(&s.get(BOB, &breakdown).await.1));
}
