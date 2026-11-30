//! Deleting a Space thread (`DELETE /v1/spaces/{sid}/rooms/{rid}`): who may,
//! what goes with it, and a run still working in it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::routing::post;
use metro_server::auth::{AuthFailure, AuthFuture, HumanAuth, UserIdentity};
use metro_server::db::Db;
use metro_server::orchestration::RunStatus;
use metro_server::{AppState, Config, Limits, ModelConfig, router};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::sync::watch;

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

fn content_parts(message: &Value) -> Vec<&str> {
    match &message["content"] {
        Value::String(s) => vec![s],
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect(),
        _ => Vec::new(),
    }
}

/// An OpenAI-compatible endpoint that records requests and answers "ok";
/// a turn containing `[hang]` waits until `release` turns true, then
/// answers "late secret reply".
async fn model(calls: Arc<Mutex<Vec<Value>>>, release: watch::Receiver<bool>) -> String {
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let (calls, mut release) = (calls.clone(), release.clone());
            async move {
                calls.lock().unwrap().push(body.clone());
                let last = body["messages"].as_array().unwrap().last().unwrap().clone();
                let hang = content_parts(&last).iter().any(|p| p.contains("[hang]"));
                let text = if hang {
                    let _ = release.wait_for(|r| *r).await;
                    "late secret reply"
                } else {
                    "ok"
                };
                Json(json!({
                    "id": "c", "object": "chat.completion", "created": 0, "model": body["model"],
                    "choices": [{"index": 0, "finish_reason": "stop",
                                 "message": {"role": "assistant", "content": text}}],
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
    state: AppState,
    calls: Arc<Mutex<Vec<Value>>>,
    release: watch::Sender<bool>,
    db_path: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl H {
    async fn start() -> Self {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (release, released) = watch::channel(false);
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model: Some(ModelConfig {
                base_url: model(calls.clone(), released).await,
                model: "env-model".into(),
                api_key: String::new(),
            }),
            limits: Limits {
                agent_timeout: Duration::from_secs(30),
                ..Limits::default()
            },
            // An org admin gets no bypass.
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
            state,
            calls,
            release,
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

    async fn delete(&self, who: &str, sid: &str, rid: &str) -> (StatusCode, Value) {
        self.req(
            Method::DELETE,
            who,
            &format!("/v1/spaces/{sid}/rooms/{rid}"),
            None,
        )
        .await
    }

    /// A Space owned by alice with bob as a member; its id.
    async fn space(&self) -> String {
        let (s, v) = self.post("alice", "/v1/spaces", json!({"name": "S"})).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        let sid = v["id"].as_str().unwrap().to_owned();
        let (s, v) = self
            .post(
                "alice",
                &format!("/v1/spaces/{sid}/members"),
                json!({"user_id": "bob"}),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        sid
    }

    async fn say(&self, who: &str, sid: &str, rid: &str, body: Value) -> Value {
        let (s, v) = self
            .post(who, &format!("/v1/spaces/{sid}/rooms/{rid}/messages"), body)
            .await;
        assert_eq!(s, StatusCode::ACCEPTED, "{v}");
        v
    }

    /// The reply thread of lobby event `eid`, opened by `who`.
    async fn reply_thread(&self, who: &str, sid: &str, eid: i64) -> (String, String) {
        let (s, v) = self
            .post(
                who,
                &format!("/v1/spaces/{sid}/rooms/lobby/events/{eid}/thread"),
                json!({}),
            )
            .await;
        assert!(s == StatusCode::CREATED || s == StatusCode::OK, "{v}");
        (
            v["id"].as_str().unwrap().to_owned(),
            v["name"].as_str().unwrap().to_owned(),
        )
    }

    async fn events(&self, who: &str, sid: &str, rid: &str) -> Vec<Value> {
        let (s, v) = self
            .req(
                Method::GET,
                who,
                &format!("/v1/spaces/{sid}/rooms/{rid}/events"),
                None,
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v["events"].as_array().unwrap().clone()
    }

    async fn reply_after(&self, sid: &str, rid: &str, after: i64) -> Value {
        for _ in 0..400 {
            if let Some(e) = self
                .events("alice", sid, rid)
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

    fn conn(&self) -> rusqlite::Connection {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        conn
    }

    fn count(&self, sql: &str, p: impl rusqlite::Params) -> i64 {
        self.conn().query_row(sql, p, |r| r.get(0)).unwrap()
    }

    fn last_call(&self) -> String {
        serde_json::to_string(self.calls.lock().unwrap().last().unwrap()).unwrap()
    }
}

fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap()
}

#[tokio::test]
async fn only_the_owner_deletes_a_thread_and_must_keep_the_last_room() {
    let h = H::start().await;
    let sid = h.space().await;
    let anchor = h.say("bob", &sid, "lobby", json!({"text": "anchor"})).await;
    let (tid, _) = h.reply_thread("bob", &sid, id(&anchor)).await;
    h.say("bob", &sid, &tid, json!({"text": "in the thread"}))
        .await;

    // Outsiders (an org admin too) and unknown ids: 404. A member: 403.
    assert_eq!(h.delete("carol", &sid, &tid).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        h.delete("alice", "s-nope", &tid).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.delete("alice", &sid, "r-nope").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.delete("bob", &sid, "r-nope").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(h.delete("bob", &sid, &tid).await.0, StatusCode::FORBIDDEN);
    // A Space must keep one top-level room, even if it has threads.
    let (s, v) = h.delete("alice", &sid, "lobby").await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert!(v["error"].as_str().unwrap().contains("at least one room"));
    assert_eq!(h.events("alice", &sid, &tid).await.len(), 1);

    let (s, v) = h.delete("alice", &sid, &tid).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["deleted"], true);
    assert_eq!(v["room_id"], tid.as_str());
    assert_eq!(v["parent_room_id"], "lobby");
    assert_eq!(v["stopped_runs"], 0);
    let written = v["events"].as_array().unwrap();
    assert_eq!(written.len(), 1, "{v}");
    assert_eq!(written[0]["kind"], "room_deleted");
    assert_eq!(written[0]["actor_id"], "alice");
    let payload: Value = serde_json::from_str(written[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload, json!({"room_id": tid}));

    // Gone for everyone; deleting again is 404.
    assert_eq!(h.delete("alice", &sid, &tid).await.0, StatusCode::NOT_FOUND);
    for who in ["alice", "bob"] {
        let (s, _) = h
            .req(
                Method::GET,
                who,
                &format!("/v1/spaces/{sid}/rooms/{tid}/events"),
                None,
            )
            .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (_, rooms) = h
            .req(Method::GET, who, &format!("/v1/spaces/{sid}/rooms"), None)
            .await;
        assert!(
            !rooms["rooms"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == tid.as_str())
        );
    }
    let (s, _) = h
        .post(
            "bob",
            &format!("/v1/spaces/{sid}/rooms/{tid}/messages"),
            json!({"text": "late"}),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // Readers of the parent learn it there; the anchor stays, unthreaded.
    let lobby = h.events("bob", &sid, "lobby").await;
    let marker = lobby.iter().find(|e| e["kind"] == "room_deleted").unwrap();
    assert_eq!(id(marker), id(&written[0]));
    let kept = lobby.iter().find(|e| id(e) == id(&anchor)).unwrap();
    assert_eq!(kept["kind"], "message");
    assert!(kept.get("replies").is_none_or(Value::is_null), "{kept}");
    // The anchor may get a new thread.
    let (again, _) = h.reply_thread("bob", &sid, id(&anchor)).await;
    assert_ne!(again, tid);
}

#[tokio::test]
async fn archived_rooms_are_marked_for_the_caller_only_and_a_message_brings_them_back() {
    let h = H::start().await;
    let sid = h.space().await;
    let archive = format!("/v1/archive/room/lobby?space_id={sid}");
    let rooms = format!("/v1/spaces/{sid}/rooms?top_level_only=true");
    assert_eq!(
        h.req(Method::PUT, "carol", &archive, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.req(Method::PUT, "bob", &archive, None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        h.req(Method::GET, "alice", &rooms, None).await.1["rooms"][0]["archived"],
        false
    );
    assert_eq!(
        h.req(Method::GET, "bob", &rooms, None).await.1["rooms"][0]["archived"],
        true
    );
    let listed = h.req(Method::GET, "bob", "/v1/archive", None).await.1;
    assert_eq!(listed["items"][0]["kind"], "room");
    assert_eq!(listed["items"][0]["space_id"], sid);
    h.say("alice", &sid, "lobby", json!({"text": "New room message"}))
        .await;
    assert_eq!(
        h.req(Method::GET, "bob", &rooms, None).await.1["rooms"][0]["archived"],
        false
    );
}

#[tokio::test]
async fn deleting_a_room_also_removes_both_kinds_of_threads_and_stops_their_runs() {
    let h = H::start().await;
    let sid = h.space().await;
    // Delete the original lobby, not just a newly made room.
    let other = h
        .state
        .db
        .create_room(&sid, "Keep", None, 100, 100)
        .unwrap()
        .id;
    let delegated = h
        .state
        .db
        .create_room(&sid, "Delegate", Some("lobby"), 100, 100)
        .unwrap()
        .id;
    let anchor = h.say("bob", &sid, "lobby", json!({"text": "anchor"})).await;
    let (reply, _) = h.reply_thread("bob", &sid, id(&anchor)).await;
    assert_eq!(
        h.delete("carol", &sid, "lobby").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.delete("bob", &sid, "lobby").await.0,
        StatusCode::FORBIDDEN
    );

    h.say(
        "alice",
        &sid,
        "lobby",
        json!({"text": "@agent [hang] room"}),
    )
    .await;
    h.say(
        "alice",
        &sid,
        &delegated,
        json!({"text": "@agent [hang] thread"}),
    )
    .await;
    h.say("bob", &sid, &reply, json!({"text": "reply"})).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while h.calls.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    for (kind, room) in [
        ("room", "lobby"),
        ("thread", delegated.as_str()),
        ("thread", reply.as_str()),
    ] {
        assert_eq!(
            h.req(
                Method::PUT,
                "bob",
                &format!("/v1/archive/{kind}/{room}?space_id={sid}"),
                None
            )
            .await
            .0,
            StatusCode::NO_CONTENT
        );
    }
    let reference = format!("{sid}/lobby");
    let tagged = h
        .say(
            "bob",
            &sid,
            &other,
            json!({"text": "see #lobby", "refs": [
                {"kind": "room", "id": reference, "start": 4, "end": 10}
            ]}),
        )
        .await;
    assert_eq!(tagged["refs"][0]["id"], reference);
    let (status, result) = h.delete("alice", &sid, "lobby").await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert!(result["parent_room_id"].is_null());
    assert_eq!(result["stopped_runs"], 2);
    assert!(
        h.state
            .runs
            .list()
            .iter()
            .all(|run| run.status == RunStatus::Cancelled)
    );
    h.release.send_replace(true);
    for gone in ["lobby", &delegated, &reply] {
        assert!(h.state.db.get_room(&sid, gone).unwrap().is_none());
        for sql in [
            "SELECT COUNT(*) FROM space_events WHERE space_id=?1 AND room_id=?2",
            "SELECT COUNT(*) FROM run_usage WHERE space_id=?1 AND scope_id=?2",
            "SELECT COUNT(*) FROM archived_items WHERE space_id=?1 AND item_id=?2",
        ] {
            assert_eq!(h.count(sql, [&sid, gone]), 0, "{sql}");
        }
    }
    let events = h.events("bob", &sid, &other).await;
    assert!(
        events
            .iter()
            .any(|e| e["kind"] == "room_deleted" && e["text"] == r#"{"room_id":"lobby"}"#)
    );
    let former_tag = events.iter().find(|e| id(e) == id(&tagged)).unwrap();
    assert_eq!(former_tag["text"], "see #lobby");
    assert!(former_tag["refs"].is_null());
    assert_eq!(
        h.delete("alice", &sid, &other).await.0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn deleting_a_thread_removes_everything_in_it() {
    let h = H::start().await;
    let sid = h.space().await;
    let keep = h
        .say("alice", &sid, "lobby", json!({"text": "keep me"}))
        .await;
    let (tid, _) = h.reply_thread("bob", &sid, id(&keep)).await;
    let asked = h
        .say("alice", &sid, &tid, json!({"text": "@agent secret tuna"}))
        .await;
    let reply = h.reply_after(&sid, &tid, id(&asked)).await;
    assert!(h.last_call().contains("tuna"));
    // A reaction and an attachment in the thread.
    let (s, v) = h
        .req(
            Method::PUT,
            "bob",
            &format!(
                "/v1/spaces/{sid}/rooms/{tid}/events/{}/reactions",
                id(&asked)
            ),
            Some(json!({"emoji": "👍"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let r = h
        .http
        .post(format!(
            "{}/v1/library/assets?scope=space&space_id={sid}&name=notes.txt",
            h.base
        ))
        .bearer_auth("bob")
        .header("content-type", "text/plain")
        .body("tuna notes")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let asset = r.json::<Value>().await.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let with_file = h
        .say(
            "bob",
            &sid,
            &tid,
            json!({"text": "file", "asset_ids": [asset]}),
        )
        .await;
    // Bob archives it; both have read positions; a lobby message tags it.
    let (s, v) = h
        .req(
            Method::PUT,
            "bob",
            &format!("/v1/archive/thread/{tid}?space_id={sid}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    let room_ref = format!("{sid}/{tid}");
    // Use the picker's display label, not the reply thread's internal name.
    let (s, v) = h
        .req(
            Method::GET,
            "bob",
            &format!("/v1/refs?space_id={sid}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let name = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "room" && item["id"] == room_ref.as_str())
        .unwrap_or_else(|| panic!("thread {room_ref} missing from picker: {v}"))["name"]
        .as_str()
        .unwrap();
    let text = format!("see #{name} later");
    let start = text.find('#').unwrap();
    let tag = h
        .say(
            "bob",
            &sid,
            "lobby",
            json!({"text": text, "refs": [{"kind": "room", "id": room_ref,
                   "start": start, "end": start + 1 + name.len()}]}),
        )
        .await;
    assert_eq!(tag["refs"][0]["id"], room_ref.as_str(), "{tag}");
    let thread_ids = [id(&asked), id(&reply), id(&with_file)];
    {
        let conn = h.conn();
        for who in ["alice", "bob"] {
            for (eid, room) in [
                (id(&asked), tid.as_str()),
                (id(&reply), tid.as_str()),
                (id(&keep), "lobby"),
            ] {
                conn.execute(
                    "INSERT INTO search_vectors (user_id, source, event_id, fingerprint, room_id,
                         text_hash, vector)
                     VALUES (?1, ?2, ?3, 'fp', ?4, x'00', x'00')",
                    rusqlite::params![who, format!("space:{sid}"), eid, room],
                )
                .unwrap();
            }
            for conv in [tid.as_str(), "lobby"] {
                conn.execute(
                    "INSERT OR REPLACE INTO notify_state (user_id, scope, conv, last_read, muted)
                     VALUES (?1, ?2, ?3, 1, 1)",
                    rusqlite::params![who, sid, conv],
                )
                .unwrap();
            }
        }
        conn.execute(
            "INSERT INTO space_events (space_id, room_id, kind, actor, text, created_at, activity)
             VALUES (?1, ?2, 'compaction', 'Metro', 'summary of tuna', 1, ?3)",
            rusqlite::params![
                sid,
                tid,
                json!({"compaction": {"from_event_id": id(&asked), "through_event_id": id(&reply)}})
                    .to_string()
            ],
        )
        .unwrap();
        // Work still pending for a thread message.
        conn.execute(
            "INSERT INTO pending_decisions (scope, event_id, user_id, space_id, room_id, payload,
                 created_at)
             VALUES ('space', ?1, 'alice', ?2, ?3, '{}', 1)",
            rusqlite::params![id(&with_file), sid, tid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pending_targets (event_id, agent_id, position, space_id, room_id, user_id,
                 addressed_by, created_at)
             VALUES (?1, 'agent', 0, ?2, ?3, 'alice', 'explicit', 1)",
            rusqlite::params![id(&with_file), sid, tid],
        )
        .unwrap();
        // A Chat message of alice tagging it (Metro in Chat may tag Space items).
        conn.execute(
            "INSERT INTO personal_events (user_id, kind, actor, actor_id, text, created_at, activity)
             VALUES ('alice', 'message', 'alice', 'alice', ?1, 1, ?2)",
            rusqlite::params![
                text,
                json!({"refs": [{"kind": "room", "id": room_ref, "start": start,
                                 "end": start + 1 + name.len()}]})
                .to_string()
            ],
        )
        .unwrap();
    }
    let usage = "SELECT COUNT(*) FROM run_usage WHERE scope = 'thread' AND scope_id = ?1";
    assert!(h.count(usage, [&tid]) > 0);
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM message_attachments WHERE event_id = ?1",
            [id(&with_file)]
        ),
        1
    );

    let (s, v) = h.delete("alice", &sid, &tid).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let ids = json!(thread_ids).to_string();
    for (what, sql) in [
        (
            "events",
            "SELECT COUNT(*) FROM space_events WHERE room_id = ?1",
        ),
        ("room", "SELECT COUNT(*) FROM space_rooms WHERE id = ?1"),
        (
            "reactions",
            "SELECT COUNT(*) FROM space_reactions WHERE room_id = ?1",
        ),
        (
            "vectors",
            "SELECT COUNT(*) FROM search_vectors WHERE room_id = ?1",
        ),
        (
            "decisions",
            "SELECT COUNT(*) FROM pending_decisions WHERE room_id = ?1",
        ),
        (
            "targets",
            "SELECT COUNT(*) FROM pending_targets WHERE room_id = ?1",
        ),
        ("usage", usage),
        (
            "notify",
            "SELECT COUNT(*) FROM notify_state WHERE conv = ?1",
        ),
        (
            "archive",
            "SELECT COUNT(*) FROM archived_items WHERE item_id = ?1",
        ),
    ] {
        assert_eq!(h.count(sql, [&tid]), 0, "{what}");
    }
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM message_attachments
             WHERE event_id IN (SELECT value FROM json_each(?1))",
            [&ids]
        ),
        0
    );
    // The library file stays; the parent's rows stay.
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM library_assets WHERE id = ?1",
            [&asset]
        ),
        1
    );
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM search_vectors WHERE event_id = ?1",
            [id(&keep)]
        ),
        2
    );
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM notify_state WHERE conv = 'lobby' AND scope = ?1",
            [&sid]
        ),
        2
    );
    // Tags of it are gone from metadata; the text is as written.
    let lobby = h.events("bob", &sid, "lobby").await;
    let tagged = lobby.iter().find(|e| id(e) == id(&tag)).unwrap();
    assert_eq!(tagged["text"], text.as_str());
    assert!(tagged.get("refs").is_none_or(Value::is_null), "{tagged}");
    assert!(lobby.iter().any(|e| id(e) == id(&keep)));
    let chat_refs: Option<String> = h
        .conn()
        .query_row(
            "SELECT json_extract(activity, '$.refs') FROM personal_events WHERE text = ?1",
            [&text],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(chat_refs, None);
    // Tagging it now is refused; nothing of it reaches a model again.
    let (s, _) = h
        .post(
            "bob",
            &format!("/v1/spaces/{sid}/rooms/lobby/messages"),
            json!({"text": text, "refs": [{"kind": "room", "id": room_ref,
                   "start": start, "end": start + 1 + name.len()}]}),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let after = h
        .say(
            "alice",
            &sid,
            "lobby",
            json!({"text": "@agent what was secret?"}),
        )
        .await;
    h.reply_after(&sid, "lobby", id(&after)).await;
    assert!(!h.last_call().contains("tuna"));
}

#[tokio::test]
async fn a_tombstoned_anchor_goes_with_its_thread() {
    let h = H::start().await;
    let sid = h.space().await;
    let anchor = h.say("bob", &sid, "lobby", json!({"text": "anchor"})).await;
    let (tid, _) = h.reply_thread("bob", &sid, id(&anchor)).await;
    h.say("bob", &sid, &tid, json!({"text": "reply"})).await;
    let (s, v) = h
        .req(
            Method::DELETE,
            "bob",
            &format!("/v1/spaces/{sid}/rooms/lobby/events/{}", id(&anchor)),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let lobby = h.events("alice", &sid, "lobby").await;
    assert_eq!(
        lobby.iter().find(|e| id(e) == id(&anchor)).unwrap()["kind"],
        "deleted"
    );

    let (s, v) = h.delete("alice", &sid, &tid).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let written = v["events"].as_array().unwrap();
    assert_eq!(written.len(), 2, "{v}");
    assert_eq!(written[0]["kind"], "message_deleted");
    let gone: Value = serde_json::from_str(written[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        gone,
        json!({"target_event_id": id(&anchor), "tombstone": false})
    );
    assert_eq!(written[1]["kind"], "room_deleted");
    let lobby = h.events("alice", &sid, "lobby").await;
    assert!(!lobby.iter().any(|e| id(e) == id(&anchor)));
}

#[tokio::test]
async fn a_running_run_is_stopped_and_writes_nothing_after() {
    let h = H::start().await;
    let sid = h.space().await;
    // An agent-made thread: its results are mirrored into the lobby.
    let thread = h
        .state
        .db
        .create_room(&sid, "Research", Some("lobby"), 100, 100)
        .unwrap();
    let tid = thread.id;
    let asked = h
        .say(
            "alice",
            &sid,
            &tid,
            json!({"text": "@agent [hang] look into tuna"}),
        )
        .await;
    // The run is working: registered and waiting on the model.
    let run = 'run: {
        for _ in 0..400 {
            let hanging = h
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.to_string().contains("[hang]"));
            let running = h
                .state
                .runs
                .list()
                .into_iter()
                .find(|r| r.room_id == tid && r.status == RunStatus::Running);
            if let (true, Some(run)) = (hanging, running) {
                break 'run run;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the run never started");
    };
    assert_eq!(run.trigger_event_id, Some(id(&asked)));
    let usage = "SELECT COUNT(*) FROM run_usage WHERE scope = 'thread' AND scope_id = ?1";
    assert_eq!(h.count(usage, [&tid]), 1);

    let (s, v) = h.delete("alice", &sid, &tid).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["stopped_runs"], 1, "{v}");
    let marker = id(&v["events"][0]);
    assert_eq!(
        h.state.runs.get(&run.id).unwrap().status,
        RunStatus::Cancelled
    );

    // The model answers late: the answer has nowhere to go.
    h.release.send_replace(true);
    let done = h.state.runs.done(&run.id);
    if let Some(mut done) = done {
        let _ = tokio::time::timeout(Duration::from_secs(10), done.wait_for(|d| *d)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM space_events WHERE room_id = ?1",
            [&tid]
        ),
        0
    );
    assert_eq!(
        h.count(
            "SELECT COUNT(*) FROM space_events WHERE text LIKE '%late secret%'",
            []
        ),
        0
    );
    assert_eq!(h.count(usage, [&tid]), 0);
    // No result mirrored into the parent after the deletion.
    let later: Vec<Value> = h
        .events("alice", &sid, "lobby")
        .await
        .into_iter()
        .filter(|e| id(e) > marker)
        .collect();
    assert!(later.is_empty(), "{later:?}");
    assert_eq!(
        h.state.runs.get(&run.id).unwrap().status,
        RunStatus::Cancelled
    );
}
