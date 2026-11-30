//! Tagged items (`refs`) over real HTTP: `GET /v1/refs` suggestions and
//! `refs` on Space and personal Chat messages, checked against the
//! sender's access and the destination's scope, stored, and refused (never
//! retargeted) when stale.

use std::collections::HashMap;
use std::sync::Arc;

use metro_server::auth::{AuthFailure, AuthFuture, HumanAuth, UserIdentity};
use metro_server::db::Db;
use metro_server::{AppState, Config, Limits, router};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

struct FakeAuth;

impl HumanAuth for FakeAuth {
    fn identity<'a>(&'a self, bearer: &'a str) -> AuthFuture<'a> {
        Box::pin(async move {
            let users = HashMap::from([("alice", "alice"), ("bob", "bob"), ("carol", "carol")]);
            users
                .get(bearer)
                .map(|id| UserIdentity {
                    id: (*id).to_owned(),
                    actor: (*id).to_owned(),
                })
                .ok_or_else(|| AuthFailure::Rejected("unknown token".to_owned()))
        })
    }
    fn namespace(&self) -> &str {
        "dev"
    }
}

struct App {
    base: String,
    http: reqwest::Client,
    state: AppState,
}

async fn app() -> App {
    let config = Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        db_path: ":memory:".into(),
        model: None,
        limits: Limits::default(),
        org_admins: vec![],
    };
    let state = AppState::new(config, Db::open_in_memory().unwrap(), Arc::new(FakeAuth))
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = router(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    App {
        base,
        http: reqwest::Client::new(),
        state,
    }
}

impl App {
    async fn call(
        &self,
        method: Method,
        token: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let r = req.send().await.unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, token: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.call(Method::POST, token, path, Some(body)).await
    }

    async fn get(&self, token: &str, path: &str) -> (StatusCode, Value) {
        self.call(Method::GET, token, path, None).await
    }

    /// A Space of `owner`'s with `members`, and its first room's id.
    async fn space(&self, owner: &str, name: &str, members: &[&str]) -> (String, String) {
        let (s, v) = self.post(owner, "/v1/spaces", json!({"name": name})).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        let sid = v["id"].as_str().unwrap().to_owned();
        for m in members {
            let (s, v) = self
                .post(
                    owner,
                    &format!("/v1/spaces/{sid}/members"),
                    json!({"user_id": m}),
                )
                .await;
            assert_eq!(s, StatusCode::CREATED, "{v}");
        }
        let rooms = self.state.db.list_rooms(&sid).unwrap();
        (sid, rooms[0].id.clone())
    }
}

/// `{"kind", "id", "start", "end"}` for `label` (with its `#`) in `text`.
fn tag(text: &str, label: &str, kind: &str, id: &str) -> Value {
    let start = text.find(label).unwrap();
    json!({"kind": kind, "id": id, "start": start, "end": start + label.len()})
}

#[tokio::test]
async fn space_messages_tag_that_spaces_items_only() {
    let a = app().await;
    let (sid, rid) = a.space("alice", "Design", &["bob"]).await;
    let room_name = a.state.db.list_rooms(&sid).unwrap()[0].name.clone();
    let room_ref = format!("{sid}/{rid}");

    // Suggestions: members only; the room is there, no Spaces.
    let (s, v) = a.get("bob", &format!("/v1/refs?space_id={sid}&q=")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let items = v["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|i| i["kind"] == "room" && i["id"] == room_ref.as_str()),
        "{v}"
    );
    assert!(items.iter().all(|i| i["kind"] != "space"));
    assert_eq!(
        a.get("carol", &format!("/v1/refs?space_id={sid}")).await.0,
        StatusCode::NOT_FOUND
    );

    let path = format!("/v1/spaces/{sid}/rooms/{rid}/messages");
    let text = format!("  see #{room_name} now");
    let label = format!("#{room_name}");
    let (s, v) = a
        .post(
            "bob",
            &path,
            json!({"text": text, "refs": [tag(&text, &label, "room", &room_ref)]}),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    // Stored over the trimmed text.
    let stored = &v["refs"];
    assert_eq!(stored[0]["start"], 4, "{v}");
    assert_eq!(stored[0]["id"], room_ref.as_str());
    let (_, events) = a
        .get("alice", &format!("/v1/spaces/{sid}/rooms/{rid}/events"))
        .await;
    let last = events["events"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["refs"][0]["kind"], "room", "{last}");

    // A Space is never a ref in a Space; a stale name is refused.
    let text = "see #Design".to_owned();
    let (s, _) = a
        .post(
            "bob",
            &path,
            json!({"text": text, "refs": [tag(&text, "#Design", "space", &sid)]}),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let text = "see #elsewhere".to_owned();
    let (s, _) = a
        .post(
            "bob",
            &path,
            json!({"text": text, "refs": [tag(&text, "#elsewhere", "room", &room_ref)]}),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    // Malformed: 400.
    let (s, _) = a
        .post("bob", &path, json!({"text": "see it", "refs": [{"kind": "room", "id": room_ref, "start": 0, "end": 3}]}))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn chat_tags_granted_spaces_and_refuses_stale_ones() {
    let a = app().await;
    let (sid, _) = a.space("alice", "Design", &[]).await;
    let (ops, _) = a.space("carol", "Ops", &[]).await;
    let note = |text: &str, refs: Value| json!({"text": text, "save_note": true, "refs": refs});
    let text = "post to #Design please";
    let design = tag(text, "#Design", "space", &sid);

    // Before Metro in Chat's notice was shown, Spaces aren't in scope.
    let (s, v) = a
        .post(
            "alice",
            "/v1/chat/messages",
            note(text, json!([design.clone()])),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    let (s, _) = a
        .call(
            Method::PUT,
            "alice",
            "/v1/chat/spaces-access",
            Some(json!({"notice_shown": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = a.get("alice", "/v1/refs?q=des").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["items"][0]["kind"], "space", "{v}");
    assert_eq!(v["items"][0]["id"], sid.as_str());

    let (s, v) = a
        .post(
            "alice",
            "/v1/chat/messages",
            note(text, json!([design.clone()])),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let (_, events) = a.get("alice", "/v1/chat/events?after=0").await;
    let last = events["events"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["refs"][0]["id"], sid.as_str(), "{last}");

    // A Space one isn't in, and a renamed one, are refused, never retargeted.
    let text2 = "and #Ops";
    let (s, _) = a
        .post(
            "alice",
            "/v1/chat/messages",
            note(text2, json!([tag(text2, "#Ops", "space", &ops)])),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, v) = a
        .call(
            Method::PATCH,
            "alice",
            &format!("/v1/spaces/{sid}"),
            Some(json!({"name": "Design team"})),
        )
        .await;
    assert!(s.is_success(), "{s} {v}");
    let (s, _) = a
        .post("alice", "/v1/chat/messages", note(text, json!([design])))
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
}
