//! Unread counts, read positions, mutes and notification preferences over
//! HTTP (`crate::notifications`).

use std::sync::Arc;

use metro_server::db::Db;
use metro_server::{AppState, Config, Limits, router};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};

const ALICE: &str = "alice-test-token-0000000000000";
const BOB: &str = "bob-test-token-000000000000000";
const CAROL: &str = "carol-test-token-00000000000000";

struct Server {
    http: Client,
    base: String,
}

impl Server {
    async fn start() -> Self {
        let users = json!({"alice": ALICE, "bob": BOB, "carol": CAROL}).to_string();
        let auth = metro_auth::Authenticator::from_lookup(move |name| {
            Ok((name == metro_auth::env::DEV_USERS).then(|| users.clone()))
        })
        .await
        .unwrap();
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model: None,
            limits: Limits::default(),
            org_admins: vec![],
        };
        let state = AppState::new(config, Db::open_in_memory().unwrap(), Arc::new(auth))
            .await
            .unwrap()
            .with_env_user_ids(["alice", "bob", "carol"].map(str::to_owned).to_vec());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        Self {
            http: Client::new(),
            base,
        }
    }

    async fn call(
        &self,
        method: Method,
        user: &str,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(user);
        if !body.is_null() {
            req = req.json(&body);
        }
        let r = req.send().await.unwrap();
        (r.status(), r.json().await.unwrap_or(Value::Null))
    }

    async fn ok(&self, method: Method, user: &str, path: &str, body: Value) -> Value {
        let (status, body) = self.call(method, user, path, body).await;
        assert!(status.is_success(), "{path}: {status} {body}");
        body
    }

    async fn summary(&self, user: &str, after: Option<&str>) -> Value {
        let path = match after {
            Some(c) => format!("/v1/notifications?after={c}"),
            None => "/v1/notifications".to_owned(),
        };
        self.ok(Method::GET, user, &path, Value::Null).await
    }

    async fn space(&self, user: &str, name: &str, members: &[&str]) -> String {
        let s = self
            .ok(Method::POST, user, "/v1/spaces", json!({"name": name}))
            .await;
        let id = s["id"].as_str().unwrap().to_owned();
        for m in members {
            self.ok(
                Method::POST,
                user,
                &format!("/v1/spaces/{id}/members"),
                json!({"user_id": m}),
            )
            .await;
        }
        id
    }

    async fn say(&self, user: &str, sid: &str, rid: &str, body: Value) -> i64 {
        let e = self
            .ok(
                Method::POST,
                user,
                &format!("/v1/spaces/{sid}/rooms/{rid}/messages"),
                body,
            )
            .await;
        e["id"].as_i64().unwrap_or_else(|| panic!("{e}"))
    }

    async fn mute(&self, user: &str, target: Value, muted: bool) -> StatusCode {
        self.call(
            Method::PUT,
            user,
            "/v1/notifications/mute",
            json!({"target": target, "muted": muted}),
        )
        .await
        .0
    }
}

fn space<'a>(summary: &'a Value, sid: &str) -> &'a Value {
    summary["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid)
        .unwrap_or_else(|| panic!("no {sid} in {summary}"))
}

