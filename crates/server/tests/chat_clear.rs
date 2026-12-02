//! `/clear`: permanent deletion of one personal Chat conversation's history.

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

/// An OpenAI-compatible endpoint that answers "ok" and records requests.
async fn model(calls: Arc<Mutex<Vec<Value>>>) -> String {
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let calls = calls.clone();
            async move {
                calls.lock().unwrap().push(body.clone());
                Json(json!({
                    "id": "c", "object": "chat.completion", "created": 0, "model": body["model"],
                    "choices": [{"index": 0, "finish_reason": "stop",
                                 "message": {"role": "assistant", "content": "ok"}}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/v1")
}

struct H {
    base: String,
    http: reqwest::Client,
    calls: Arc<Mutex<Vec<Value>>>,
    db_path: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl H {
    async fn start() -> Self {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model: Some(ModelConfig {
                base_url: model(calls.clone()).await,
                model: "env-model".into(),
                api_key: String::new(),
            }),
            limits: Limits {
                agent_timeout: Duration::from_secs(20),
                ..Limits::default()
            },
            org_admins: vec!["carol".into()],
        };
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("metro.sqlite3");
        let db = Db::open(&db_path).unwrap();
        let state = AppState::new(config, db, Arc::new(FakeAuth)).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let served = state.clone();
        tokio::spawn(async move { axum::serve(listener, router(served)).await.unwrap() });
        Self {
            base,
            http: reqwest::Client::new(),
            calls,
            db_path,
            _dir: dir,
        }
    }

    async fn req(
        &self,
        method: Method,
        who: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut r = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(who);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let r = r.send().await.unwrap();
        let status = r.status();
        let text = r.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(json!(text)))
    }

    async fn post(&self, who: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.req(Method::POST, who, path, Some(body)).await
    }

    async fn thread(&self, who: &str, title: Option<&str>) -> String {
        let body = title.map_or(json!({}), |t| json!({ "title": t }));
        let (s, v) = self.post(who, "/v1/chat/threads", body).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        v["id"].as_str().unwrap().to_owned()
    }

    /// Events of the main Chat (`None`) or thread `tid`.
    async fn events(&self, who: &str, tid: Option<&str>) -> Vec<Value> {
        let path = match tid {
            Some(t) => format!("/v1/chat/events?thread={t}"),
            None => "/v1/chat/events".to_owned(),
        };
        let (s, v) = self.req(Method::GET, who, &path, None).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v["events"].as_array().unwrap().clone()
    }

    async fn send(&self, who: &str, tid: Option<&str>, body: Value) -> Value {
        let path = match tid {
            Some(t) => format!("/v1/chat/messages?thread={t}"),
            None => "/v1/chat/messages".to_owned(),
        };
        let (s, v) = self.post(who, &path, body).await;
        assert_eq!(s, StatusCode::ACCEPTED, "{v}");
        v
    }

    /// The agent's reply after `after` in the main Chat or thread `tid`.
    async fn reply_after(&self, tid: Option<&str>, after: i64) -> Value {
        for _ in 0..400 {
            if let Some(e) = self
                .events("alice", tid)
                .await
                .into_iter()
                .find(|e| e["kind"] == "agent" && id(e) > after)
            {
                return e;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no reply after {after}");
    }

    /// The text of the last request the model was sent.
    fn last_call(&self) -> String {
        serde_json::to_string(self.calls.lock().unwrap().last().unwrap()).unwrap()
    }

    fn conn(&self) -> rusqlite::Connection {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        conn
    }

    fn count(&self, sql: &str, p: impl rusqlite::Params) -> i64 {
        self.conn().query_row(sql, p, |r| r.get(0)).unwrap()
    }
}

fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap()
}

/// Quick-search hits for `query` in the personal Chat.
async fn found(h: &H, who: &str, query: &str) -> usize {
    let (s, v) = h
        .post(
            who,
            "/v1/search/quick",
            json!({"query": query, "scope": "chat", "mode": "conversations"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["messages"].as_array().unwrap().len()
}

fn kinds(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["kind"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn clearing_the_main_chat_removes_its_whole_history() {
    let h = H::start().await;
    let asked = h
        .send("alice", None, json!({"text": "remember the bluefin tuna"}))
        .await;
    let reply = h.reply_after(None, id(&asked)).await;
    let note = h
        .send(
            "alice",
            None,
            json!({"text": "a bluefin note", "save_note": true}),
        )
        .await;
    assert_eq!(found(&h, "alice", "bluefin").await, 2);
    let (s, _) = h
        .req(
            Method::PUT,
            "alice",
            &format!("/v1/chat/events/{}/reactions", id(&asked)),
            Some(json!({"emoji": "👍"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    // A thread of its own, to be left alone.
    let tid = h.thread("alice", Some("Side")).await;
    let side = h
        .send("alice", Some(&tid), json!({"text": "side bluefin talk"}))
        .await;
    let side_reply = h.reply_after(Some(&tid), id(&side)).await;
    {
        let conn = h.conn();
        for eid in [id(&asked), id(&reply), id(&side)] {
            conn.execute(
                "INSERT INTO search_vectors (user_id, source, event_id, fingerprint, text_hash, vector)
                 VALUES ('alice', 'chat', ?1, 'fp', x'00', x'00')",
                [eid],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO message_attachments (scope, event_id, position, asset_id)
             VALUES ('personal', ?1, 0, NULL)",
            [id(&asked)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO personal_events (user_id, kind, actor, text, created_at, activity)
             VALUES ('alice', 'compaction', 'system', 'summary of bluefin', 1, ?1)",
            [json!({"compaction": {"from_event_id": id(&asked), "through_event_id": id(&reply)}})
                .to_string()],
        )
        .unwrap();
    }
    assert!(h.count("SELECT COUNT(*) FROM run_usage WHERE scope = 'chat'", []) > 0);
    // Not Bob's, and not a thread that isn't there.
    assert_eq!(
        h.post("bob", "/v1/chat/clear", json!({})).await.0,
        StatusCode::OK,
        "Bob clears his own, empty, Chat"
    );
    assert!(h.events("alice", None).await.len() > 3);
    assert_eq!(
        h.post("bob", &format!("/v1/chat/clear?thread={tid}"), json!({}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.post("alice", "/v1/chat/clear?thread=ct-nope", json!({}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.post("alice", "/v1/chat/clear", json!({"x": 1})).await.0,
        StatusCode::BAD_REQUEST
    );

    let (s, v) = h.post("alice", "/v1/chat/clear", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["cleared"], true);
    assert_eq!(v["events"][0]["kind"], "chat_cleared");
    // The transcript is empty but for the marker.
    let left = h.events("alice", None).await;
    assert_eq!(kinds(&left), ["chat_cleared"]);
    assert_eq!(id(&left[0]), id(&v["events"][0]));
    assert_eq!(left[0]["text"], json!({"tombstones": []}).to_string());
    for eid in [id(&asked), id(&reply), id(&note)] {
        assert_eq!(
            h.count("SELECT COUNT(*) FROM personal_events WHERE id = ?1", [eid]),
            0
        );
    }
    // Everything derived from it is gone; the thread's is not.
    assert_eq!(found(&h, "alice", "bluefin").await, 1);
    assert_eq!(h.count("SELECT COUNT(*) FROM personal_reactions", []), 0);
    assert_eq!(h.count("SELECT COUNT(*) FROM message_attachments", []), 0);
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM personal_events WHERE kind IN ('compaction', 'reaction')",
            []
        ),
        0
    );
    assert_eq!(
        h.count("SELECT COUNT(*) FROM run_usage WHERE scope = 'chat'", []),
        0
    );
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM search_vectors WHERE event_id IN (?1, ?2)",
            [id(&asked), id(&reply)]
        ),
        0
    );
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM search_vectors WHERE event_id = ?1",
            [id(&side)]
        ),
        1
    );
    assert!(
        h.count(
            "SELECT COUNT(*) FROM run_usage WHERE scope = 'chat_thread'",
            []
        ) > 0
    );
    let thread = h.events("alice", Some(&tid)).await;
    assert!(thread.iter().any(|e| id(e) == id(&side)));
    assert!(thread.iter().any(|e| id(e) == id(&side_reply)));
    // Bob's Chat is his own.
    assert!(
        h.events("bob", None)
            .await
            .iter()
            .all(|e| e["kind"] == "chat_cleared")
    );
    // The next answer knows nothing of what was cleared.
    let next = h
        .send("alice", None, json!({"text": "what did I say before?"}))
        .await;
    h.reply_after(None, id(&next)).await;
    let call = h.last_call();
    assert!(call.contains("what did I say before?"));
    assert!(
        !call.contains("bluefin") && !call.contains("tuna"),
        "{call}"
    );
    // Clearing again leaves one marker, and none of the new messages' kin.
    let (s, _) = h.post("alice", "/v1/chat/clear", json!({})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(kinds(&h.events("alice", None).await), ["chat_cleared"]);
}

#[tokio::test]
async fn clearing_a_chat_thread_leaves_the_main_chat_and_other_threads() {
    let h = H::start().await;
    let keep = h.send("alice", None, json!({"text": "main stays"})).await;
    h.reply_after(None, id(&keep)).await;
    let other = h.thread("alice", Some("Other")).await;
    let kept = h
        .send("alice", Some(&other), json!({"text": "other stays"}))
        .await;
    h.reply_after(Some(&other), id(&kept)).await;
    let tid = h.thread("alice", Some("Cleared")).await;
    let asked = h
        .send("alice", Some(&tid), json!({"text": "secret tuna"}))
        .await;
    h.reply_after(Some(&tid), id(&asked)).await;
    h.conn()
        .execute(
            "INSERT INTO search_vectors (user_id, source, event_id, fingerprint, text_hash, vector)
             VALUES ('alice', 'chat', ?1, 'fp', x'00', x'00')",
            [id(&asked)],
        )
        .unwrap();
    let main_before = kinds(&h.events("alice", None).await);
    let (s, v) = h
        .post("alice", &format!("/v1/chat/clear?thread={tid}"), json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // The marker lands in that thread only.
    let cleared = h.events("alice", Some(&tid)).await;
    assert_eq!(kinds(&cleared), ["chat_cleared"]);
    assert_eq!(h.events("alice", None).await.len(), main_before.len());
    assert!(!kinds(&h.events("alice", None).await).contains(&"chat_cleared".to_owned()));
    assert!(
        h.events("alice", Some(&other))
            .await
            .iter()
            .any(|e| id(e) == id(&kept))
    );
    assert_eq!(found(&h, "alice", "tuna").await, 0);
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM search_vectors WHERE event_id = ?1",
            [id(&asked)]
        ),
        0
    );
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM run_usage WHERE scope = 'chat_thread' AND scope_id = ?1",
            [&tid]
        ),
        0
    );
    assert!(
        h.count(
            "SELECT COUNT(*) FROM run_usage WHERE scope = 'chat_thread' AND scope_id = ?1",
            [&other]
        ) > 0
    );
    assert!(h.count("SELECT COUNT(*) FROM run_usage WHERE scope = 'chat'", []) > 0);
    // The thread itself stays and answers without its old history.
    let (s, list) = h.req(Method::GET, "alice", "/v1/chat/threads", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid)
    );
    let next = h
        .send("alice", Some(&tid), json!({"text": "recap please"}))
        .await;
    h.reply_after(Some(&tid), id(&next)).await;
    let call = h.last_call();
    assert!(call.contains("recap please"));
    assert!(!call.contains("tuna"), "{call}");
    assert!(!call.contains("main stays"));
}

#[tokio::test]
async fn a_reply_thread_anchor_stays_as_a_tombstone_when_the_main_chat_is_cleared() {
    let h = H::start().await;
    let anchor = h
        .send(
            "alice",
            None,
            json!({"text": "anchor bluefin", "save_note": true}),
        )
        .await;
    let plain = h
        .send(
            "alice",
            None,
            json!({"text": "plain bluefin", "save_note": true}),
        )
        .await;
    let (s, thread) = h
        .post(
            "alice",
            &format!("/v1/chat/events/{}/thread", id(&anchor)),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{thread}");
    let tid = thread["id"].as_str().unwrap().to_owned();
    let inside = h
        .send("alice", Some(&tid), json!({"text": "inside the thread"}))
        .await;
    h.reply_after(Some(&tid), id(&inside)).await;
    // A summary in the thread whose range starts at its anchor.
    h.conn()
        .execute(
            "INSERT INTO personal_events (user_id, thread_id, kind, actor, text, created_at, activity)
             VALUES ('alice', ?1, 'compaction', 'system', 'covers the anchor', 1, ?2)",
            rusqlite::params![
                tid,
                json!({"compaction": {"from_event_id": id(&anchor), "through_event_id": id(&inside)}})
                    .to_string()
            ],
        )
        .unwrap();
    let (s, v) = h.post("alice", "/v1/chat/clear", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let left = h.events("alice", None).await;
    assert_eq!(kinds(&left), ["deleted", "chat_cleared"]);
    assert_eq!(
        (id(&left[0]), left[0]["text"].as_str()),
        (id(&anchor), Some(""))
    );
    assert_eq!(
        left[1]["text"],
        json!({"tombstones": [id(&anchor)]}).to_string()
    );
    assert_eq!(left[0]["replies"]["room_id"], tid);
    assert!(!left.iter().any(|e| id(e) == id(&plain)));
    assert_eq!(found(&h, "alice", "bluefin").await, 0);
    // The thread keeps its own history but not the summary of the anchor.
    let thread = h.events("alice", Some(&tid)).await;
    assert!(thread.iter().any(|e| id(e) == id(&inside)));
    assert!(!thread.iter().any(|e| e["kind"] == "compaction"));
    assert!(thread.iter().any(|e| e["kind"] == "message_deleted"));
    assert_eq!(v["events"].as_array().unwrap().len(), 2);
    // Its history starts without the anchor's words.
    let next = h
        .send("alice", Some(&tid), json!({"text": "what was the anchor?"}))
        .await;
    h.reply_after(Some(&tid), id(&next)).await;
    assert!(!h.last_call().contains("anchor bluefin"));
    // A second clear keeps the tombstone and replaces the marker.
    let (s, _) = h.post("alice", "/v1/chat/clear", json!({})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        kinds(&h.events("alice", None).await),
        ["deleted", "chat_cleared"]
    );
    // Deleting the thread then takes the tombstone with it.
    let (s, _) = h
        .req(
            Method::DELETE,
            "alice",
            &format!("/v1/chat/threads/{tid}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        kinds(&h.events("alice", None).await),
        ["chat_cleared", "message_deleted"]
    );
}

#[tokio::test]
async fn a_conversation_with_a_turn_waiting_is_not_cleared() {
    let h = H::start().await;
    let note = h
        .send("alice", None, json!({"text": "hello", "save_note": true}))
        .await;
    let tid = h.thread("alice", None).await;
    let inside = h
        .send(
            "alice",
            Some(&tid),
            json!({"text": "in thread", "save_note": true}),
        )
        .await;
    // A pending decision of the main Chat: its turn hasn't started.
    h.conn()
        .execute(
            "INSERT INTO pending_decisions (scope, event_id, user_id, payload, created_at, turn_id)
             VALUES ('personal', ?1, 'alice', '{}', 1, 't-1')",
            [id(&note)],
        )
        .unwrap();
    let (s, v) = h.post("alice", "/v1/chat/clear", json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["code"], "reply_running", "{v}");
    assert_eq!(h.events("alice", None).await.len(), 1);
    // Another conversation has no turn of its own waiting.
    let (s, _) = h
        .post("alice", &format!("/v1/chat/clear?thread={tid}"), json!({}))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(!h.events("alice", None).await.is_empty());
    assert_eq!(h.events("alice", Some(&tid)).await.len(), 1);
    assert!(
        !h.events("alice", Some(&tid))
            .await
            .iter()
            .any(|e| id(e) == id(&inside))
    );
    // Once it settles, the main Chat clears.
    h.conn()
        .execute("DELETE FROM pending_decisions", [])
        .unwrap();
    let (s, _) = h.post("alice", "/v1/chat/clear", json!({})).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn clearing_never_reaches_rooms_or_other_people() {
    let h = H::start().await;
    let (s, _) = h.post("alice", "/v1/spaces", json!({"name": "S"})).await;
    assert!(s.is_success(), "{s}");
    // A Space room id is not a Chat thread.
    assert_eq!(
        h.post("alice", "/v1/chat/clear?thread=lobby", json!({}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (s, _) = h.req(Method::POST, "alice", "/v1/chat/clear", None).await;
    assert_eq!(s, StatusCode::OK, "no body is {{}}");
}
