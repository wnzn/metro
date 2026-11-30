//! `space_search` end to end: a Space agent run, with a scripted model,
//! searches this Space's messages through the asking person's own message
//! index, over the real provider layer against a loopback embeddings
//! fixture. No vendor is contacted.
//!
//! The scripted model reads a plan from the person's message
//! (`PLAN [[tool, args], …]`), calls each tool in turn, then answers
//! `DONE` with every tool reply.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::routing::post;
use metro_server::auth::{AuthFailure, AuthFuture, HumanAuth, UserIdentity};
use metro_server::db::Db;
use metro_server::providers::ProviderService;
use metro_server::{AppState, Config, Limits, ModelConfig, router};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

struct FakeAuth;

impl HumanAuth for FakeAuth {
    fn identity<'a>(&'a self, bearer: &'a str) -> AuthFuture<'a> {
        Box::pin(async move {
            match bearer {
                "alice" | "bob" | "carol" => Ok(UserIdentity {
                    id: bearer.to_owned(),
                    actor: bearer.to_owned(),
                }),
                _ => Err(AuthFailure::Rejected("unknown token".to_owned())),
            }
        })
    }
    fn namespace(&self) -> &str {
        "dev"
    }
}

const WORDS: [&str; 3] = ["deploy", "lunch", "invoice"];

fn vector(text: &str) -> Vec<f64> {
    let lower = text.to_lowercase();
    let mut v: Vec<f64> = WORDS
        .iter()
        .map(|w| lower.matches(w).count() as f64)
        .collect();
    v.push(0.01);
    v
}