fn room(summary: &Value, sid: &str, rid: &str) -> Value {
    space(summary, sid)["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == rid)
        .cloned()
        .unwrap_or(json!({"id": rid, "unread": 0, "mentions": 0, "muted": false}))
}

#[tokio::test]
async fn space_unread_mentions_read_positions_and_items() {
    let s = Server::start().await;
    let sid = s.space(ALICE, "Team", &["bob"]).await;
    let first = s.summary(BOB, None).await;
    assert_eq!(first["items"], json!([]), "no items without a cursor");
    let cursor = first["cursor"].as_str().unwrap().to_owned();
    assert_eq!(space(&first, &sid)["unread"], 0);

    // Alice's own message never counts for her; it counts for Bob.
    let plain = s
        .say(ALICE, &sid, "lobby", json!({"text": "  morning\n\nall  "}))
        .await;
    let named = s
        .say(
            ALICE,
            &sid,
            "lobby",
            json!({"text": "@bob look", "mentions": [{"kind": "user", "id": "bob"}],
                   "infer_text_mentions": false}),
        )
        .await;
    let mine = s.summary(ALICE, None).await;
    assert_eq!(space(&mine, &sid)["unread"], 0);

    let bob = s.summary(BOB, Some(&cursor)).await;
    assert_eq!(space(&bob, &sid)["unread"], 2);
    assert_eq!(space(&bob, &sid)["mentions"], 1);
    assert_eq!(
        room(&bob, &sid, "lobby"),
        json!({"id": "lobby", "unread": 2, "mentions": 1, "muted": false})
    );
    let items = bob["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["event_id"], plain);
    assert_eq!(items[0]["preview"], "morning all");
    assert_eq!(items[0]["context"], "Team › lobby");
    assert_eq!(items[0]["author"], "alice");
    assert_eq!(items[0]["mention"], false);
    assert_eq!(
        items[0]["place"],
        json!({"kind": "room", "space_id": sid, "room_id": "lobby"})
    );
    assert_eq!(items[1]["mention"], true);
    // The next read after the new cursor has nothing new.
    let again = s.summary(BOB, bob["cursor"].as_str()).await;
    assert_eq!(again["items"], json!([]));

    // Mentions only: the plain message is no longer notified.
    let prefs = s
        .ok(
            Method::PUT,
            BOB,
            "/v1/notifications/prefs",
            json!({"mode": "mentions", "sound": false}),
        )
        .await;
    assert_eq!(
        prefs,
        json!({"sound": false, "system": true, "mode": "mentions", "spaces": true, "dms": true, "chat": true})
    );
    let only = s.summary(BOB, Some(&cursor)).await;
    assert_eq!(
        only["items"].as_array().unwrap().len(),
        1,
        "{}",
        only["items"]
    );
    assert_eq!(only["items"][0]["event_id"], named);
    assert_eq!(only["prefs"]["mode"], "mentions");
    let (status, _) = s
        .call(
            Method::PUT,
            BOB,
            "/v1/notifications/prefs",
            json!({"mode": "loud"}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Reading through the first leaves one; reading back never moves it back.
    let read = format!("/v1/spaces/{sid}/rooms/lobby/read");
    s.ok(Method::PUT, BOB, &read, json!({"last_read": plain}))
        .await;
    assert_eq!(space(&s.summary(BOB, None).await, &sid)["unread"], 1);
    s.ok(Method::PUT, BOB, &read, json!({"last_read": named}))
        .await;
    s.ok(Method::PUT, BOB, &read, json!({"last_read": plain}))
        .await;
    let after = s.summary(BOB, Some(&cursor)).await;
    assert_eq!(space(&after, &sid)["unread"], 0);
    assert_eq!(after["items"], json!([]), "read on another device: no item");

    // Only an event of that room; outsiders get 404.
    let (status, _) = s
        .call(Method::PUT, BOB, &read, json!({"last_read": 999_999}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = s
        .call(Method::PUT, CAROL, &read, json!({"last_read": named}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let carol = s.summary(CAROL, Some(&cursor)).await;
    assert_eq!(carol["spaces"], json!([]));
    assert_eq!(carol["items"], json!([]));
    let (status, _) = s
        .call(Method::GET, BOB, "/v1/notifications?after=1.2", Value::Null)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn cursor_does_not_advance_for_someone_elses_private_streams() {
    let s = Server::start().await;
    let shared = s.space(ALICE, "Shared", &["carol"]).await;
    s.say(ALICE, &shared, "lobby", json!({"text": "visible"}))
        .await;
    let initial = s.summary(CAROL, None).await;
    let cursor = initial["cursor"].as_str().unwrap();

    let private = s.space(ALICE, "Private", &["bob"]).await;
    s.say(ALICE, &private, "lobby", json!({"text": "private room"}))
        .await;
    s.ok(
        Method::POST,
        ALICE,
        "/v1/chat/messages",
        json!({"text": "private note", "save_note": true}),
    )
    .await;
    s.ok(Method::GET, BOB, "/v1/me", Value::Null).await;
    let dm = s
        .ok(Method::POST, ALICE, "/v1/dms", json!({"user_id": "bob"}))
        .await;
    let dm_id = dm["id"].as_str().unwrap();
    s.ok(
        Method::POST,
        ALICE,
        &format!("/v1/dms/{dm_id}/messages"),
        json!({"text": "private DM"}),
    )
    .await;

    assert_eq!(s.summary(CAROL, Some(cursor)).await, initial);
    let visible = s
        .say(ALICE, &shared, "lobby", json!({"text": "visible again"}))
        .await;
    let next = s.summary(CAROL, Some(cursor)).await;
    assert_ne!(next["cursor"], initial["cursor"]);
    assert_eq!(next["items"].as_array().unwrap().len(), 1);
    assert_eq!(next["items"][0]["event_id"], visible);
}

#[tokio::test]
async fn replies_in_threads_count_as_mentions() {
    let s = Server::start().await;
    let sid = s.space(ALICE, "Team", &["bob"]).await;
    let anchor = s.say(ALICE, &sid, "lobby", json!({"text": "plan?"})).await;
    let thread = s
        .ok(
            Method::POST,
            BOB,
            &format!("/v1/spaces/{sid}/rooms/lobby/events/{anchor}/thread"),
            json!({}),
        )
        .await;
    let tid = thread["id"].as_str().unwrap().to_owned();
    s.say(
        BOB,
        &sid,
        &tid,
        json!({"text": "yes", "reply_to": anchor, "reply_to_agent": false}),
    )
    .await;
    let alice = s.summary(ALICE, None).await;
    assert_eq!(
        room(&alice, &sid, &tid),
        json!({"id": tid, "unread": 1, "mentions": 1, "muted": false})
    );
    assert_eq!(space(&alice, &sid)["mentions"], 1);
}

#[tokio::test]
async fn mutes_silence_rooms_spaces_and_dms_and_need_access() {
    let s = Server::start().await;
    let sid = s.space(ALICE, "Team", &["bob"]).await;
    let other = s
        .ok(
            Method::POST,
            ALICE,
            &format!("/v1/spaces/{sid}/rooms"),
            json!({"name": "random"}),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let cursor = s.summary(BOB, None).await["cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    s.say(ALICE, &sid, "lobby", json!({"text": "a"})).await;
    s.say(ALICE, &sid, &other, json!({"text": "b"})).await;

    let lobby = json!({"kind": "room", "space_id": sid, "room_id": "lobby"});
    assert_eq!(
        s.mute(BOB, lobby.clone(), true).await,
        StatusCode::NO_CONTENT
    );
    let bob = s.summary(BOB, Some(&cursor)).await;
    assert_eq!(
        room(&bob, &sid, "lobby"),
        json!({"id": "lobby", "unread": 1, "mentions": 0, "muted": true})
    );
    assert_eq!(
        space(&bob, &sid)["unread"],
        1,
        "the muted room isn't in the total"
    );
    let items = bob["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["place"]["room_id"], other.as_str());

    let whole = json!({"kind": "space", "space_id": sid});
    assert_eq!(
        s.mute(BOB, whole.clone(), true).await,
        StatusCode::NO_CONTENT
    );
    let bob = s.summary(BOB, Some(&cursor)).await;
    assert_eq!(
        (
            space(&bob, &sid)["unread"].clone(),
            space(&bob, &sid)["muted"].clone()
        ),
        (json!(0), json!(true))
    );
    assert_eq!(bob["items"], json!([]));
    assert_eq!(s.mute(BOB, whole, false).await, StatusCode::NO_CONTENT);
    assert_eq!(
        s.mute(BOB, lobby.clone(), false).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(space(&s.summary(BOB, None).await, &sid)["unread"], 2);

    // Nothing anyone can't read.
    assert_eq!(s.mute(CAROL, lobby, true).await, StatusCode::NOT_FOUND);
    assert_eq!(
        s.mute(CAROL, json!({"kind": "space", "space_id": sid}), true)
            .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        s.mute(
            BOB,
            json!({"kind": "room", "space_id": sid, "room_id": "nope"}),
            true
        )
        .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        s.mute(BOB, json!({"kind": "chat", "thread_id": "ct-nope"}), true)
            .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        s.mute(BOB, json!({"kind": "chat", "thread_id": null}), true)
            .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(s.summary(BOB, None).await["chat"]["muted"], true);

    // DMs: unread, items, mute; only participants.
    s.ok(Method::GET, CAROL, "/v1/me", Value::Null).await;
    let dm = s
        .ok(Method::POST, BOB, "/v1/dms", json!({"user_id": "carol"}))
        .await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    s.ok(
        Method::POST,
        CAROL,
        &format!("/v1/dms/{dm}/messages"),
        json!({"text": "hey bob"}),
    )
    .await;
    let bob = s.summary(BOB, Some(&cursor)).await;
    assert_eq!(bob["dms"], json!([{"id": dm, "unread": 1, "muted": false}]));
    let last = bob["items"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        (
            last["place"].clone(),
            last["author"].clone(),
            last["mention"].clone()
        ),
        (
            json!({"kind": "dm", "dm_id": dm}),
            json!("carol"),
            json!(true)
        )
    );
    assert_eq!(
        s.mute(ALICE, json!({"kind": "dm", "dm_id": dm}), true)
            .await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        s.mute(BOB, json!({"kind": "dm", "dm_id": dm}), true).await,
        StatusCode::NO_CONTENT
    );
    let bob = s.summary(BOB, Some(&cursor)).await;
    assert_eq!(bob["dms"], json!([{"id": dm, "unread": 1, "muted": true}]));
    assert!(
        bob["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["place"]["kind"] != "dm")
    );
}

#[tokio::test]
async fn leaving_and_removal_purge_and_rejoining_starts_fresh() {
    let s = Server::start().await;
    let sid = s.space(ALICE, "Team", &["bob"]).await;
    let first = s.say(ALICE, &sid, "lobby", json!({"text": "before"})).await;
    assert_eq!(
        s.mute(BOB, json!({"kind": "space", "space_id": sid}), true)
            .await,
        StatusCode::NO_CONTENT
    );
    s.ok(
        Method::PUT,
        BOB,
        &format!("/v1/spaces/{sid}/rooms/lobby/read"),
        json!({"last_read": first}),
    )
    .await;
    s.ok(
        Method::DELETE,
        ALICE,
        &format!("/v1/spaces/{sid}/members"),
        json!({"user_id": "bob"}),
    )
    .await;
    let cursor = s.summary(BOB, None).await;
    assert_eq!(cursor["spaces"], json!([]));
    s.say(ALICE, &sid, "lobby", json!({"text": "while away"}))
        .await;
    assert_eq!(
        s.summary(BOB, cursor["cursor"].as_str()).await["items"],
        json!([])
    );

    // Added again: the old mute is gone, and only later messages count.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    s.ok(
        Method::POST,
        ALICE,
        &format!("/v1/spaces/{sid}/members"),
        json!({"user_id": "bob"}),
    )
    .await;
    let bob = s.summary(BOB, None).await;
    assert_eq!(
        (
            space(&bob, &sid)["unread"].clone(),
            space(&bob, &sid)["muted"].clone()
        ),
        (json!(0), json!(false))
    );
    s.say(ALICE, &sid, "lobby", json!({"text": "welcome back"}))
        .await;
    assert_eq!(space(&s.summary(BOB, None).await, &sid)["unread"], 1);

    // Leaving purges too.
    assert_eq!(
        s.mute(
            BOB,
            json!({"kind": "room", "space_id": sid, "room_id": "lobby"}),
            true
        )
        .await,
        StatusCode::NO_CONTENT
    );
    s.ok(
        Method::POST,
        BOB,
        &format!("/v1/spaces/{sid}/leave"),
        json!({}),
    )
    .await;
    assert_eq!(
        s.mute(BOB, json!({"kind": "space", "space_id": sid}), false)
            .await,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn chat_read_positions_check_the_conversation() {
    let s = Server::start().await;
    let thread = s
        .ok(
            Method::POST,
            ALICE,
            "/v1/chat/threads",
            json!({"title": "Plans"}),
        )
        .await;
    let tid = thread["id"].as_str().unwrap().to_owned();
    let (status, _) = s
        .call(
            Method::PUT,
            ALICE,
            "/v1/chat/read",
            json!({"last_read": 1, "thread_id": "ct-nope"}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = s
        .call(
            Method::PUT,
            BOB,
            "/v1/chat/read",
            json!({"last_read": 1, "thread_id": tid}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another person's thread");
    let (status, _) = s
        .call(
            Method::PUT,
            ALICE,
            "/v1/chat/read",
            json!({"last_read": 424242}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let chat = s.summary(ALICE, None).await["chat"].clone();
    assert_eq!(
        chat,
        json!({"unread": 0, "muted": false, "total": 0, "threads": []})
    );
    assert_eq!(
        s.mute(ALICE, json!({"kind": "chat", "thread_id": tid}), true)
            .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        s.summary(ALICE, None).await["chat"]["threads"],
        json!([{"id": tid, "unread": 0, "muted": true}])
    );
    // Deleting the thread takes its mute with it.
    s.ok(
        Method::DELETE,
        ALICE,
        &format!("/v1/chat/threads/{tid}"),
        Value::Null,
    )
    .await;
    assert_eq!(s.summary(ALICE, None).await["chat"]["threads"], json!([]));
}
