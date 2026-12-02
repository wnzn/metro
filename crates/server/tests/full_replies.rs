//! An agent's reply is stored and mirrored whole: in a Space room, in a
//! Space thread (and its result in the parent room), in the personal Chat
//! and in a Chat thread. A reply the provider cut at its output limit keeps
//! what came and says so. The model is a loopback fixture; no vendor is
//! contacted.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::routing::post;
use metro_server::auth::{AuthFailure, AuthFuture, HumanAuth, UserIdentity};
use metro_server::db::Db;
use metro_server::{AppState, Config, Limits, ModelConfig, router};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

struct FakeAuth;

impl HumanAuth for FakeAuth {
    fn identity<'a>(&'a self, bearer: &'a str) -> AuthFuture<'a> {
        Box::pin(async move {
            match bearer {
                "alice" => Ok(UserIdentity {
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

/// About 200 KB of Markdown: well over 3,000 nodes, with headings, lists,
/// emphasis, links, code fences and tables. Every line is distinct and
/// numbered, so a test can tell which line a cut fell on.
pub fn big_markdown() -> String {
    let mut out = String::new();
    let mut n = 0;
    while out.len() < 200 * 1024 {
        out.push_str(&format!("## Section {n}\n\n"));
        out.push_str(&format!(
            "Paragraph {n} with **bold**, *italic*, `code` and [a link](https://example.com/{n}).\n\n"
        ));
        for i in 0..4 {
            out.push_str(&format!("- item {n}.{i} with `inline {i}`\n"));
        }
        out.push_str("\n```rust\n");
        for i in 0..6 {
            out.push_str(&format!("let line_{n}_{i} = {i};\n"));
        }
        out.push_str("```\n\n");
        out.push_str("| name | value | note |\n| --- | --- | --- |\n");
        for i in 0..4 {
            out.push_str(&format!("| row {n}.{i} | {i} | **n** |\n"));
        }
        out.push('\n');
        n += 1;
    }
    out.push_str("THE-VERY-LAST-LINE\n");
    out
}

fn text_of(message: &Value) -> String {
    match &message["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// `BIG` in the last person turn: the big reply. `LENGTH`: a partial reply
/// the provider cut at its output limit. `DELEGATE`: start a thread whose
/// task says `BIG`. Anything else: `ok`.
fn answer(body: &Value) -> Value {
    let messages = body["messages"].as_array().unwrap();
    let last_user = messages.iter().rposition(|m| m["role"] == "user").unwrap();
    let trigger = text_of(&messages[last_user]);
    let tool_reply = messages[last_user..].iter().any(|m| m["role"] == "tool");
    let can_delegate = body["tools"]
        .as_array()
        .is_some_and(|t| t.iter().any(|t| t["function"]["name"] == "thread_create"));
    let (message, finish) = if trigger.contains("DELEGATE") && can_delegate && !tool_reply {
        (
            json!({"role": "assistant", "content": null, "tool_calls": [{
                "id": "call_0", "type": "function",
                "function": {"name": "thread_create",
                    "arguments": json!({"name": "research", "task": "BIG please"}).to_string()}}]}),
            "tool_calls",
        )
    } else if trigger.contains("DELEGATE") && tool_reply {
        (
            json!({"role": "assistant", "content": "I started a thread."}),
            "stop",
        )
    } else if trigger.contains("BIG") {
        (
            json!({"role": "assistant", "content": big_markdown()}),
            "stop",
        )
    } else if trigger.contains("LENGTH") {
        (
            json!({"role": "assistant", "content": "A partial answer that was cut"}),
            "length",
        )
    } else {
        (json!({"role": "assistant", "content": "ok"}), "stop")
    };
    json!({"id": "c", "object": "chat.completion", "created": 0, "model": "mock",
           "choices": [{"index": 0, "message": message, "finish_reason": finish}],
           "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}})
}

struct H {
    base: String,
    http: reqwest::Client,
}

impl H {
    async fn start() -> Self {
        let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                let calls = calls.clone();
                async move {
                    calls.lock().unwrap().push(body.clone());
                    Json(answer(&body))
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
                base_url: upstream,
                model: "env-model".into(),
                api_key: String::new(),
            }),
            // The default limits: `max_event_text` is 16 KiB.
            limits: Limits {
                agent_timeout: Duration::from_secs(30),
                ..Limits::default()
            },
            org_admins: Vec::new(),
        };
        assert_eq!(config.limits.max_event_text, 16 * 1024);
        let state = AppState::new(config, Db::open_in_memory().unwrap(), Arc::new(FakeAuth))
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

    async fn req(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut r = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth("alice");
        if let Some(b) = body {
            r = r.json(&b);
        }
        let r = r.send().await.unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn events(&self, path: &str) -> Vec<Value> {
        let (s, v) = self.req(Method::GET, path, None).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v["events"].as_array().unwrap().clone()
    }

    /// The first event of `kind` whose text satisfies `f`, waiting for it.
    async fn wait(&self, path: &str, kind: &str, f: impl Fn(&str) -> bool) -> Value {
        for _ in 0..800 {
            if let Some(e) = self
                .events(path)
                .await
                .into_iter()
                .find(|e| e["kind"] == kind && f(e["text"].as_str().unwrap_or_default()))
            {
                return e;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no {kind} event on {path}");
    }

    async fn space(&self) -> String {
        let (s, v) = self
            .req(Method::POST, "/v1/spaces", Some(json!({"name": "Alpha"})))
            .await;
        assert!(s.is_success(), "{v}");
        v["id"].as_str().unwrap().to_owned()
    }

    async fn ask_room(&self, sid: &str, text: &str) {
        let (s, v) = self
            .req(
                Method::POST,
                &format!("/v1/spaces/{sid}/rooms/lobby/messages"),
                Some(json!({"text": text, "invoke_agent": true})),
            )
            .await;
        assert!(s.is_success(), "{v}");
    }
}

fn whole(text: &str) {
    let expected = big_markdown();
    assert!(expected.len() > 200 * 1024);
    assert!(
        !text.contains("[truncated"),
        "a truncation marker is stored"
    );
    assert_eq!(text.len(), expected.len(), "the stored reply is not whole");
    assert_eq!(text, expected);
    assert!(text.ends_with("THE-VERY-LAST-LINE\n"));
}

#[tokio::test]
async fn a_room_reply_is_stored_whole() {
    let h = H::start().await;
    let sid = h.space().await;
    h.ask_room(&sid, "@agent BIG").await;
    let reply = h
        .wait(
            &format!("/v1/spaces/{sid}/rooms/lobby/events"),
            "agent",
            |t| t.len() > 1000,
        )
        .await;
    whole(reply["text"].as_str().unwrap());
}

#[tokio::test]
async fn a_thread_reply_and_its_mirror_in_the_parent_are_whole() {
    let h = H::start().await;
    let sid = h.space().await;
    h.ask_room(&sid, "@agent DELEGATE").await;
    let mirror = h
        .wait(
            &format!("/v1/spaces/{sid}/rooms/lobby/events"),
            "thread",
            |t| t.contains("completed") && t.contains("THE-VERY-LAST-LINE"),
        )
        .await;
    let mirrored = mirror["text"].as_str().unwrap();
    assert!(!mirrored.contains("[truncated"));
    assert!(mirrored.ends_with(&big_markdown()), "the mirror is cut");

    let (_, rooms) = h
        .req(Method::GET, &format!("/v1/spaces/{sid}/rooms"), None)
        .await;
    let thread = rooms["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "research")
        .unwrap()
        .clone();
    let events = h
        .events(&format!(
            "/v1/spaces/{sid}/rooms/{}/events",
            thread["id"].as_str().unwrap()
        ))
        .await;
    let reply = events.iter().find(|e| e["kind"] == "agent").unwrap();
    whole(reply["text"].as_str().unwrap());
}

#[tokio::test]
async fn chat_and_chat_thread_replies_are_stored_whole() {
    let h = H::start().await;
    let (s, v) = h
        .req(
            Method::POST,
            "/v1/chat/messages",
            Some(json!({"text": "BIG"})),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let reply = h.wait("/v1/chat/events", "agent", |t| t.len() > 1000).await;
    whole(reply["text"].as_str().unwrap());

    let (s, thread) = h
        .req(Method::POST, "/v1/chat/threads", Some(json!({})))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{thread}");
    let tid = thread["id"].as_str().unwrap();
    let (s, v) = h
        .req(
            Method::POST,
            &format!("/v1/chat/messages?thread={tid}"),
            Some(json!({"text": "BIG"})),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let reply = h
        .wait(&format!("/v1/chat/events?thread={tid}"), "agent", |t| {
            t.len() > 1000
        })
        .await;
    whole(reply["text"].as_str().unwrap());
}

#[tokio::test]
async fn a_reply_the_provider_cut_at_its_output_limit_says_so() {
    let h = H::start().await;
    let (s, v) = h
        .req(
            Method::POST,
            "/v1/chat/messages",
            Some(json!({"text": "LENGTH"})),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let reply = h
        .wait("/v1/chat/events", "agent", |t| t.contains("partial"))
        .await;
    let text = reply["text"].as_str().unwrap();
    assert!(text.starts_with("A partial answer that was cut"), "{text}");
    assert!(text.contains("reached its output limit"), "{text}");
    assert!(text.contains("incomplete"), "{text}");

    // A reply that finished normally carries no notice.
    let (_, _) = h
        .req(
            Method::POST,
            "/v1/chat/messages",
            Some(json!({"text": "hi"})),
        )
        .await;
    let ok = h.wait("/v1/chat/events", "agent", |t| t == "ok").await;
    assert_eq!(ok["text"], "ok");
}
