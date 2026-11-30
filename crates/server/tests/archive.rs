//! A person's own archive: `GET /v1/archive`, `PUT|DELETE
//! /v1/archive/{kind}/{id}`, the `archived` flag in lists, access checks,
//! unarchive on a new message, and purges on leaving and deletion.

use std::sync::Arc;
use std::time::Duration;

use metro_server::auth::{AuthFailure, AuthFuture, HumanAuth, UserIdentity};
use metro_server::db::Db;
use metro_server::{AppState, Config, Limits, router};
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

struct H {
    base: String,
    http: reqwest::Client,
    _dir: tempfile::TempDir,
}

impl H {
    async fn start() -> Self {
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model: None,
            limits: Limits {
                agent_timeout: Duration::from_secs(20),
                ..Limits::default()
            },
            org_admins: vec!["carol".into()],
        };
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("metro.sqlite3")).unwrap();
        let state = AppState::new(config, db, Arc::new(FakeAuth)).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        Self {
            base,
            http: reqwest::Client::new(),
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

    async fn ok(&self, method: Method, who: &str, path: &str, body: Option<Value>) -> Value {
        let (s, v) = self.req(method, who, path, body).await;
        assert!(s.is_success(), "{path}: {s} {v}");
        v
    }

    async fn archive(&self, who: &str, kind: &str, id: &str) -> StatusCode {
        self.req(Method::PUT, who, &format!("/v1/archive/{kind}/{id}"), None)
            .await
            .0
    }

    async fn items(&self, who: &str) -> Vec<Value> {
        self.ok(Method::GET, who, "/v1/archive", None).await["items"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn flag(&self, who: &str, path: &str, key: &str, id: &str) -> Value {
        let v = self.ok(Method::GET, who, path, None).await;
        v[key]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == id)
            .unwrap_or_else(|| panic!("{id} not in {v}"))["archived"]
            .clone()
    }
}

/// A Space of alice with bob, and a reply thread in its lobby.
async fn setup(h: &H) -> (String, String) {
    let s = h
        .ok(
            Method::POST,
            "alice",
            "/v1/spaces",
            Some(json!({"name": "Team"})),
        )
        .await;
    let sid = s["id"].as_str().unwrap().to_owned();
    h.ok(
        Method::POST,
        "alice",
        &format!("/v1/spaces/{sid}/members"),
        Some(json!({"user_id": "bob"})),
    )
    .await;
    let m = h
        .ok(
            Method::POST,
            "bob",
            &format!("/v1/spaces/{sid}/rooms/lobby/messages"),
            Some(json!({"text": "hi"})),
        )
        .await;
    let eid = m["id"].as_i64().unwrap();
    let t = h
        .ok(
            Method::POST,
            "bob",
            &format!("/v1/spaces/{sid}/rooms/lobby/events/{eid}/thread"),
            Some(json!({})),
        )
        .await;
    (sid, t["id"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn archive_is_per_person_and_shows_in_lists() {
    let h = H::start().await;
    let (sid, tid) = setup(&h).await;
    let ct = h
        .ok(
            Method::POST,
            "alice",
            "/v1/chat/threads",
            Some(json!({"title": "Notes"})),
        )
        .await;
    let ctid = ct["id"].as_str().unwrap().to_owned();
    let page = h
        .ok(
            Method::POST,
            "alice",
            "/v1/pages",
            Some(json!({"scope": "space", "space_id": sid,
                "source": "export default <Page title=\"P\"><Text>x</Text></Page>"})),
        )
        .await;
    let pid = page["id"].as_str().unwrap().to_owned();

    for (kind, id) in [
        ("space", &sid),
        ("thread", &tid),
        ("chat_thread", &ctid),
        ("page", &pid),
    ] {
        assert_eq!(h.archive("alice", kind, id).await, StatusCode::NO_CONTENT);
        // Idempotent.
        assert_eq!(h.archive("alice", kind, id).await, StatusCode::NO_CONTENT);
    }
    let items = h.items("alice").await;
    assert_eq!(items.len(), 4, "{items:?}");
    let thread = items.iter().find(|i| i["kind"] == "thread").unwrap();
    assert_eq!(thread["id"], tid.as_str());
    assert_eq!(thread["space_id"], sid.as_str());
    assert_eq!(thread["space_name"], "Team");
    assert_eq!(thread["parent_room_id"], "lobby");
    assert!(thread["archived_at"].is_string());
    let space = items.iter().find(|i| i["kind"] == "space").unwrap();
    assert_eq!(space["name"], "Team");
    let ctitem = items.iter().find(|i| i["kind"] == "chat_thread").unwrap();
    assert_eq!(ctitem["name"], "Notes");
    assert!(ctitem["space_id"].is_null());
    let pitem = items.iter().find(|i| i["kind"] == "page").unwrap();
    assert_eq!(pitem["name"], "P");
    assert_eq!(pitem["space_name"], "Team");

    // Lists say so, for alice only.
    assert_eq!(h.flag("alice", "/v1/spaces", "spaces", &sid).await, true);
    assert_eq!(h.flag("bob", "/v1/spaces", "spaces", &sid).await, false);
    let rooms = format!("/v1/spaces/{sid}/rooms");
    assert_eq!(h.flag("alice", &rooms, "rooms", &tid).await, true);
    assert_eq!(h.flag("alice", &rooms, "rooms", "lobby").await, false);
    assert_eq!(h.flag("bob", &rooms, "rooms", &tid).await, false);
    assert_eq!(
        h.flag("alice", "/v1/chat/threads", "threads", &ctid).await,
        true
    );
    assert_eq!(h.flag("alice", "/v1/pages", "pages", &pid).await, true);
    assert_eq!(h.flag("bob", "/v1/pages", "pages", &pid).await, false);
    assert!(h.items("bob").await.is_empty());

    // Unarchive: 204, idempotent, only the caller's own row.
    let (s, _) = h
        .req(
            Method::DELETE,
            "bob",
            &format!("/v1/archive/space/{sid}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = h
        .req(
            Method::DELETE,
            "carol",
            &format!("/v1/archive/space/{sid}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = h
        .req(
            Method::DELETE,
            "bob",
            &format!("/v1/archive/space/{sid}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(h.flag("alice", "/v1/spaces", "spaces", &sid).await, true);
    for _ in 0..2 {
        let (s, _) = h
            .req(
                Method::DELETE,
                "alice",
                &format!("/v1/archive/space/{sid}"),
                None,
            )
            .await;
        assert_eq!(s, StatusCode::NO_CONTENT);
    }
    assert_eq!(h.flag("alice", "/v1/spaces", "spaces", &sid).await, false);
    assert_eq!(h.items("alice").await.len(), 3);
}

#[tokio::test]
async fn archiving_needs_read_access() {
    let h = H::start().await;
    let (sid, tid) = setup(&h).await;
    let ct = h
        .ok(Method::POST, "alice", "/v1/chat/threads", Some(json!({})))
        .await;
    let ctid = ct["id"].as_str().unwrap();
    let mine = h
        .ok(
            Method::POST,
            "alice",
            "/v1/pages",
            Some(json!({"scope": "personal",
                "source": "export default <Page title=\"Mine\"><Text>x</Text></Page>"})),
        )
        .await;
    let pid = mine["id"].as_str().unwrap();
    // Outsiders, someone else's Chat thread or personal page, mismatched
    // room and thread kinds, and unknown ids: all 404.
    for (who, kind, id) in [
        ("carol", "space", sid.as_str()),
        ("carol", "thread", tid.as_str()),
        ("carol", "room", "lobby"),
        ("bob", "chat_thread", ctid),
        ("bob", "page", pid),
        ("alice", "thread", "lobby"),
        ("alice", "room", tid.as_str()),
        ("alice", "room", "no-such-room"),
        ("alice", "space", "s-nope"),
        ("alice", "page", "BAD id"),
    ] {
        assert_eq!(
            h.archive(who, kind, id).await,
            StatusCode::NOT_FOUND,
            "{who} {kind} {id}"
        );
    }
    // Read access is enough: Bob is a member, not the owner.
    assert_eq!(
        h.archive("bob", "room", "lobby").await,
        StatusCode::NO_CONTENT
    );
    let items = h.items("bob").await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["kind"], "room");
    assert_eq!(items[0]["id"], "lobby");
    assert_eq!(items[0]["space_id"], sid.as_str());
    let rooms = format!("/v1/spaces/{sid}/rooms");
    assert_eq!(h.flag("bob", &rooms, "rooms", "lobby").await, true);
    assert_eq!(h.flag("alice", &rooms, "rooms", "lobby").await, false);
    // `?space_id=` narrows a thread lookup; a wrong Space is 404.
    let (s, _) = h
        .req(
            Method::PUT,
            "bob",
            &format!("/v1/archive/thread/{tid}?space_id=s-other"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = h
        .req(
            Method::PUT,
            "bob",
            &format!("/v1/archive/thread/{tid}?space_id={sid}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    // Unarchiving rechecks access too: 404 for outsiders and unknown ids.
    for (who, kind, id) in [
        ("carol", "thread", tid.as_str()),
        ("carol", "room", "lobby"),
        ("carol", "space", sid.as_str()),
        ("bob", "chat_thread", ctid),
        ("alice", "space", "s-nope"),
    ] {
        let (s, _) = h
            .req(
                Method::DELETE,
                who,
                &format!("/v1/archive/{kind}/{id}"),
                None,
            )
            .await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{who} {kind} {id}");
    }
    let (s, _) = h
        .req(Method::DELETE, "bob", "/v1/archive/room/lobby", None)
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(h.flag("bob", &rooms, "rooms", "lobby").await, false);
    let (s, _) = h
        .req(
            Method::DELETE,
            "bob",
            &format!("/v1/archive/thread/{tid}?space_id={sid}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(h.items("carol").await.is_empty());
}

#[tokio::test]
async fn a_new_message_unarchives_and_leaving_or_deleting_purges() {
    let h = H::start().await;
    let (sid, tid) = setup(&h).await;
    for who in ["alice", "bob"] {
        assert_eq!(h.archive(who, "thread", &tid).await, StatusCode::NO_CONTENT);
        assert_eq!(h.archive(who, "space", &sid).await, StatusCode::NO_CONTENT);
    }
    // A message in the thread brings it back for everyone who archived it.
    h.ok(
        Method::POST,
        "bob",
        &format!("/v1/spaces/{sid}/rooms/{tid}/messages"),
        Some(json!({"text": "back"})),
    )
    .await;
    let rooms = format!("/v1/spaces/{sid}/rooms");
    for who in ["alice", "bob"] {
        assert_eq!(h.flag(who, &rooms, "rooms", &tid).await, false);
        // The Space stays archived.
        assert_eq!(h.flag(who, "/v1/spaces", "spaces", &sid).await, true);
    }

    // A Chat thread message brings back the Chat thread.
    let ct = h
        .ok(Method::POST, "alice", "/v1/chat/threads", Some(json!({})))
        .await;
    let ctid = ct["id"].as_str().unwrap().to_owned();
    assert_eq!(
        h.archive("alice", "chat_thread", &ctid).await,
        StatusCode::NO_CONTENT
    );
    h.ok(
        Method::POST,
        "alice",
        &format!("/v1/chat/messages?thread={ctid}"),
        Some(json!({"text": "note", "save_note": true})),
    )
    .await;
    assert_eq!(
        h.flag("alice", "/v1/chat/threads", "threads", &ctid).await,
        false
    );

    // Deleting a Chat thread drops its row.
    assert_eq!(
        h.archive("alice", "chat_thread", &ctid).await,
        StatusCode::NO_CONTENT
    );
    h.ok(
        Method::DELETE,
        "alice",
        &format!("/v1/chat/threads/{ctid}"),
        None,
    )
    .await;
    assert!(
        !h.items("alice")
            .await
            .iter()
            .any(|i| i["kind"] == "chat_thread")
    );

    // Leaving drops bob's rows for the Space.
    h.ok(
        Method::POST,
        "bob",
        &format!("/v1/spaces/{sid}/leave"),
        Some(json!({})),
    )
    .await;
    assert!(h.items("bob").await.is_empty());

    // A soft-deleted page leaves the archive.
    let page = h
        .ok(
            Method::POST,
            "alice",
            "/v1/pages",
            Some(json!({"scope": "space", "space_id": sid,
                "source": "export default <Page title=\"P\"><Text>x</Text></Page>"})),
        )
        .await;
    let pid = page["id"].as_str().unwrap();
    assert_eq!(
        h.archive("alice", "page", pid).await,
        StatusCode::NO_CONTENT
    );
    h.ok(Method::DELETE, "alice", &format!("/v1/pages/{pid}"), None)
        .await;
    assert!(!h.items("alice").await.iter().any(|i| i["kind"] == "page"));

    // Deleting the Space drops every row of it and its threads.
    assert_eq!(
        h.archive("alice", "thread", &tid).await,
        StatusCode::NO_CONTENT
    );
    let (s, v) = h
        .req(
            Method::DELETE,
            "alice",
            &format!("/v1/spaces/{sid}"),
            Some(json!({"confirm_name": "Team"})),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    assert!(h.items("alice").await.is_empty());
}
