//! The agent browser over real HTTP: each person's own policy (default
//! approve, Chat opt-in off, per-Space overrides only by that person and
//! only where they're a member), the agent allowlist entry (opt-in), and
//! the desktop app's claim and result routes, which serve only the
//! person's own session.

use std::collections::HashMap;
use std::sync::Arc;

use metro_server::auth::{AuthFailure, AuthFuture, HumanAuth, UserIdentity};
use metro_server::db::Db;
use metro_server::{AppState, Config, Limits, router};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

const ALICE: &str = "alice-token";
const BOB: &str = "bob-token";
const CAROL: &str = "carol-token";
const HOST: &str = "bh_0123456789abcdef0123456789abcdef";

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

struct Server {
    base: String,
    http: reqwest::Client,
}

impl Server {
    async fn start() -> Self {
        let user = |id: &str| UserIdentity {
            id: id.to_owned(),
            actor: id.to_owned(),
        };
        let auth = FakeAuth(HashMap::from([
            (ALICE.to_owned(), user("alice")),
            (BOB.to_owned(), user("bob")),
            (CAROL.to_owned(), user("carol")),
        ]));
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model: None,
            limits: Limits::default(),
            org_admins: vec!["alice".to_owned()],
        };
        let state = AppState::new(config, Db::open_in_memory().unwrap(), Arc::new(auth))
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = router(state);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base,
            http: reqwest::Client::new(),
        }
    }

    async fn send(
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
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = req.send().await.unwrap();
        let status = res.status();
        let text = res.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn policy_is_each_persons_own_and_the_relay_serves_only_their_session() {
    let s = Server::start().await;
    // Defaults: Ask me, Chat off, no override, no app online.
    let (status, prefs) = s.send(Method::GET, BOB, "/v1/browser/prefs", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        prefs,
        json!({"personal_chat": false, "mode": "approve", "spaces": [], "online": false})
    );
    let (_, space) = s
        .send(
            Method::POST,
            ALICE,
            "/v1/spaces",
            Some(json!({"name": "lab"})),
        )
        .await;
    let sid = space["id"].as_str().unwrap().to_owned();
    let (status, _) = s
        .send(
            Method::POST,
            ALICE,
            &format!("/v1/spaces/{sid}/members"),
            Some(json!({"user_id": "bob"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    // The browser is opt-in for agents: listed, never a default.
    let (_, agents) = s
        .send(Method::GET, BOB, &format!("/v1/spaces/{sid}/agents"), None)
        .await;
    assert!(
        agents["tools"]
            .as_array()
            .unwrap()
            .contains(&json!("browser"))
    );
    assert!(
        !agents["default_tools"]
            .as_array()
            .unwrap()
            .contains(&json!("browser"))
    );
    assert!(
        !agents["agents"][0]["tools"]
            .as_array()
            .unwrap()
            .contains(&json!("browser"))
    );
    // Bob's own choices.
    let (status, prefs) = s
        .send(
            Method::PUT,
            BOB,
            "/v1/browser/prefs",
            Some(json!({"personal_chat": true, "mode": "allow"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (prefs["personal_chat"].clone(), prefs["mode"].clone()),
        (json!(true), json!("allow"))
    );
    let path = format!("/v1/browser/spaces/{sid}/policy");
    let (status, prefs) = s
        .send(Method::PUT, BOB, &path, Some(json!({"mode": "off"})))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(prefs["spaces"], json!([{"space_id": sid, "mode": "off"}]));
    // Nobody else sees or sets it; an outsider can't name the Space.
    let (_, alice) = s.send(Method::GET, ALICE, "/v1/browser/prefs", None).await;
    assert_eq!(alice["spaces"], json!([]));
    assert_eq!(alice["mode"], "approve");
    let (status, _) = s
        .send(Method::PUT, CAROL, &path, Some(json!({"mode": "allow"})))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for bad in [
        json!({}),
        json!({"mode": "classify"}),
        json!({"mode": "off", "x": 1}),
    ] {
        let (status, _) = s.send(Method::PUT, BOB, &path, Some(bad.clone())).await;
        assert!(status.is_client_error(), "{bad}: {status}");
    }
    // null inherits again.
    let (_, prefs) = s
        .send(Method::PUT, BOB, &path, Some(json!({"mode": null})))
        .await;
    assert_eq!(prefs["spaces"], json!([]));
    // Leaving drops an override.
    s.send(Method::PUT, BOB, &path, Some(json!({"mode": "off"})))
        .await;
    let (status, _) = s
        .send(Method::POST, BOB, &format!("/v1/spaces/{sid}/leave"), None)
        .await;
    assert!(status.is_success(), "{status}");
    let (_, prefs) = s.send(Method::GET, BOB, "/v1/browser/prefs", None).await;
    assert_eq!(prefs["spaces"], json!([]));

    // The app's relay: a host id of the right shape, nothing queued, and
    // results only for jobs that exist.
    let (status, _) = s
        .send(
            Method::POST,
            BOB,
            "/v1/browser/claim",
            Some(json!({"host": "nope"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = s
        .send(
            Method::POST,
            "nobody",
            "/v1/browser/claim",
            Some(json!({"host": HOST})),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let job = format!("/v1/browser/jobs/bj_{}/result", "0".repeat(32));
    let (status, _) = s
        .send(
            Method::POST,
            BOB,
            &job,
            Some(json!({"host": HOST, "ok": true, "response": {"v": 1}})),
        )
        .await;
    assert_eq!(status, StatusCode::GONE);
    let (status, _) = s
        .send(
            Method::POST,
            BOB,
            &job,
            Some(json!({"host": HOST, "ok": true})),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}