fn texts(m: &Value) -> Vec<String> {
    match &m["content"] {
        Value::String(s) => vec![s.clone()],
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

#[derive(Default)]
struct Seen {
    embedded: Vec<String>,
    requests: Vec<Value>,
}

fn answer(seen: &Mutex<Seen>, body: Value) -> Value {
    seen.lock().unwrap().requests.push(body.clone());
    let messages = body["messages"].as_array().unwrap();
    let last_user = messages.iter().rposition(|m| m["role"] == "user").unwrap();
    let trigger = texts(&messages[last_user]).join("\n");
    let replies: Vec<String> = messages[last_user..]
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| texts(m).join(""))
        .collect();
    let plan: Vec<(String, Value)> = trigger
        .find("PLAN ")
        .map(|at| serde_json::from_str(trigger[at + 5..].trim()).unwrap())
        .unwrap_or_default();
    let (message, finish) = match plan.get(replies.len()) {
        Some((name, args)) => (
            json!({"role": "assistant", "content": null, "tool_calls": [{
                "id": format!("call_{}", replies.len()), "type": "function",
                "function": {"name": name, "arguments": args.to_string()}}]}),
            "tool_calls",
        ),
        None => (
            json!({"role": "assistant",
                   "content": format!("DONE {}", serde_json::to_string(&replies).unwrap())}),
            "stop",
        ),
    };
    json!({"id": "c", "object": "chat.completion", "created": 0, "model": "mock",
           "choices": [{"index": 0, "message": message, "finish_reason": finish}],
           "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}})
}

struct H {
    base: String,
    upstream: String,
    http: reqwest::Client,
    seen: Arc<Mutex<Seen>>,
}

impl H {
    async fn start() -> Self {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (s1, s2) = (seen.clone(), seen.clone());
        let app = axum::Router::new()
            .route(
                "/v1/chat/completions",
                post(move |Json(body): Json<Value>| {
                    let seen = s1.clone();
                    async move { Json(answer(&seen, body)) }
                }),
            )
            .route(
                "/v1/embeddings",
                post(move |Json(body): Json<Value>| {
                    let seen = s2.clone();
                    async move {
                        let mut seen = seen.lock().unwrap();
                        let data: Vec<Value> = body["input"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .enumerate()
                            .map(|(i, t)| {
                                let t = t.as_str().unwrap();
                                seen.embedded.push(t.to_owned());
                                json!({"object": "embedding", "index": i, "embedding": vector(t)})
                            })
                            .collect();
                        Json(json!({"object": "list", "data": data, "model": body["model"]}))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model: Some(ModelConfig {
                base_url: upstream.clone(),
                model: "env-model".into(),
                api_key: String::new(),
            }),
            limits: Limits {
                agent_timeout: Duration::from_secs(20),
                ..Limits::default()
            },
            org_admins: Vec::new(),
        };
        let mut state = AppState::new(config, Db::open_in_memory().unwrap(), Arc::new(FakeAuth))
            .await
            .unwrap();
        state.providers = ProviderService::new(None, vec![upstream.clone()]).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        Self {
            base,
            upstream,
            http: reqwest::Client::new(),
            seen,
        }
    }

    async fn req(&self, method: Method, who: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let r = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(who)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn ok(&self, method: Method, who: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.req(method, who, path, body).await;
        assert!(status.is_success(), "{path}: {status} {v}");
        v
    }

    async fn get(&self, who: &str, path: &str) -> Value {
        let r = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(who)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}");
        r.json().await.unwrap()
    }

    /// alice's Space with `members`.
    async fn space(&self, name: &str, members: &[&str]) -> String {
        let v = self
            .ok(Method::POST, "alice", "/v1/spaces", json!({"name": name}))
            .await;
        let sid = v["id"].as_str().unwrap().to_owned();
        for m in members {
            self.ok(
                Method::POST,
                "alice",
                &format!("/v1/spaces/{sid}/members"),
                json!({"user_id": m}),
            )
            .await;
        }
        sid
    }

    /// `who`'s own embeddings connection, chosen for search.
    async fn embeddings(&self, who: &str) {
        let v = self
            .ok(
                Method::POST,
                who,
                "/v1/providers",
                json!({"name": "emb", "provider_id": "custom-embeddings",
                       "base_url": self.upstream, "model": "emb-1"}),
            )
            .await;
        self.ok(
            Method::PUT,
            who,
            "/v1/model-routing",
            json!({"embedding_id": v["id"], "classifier_id": null}),
        )
        .await;
    }

    async fn say(&self, who: &str, sid: &str, text: &str) {
        self.ok(
            Method::POST,
            who,
            &format!("/v1/spaces/{sid}/rooms/lobby/messages"),
            json!({"text": text}),
        )
        .await;
    }

    /// `who` asks the Space's agent to run `plan`; the tool replies.
    async fn ask(&self, who: &str, sid: &str, plan: Value) -> Vec<String> {
        let marker = format!("{who}-{}", uuid_like());
        self.ok(
            Method::POST,
            who,
            &format!("/v1/spaces/{sid}/rooms/lobby/messages"),
            json!({"text": format!("@agent {marker} PLAN {plan}"), "invoke_agent": true}),
        )
        .await;
        for _ in 0..800 {
            let events = self
                .get(who, &format!("/v1/spaces/{sid}/rooms/lobby/events"))
                .await;
            let events = events["events"].as_array().unwrap();
            let asked = events
                .iter()
                .position(|e| e["text"].as_str().unwrap_or_default().contains(&marker));
            if let Some(at) = asked
                && let Some(done) = events[at..].iter().find(|e| {
                    e["kind"] == "agent" && e["text"].as_str().unwrap().starts_with("DONE ")
                })
            {
                return serde_json::from_str(&done["text"].as_str().unwrap()[5..]).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no DONE reply for {marker}");
    }

    fn last_request(&self) -> Value {
        self.seen.lock().unwrap().requests.last().unwrap().clone()
    }
}

fn uuid_like() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// The JSON inside a `<search-data>` tool reply.
fn data(reply: &str) -> Value {
    let start = reply.find('\n').expect("a search-data block") + 1;
    let end = reply.rfind("\n</search-data").expect("a closing tag");
    serde_json::from_str(&reply[start..end]).unwrap()
}

fn system(body: &Value) -> String {
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "system")
        .flat_map(texts)
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .map(|t| {
            t.iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn space_search_reads_only_this_space_through_the_askers_own_index() {
    let h = H::start().await;
    let a = h.space("Alpha", &["bob", "carol"]).await;
    let b = h.space("Beta", &["bob"]).await;
    h.say("alice", &a, "deploy steps for the API").await;
    h.say("alice", &a, "lunch on friday").await;
    h.say("alice", &b, "deploy secret in beta").await;
    h.embeddings("bob").await;

    let plan = json!([["space_search", {"query": "deploy", "kinds": ["messages"]}]]);
    let replies = h.ask("bob", &a, plan.clone()).await;
    let d = data(&replies[0]);
    let request = h.last_request();
    assert!(tool_names(&request).contains(&"space_search".to_owned()));
    assert!(system(&request).contains("link its `ref`"));
    assert_eq!(d["space_id"], a.as_str());
    let items = d["items"].as_array().unwrap();
    let excerpts: Vec<&str> = items
        .iter()
        .map(|i| i["excerpt"].as_str().unwrap())
        .collect();
    assert!(excerpts.contains(&"deploy steps for the API"), "{d}");
    assert!(excerpts.iter().all(|t| !t.contains("beta")), "{d}");
    for i in items {
        assert_eq!(i["kind"], "message");
        assert_eq!(i["ref"], format!("metro:room/{a}/lobby"));
    }
    // Nothing of the other Space reached the embeddings model.
    let embedded = h.seen.lock().unwrap().embedded.clone();
    assert!(embedded.iter().all(|t| !t.contains("beta")), "{embedded:?}");
    // The room sees the query and counts, not the results.
    let events = h
        .get("alice", &format!("/v1/spaces/{a}/rooms/lobby/events"))
        .await;
    let shown: Vec<&str> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "tool_call" || e["kind"] == "tool_result")
        .map(|e| e["text"].as_str().unwrap())
        .collect();
    assert!(
        shown.contains(&"space_search \"deploy\" kinds: messages"),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|t| t.starts_with("space_search: ") && t.ends_with(" messages")),
        "{shown:?}"
    );

    // carol, also a member, has no embeddings connection: bob's index is
    // never used for her; the tool says why.
    let before = h.seen.lock().unwrap().embedded.len();
    let d = data(&h.ask("carol", &a, plan.clone()).await[0]);
    assert_eq!(d["items"], json!([]));
    assert!(
        d["notes"][0]
            .as_str()
            .unwrap()
            .contains("hasn't chosen an embeddings model"),
        "{d}"
    );
    assert_eq!(h.seen.lock().unwrap().embedded.len(), before);

    // The owner turns the tool off: it isn't offered, or named, any more.
    let agents = h.get("alice", &format!("/v1/spaces/{a}/agents")).await;
    let agent = agents["agents"][0]["id"].as_str().unwrap().to_owned();
    h.ok(
        Method::PATCH,
        "alice",
        &format!("/v1/spaces/{a}/agents/{agent}"),
        json!({"tools": ["threads"]}),
    )
    .await;
    h.ask("bob", &a, json!([])).await;
    let request = h.last_request();
    assert!(!tool_names(&request).contains(&"space_search".to_owned()));
    assert!(!system(&request).contains("space_search"));
}
