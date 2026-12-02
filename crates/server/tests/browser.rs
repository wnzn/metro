//! The agent browser over real HTTP: each person's own policy (default
//! approve, Chat browser on, per-Space overrides only by that person and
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
    // Defaults: Ask every time, Chat browser on, no override or online app.
    let (status, prefs) = s.send(Method::GET, BOB, "/v1/browser/prefs", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        prefs,
        json!({"personal_chat": true, "mode": "approve", "local_sites": true, "local_sites_spaces": [], "local_sites_supported": true, "spaces": [], "online": false, "app_online": false, "status": "offline", "public_always_supported": true})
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
    // The catalogue, defaults and the built-in agent all include Browse in Web.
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
        agents["default_tools"]
            .as_array()
            .unwrap()
            .contains(&json!("browser"))
    );
    assert!(
        agents["agents"][0]["tools"]
            .as_array()
            .unwrap()
            .contains(&json!("browser"))
    );
    let (status, agent) = s
        .send(
            Method::POST,
            ALICE,
            &format!("/v1/spaces/{sid}/agents"),
            Some(json!({"name": "Scout", "handle": "scout", "description": "Looks things up."})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(agent["tools"], agents["default_tools"]);
    // Bob's own choices.
    let (status, prefs) = s
        .send(
            Method::PUT,
            BOB,
            "/v1/browser/prefs",
            Some(json!({"personal_chat": false, "mode": "allow"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (prefs["personal_chat"].clone(), prefs["mode"].clone()),
        (json!(false), json!("allow"))
    );
    let path = format!("/v1/browser/spaces/{sid}/policy");
    let (status, prefs) = s
        .send(Method::PUT, BOB, &path, Some(json!({"mode": "off"})))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(prefs["spaces"], json!([{"space_id": sid, "mode": "off"}]));
    let (status, prefs) = s
        .send(
            Method::PUT,
            BOB,
            &path,
            Some(json!({"mode": "public_always"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(prefs["mode"], "allow");
    assert_eq!(
        prefs["spaces"],
        json!([{"space_id": sid, "mode": "public_always"}])
    );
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

    // Local and Private Sites: on by default, the person's own, with a
    // Space override that inherits on null and goes when they leave.
    let (status, prefs) = s
        .send(
            Method::PUT,
            BOB,
            "/v1/browser/prefs",
            Some(json!({"local_sites": false})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(prefs["local_sites"], json!(false));
    // Other settings are untouched by it, and it by them.
    assert_eq!(
        (prefs["personal_chat"].clone(), prefs["mode"].clone()),
        (json!(false), json!("allow"))
    );
    let (_, prefs) = s
        .send(
            Method::PUT,
            BOB,
            "/v1/browser/prefs",
            Some(json!({"mode": "approve"})),
        )
        .await;
    assert_eq!(prefs["local_sites"], json!(false));
    let (_, alice) = s.send(Method::GET, ALICE, "/v1/browser/prefs", None).await;
    assert_eq!(alice["local_sites"], json!(true));
    let local = format!("/v1/browser/spaces/{sid}/local-sites");
    // Bob left already; he can't set an override for a Space he isn't in.
    let (status, _) = s
        .send(Method::PUT, BOB, &local, Some(json!({"local_sites": true})))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    s.send(
        Method::POST,
        ALICE,
        &format!("/v1/spaces/{sid}/members"),
        Some(json!({"user_id": "bob"})),
    )
    .await;
    let (status, prefs) = s
        .send(Method::PUT, BOB, &local, Some(json!({"local_sites": true})))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        prefs["local_sites_spaces"],
        json!([{"space_id": sid, "local_sites": true}])
    );
    assert_eq!(prefs["local_sites"], json!(false));
    let (status, _) = s
        .send(
            Method::PUT,
            CAROL,
            &local,
            Some(json!({"local_sites": false})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for bad in [
        json!({}),
        json!({"local_sites": "yes"}),
        json!({"local_sites": true, "x": 1}),
    ] {
        let (status, _) = s.send(Method::PUT, BOB, &local, Some(bad.clone())).await;
        assert!(status.is_client_error(), "{bad}: {status}");
    }
    let (_, prefs) = s
        .send(Method::PUT, BOB, &local, Some(json!({"local_sites": null})))
        .await;
    assert_eq!(prefs["local_sites_spaces"], json!([]));
    s.send(
        Method::PUT,
        BOB,
        &local,
        Some(json!({"local_sites": false})),
    )
    .await;
    s.send(Method::POST, BOB, &format!("/v1/spaces/{sid}/leave"), None)
        .await;
    let (_, prefs) = s.send(Method::GET, BOB, "/v1/browser/prefs", None).await;
    assert_eq!(prefs["local_sites_spaces"], json!([]));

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
    let (status, finished) = s
        .send(
            Method::POST,
            BOB,
            "/v1/browser/claim",
            Some(json!({"host": HOST, "public_always": true, "approved_runs": ["old-run"]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(finished, json!({"finished_runs": ["old-run"]}));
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

/// Claims the long poll of `token`'s app with `body`, in the background.
fn background_claim(s: &Server, token: &'static str, body: Value) -> tokio::task::JoinHandle<()> {
    let req = s
        .http
        .post(format!("{}/v1/browser/claim", s.base))
        .bearer_auth(token)
        .json(&body);
    tokio::spawn(async move {
        let _ = req.send().await;
    })
}

#[tokio::test]
async fn claims_say_whether_the_app_has_sites_and_can_browse_and_older_apps_still_claim() {
    let s = Server::start().await;
    // Each field is a boolean when present.
    for bad in [
        json!({"host": HOST, "configured": null}),
        json!({"host": HOST, "configured": "yes"}),
        json!({"host": HOST, "supported": 1}),
        json!({"host": HOST, "supported": null}),
        json!({"host": HOST, "public_always": null}),
        json!({"host": HOST, "local_sites": null}),
        json!({"host": HOST, "local_sites": "yes"}),
        json!({"host": HOST, "configured": true, "extra": true}),
    ] {
        let (status, _) = s
            .send(Method::POST, BOB, "/v1/browser/claim", Some(bad.clone()))
            .await;
        assert!(status.is_client_error(), "{bad}: {status}");
    }
    let server = &s;
    let prefs = |token| async move {
        let (_, p) = server
            .send(Method::GET, token, "/v1/browser/prefs", None)
            .await;
        (
            p["online"].clone(),
            p["app_online"].clone(),
            p["status"].clone(),
        )
    };
    let wait = || tokio::time::sleep(std::time::Duration::from_millis(200));
    assert_eq!(
        prefs(BOB).await,
        (json!(false), json!(false), json!("offline"))
    );
    // An app that can't browse there: online, never ready.
    let poll = background_claim(
        &s,
        BOB,
        json!({"host": HOST, "configured": true, "supported": false}),
    );
    wait().await;
    assert_eq!(
        prefs(BOB).await,
        (json!(false), json!(true), json!("unsupported"))
    );
    poll.abort();
    // One without sites.
    let poll = background_claim(
        &s,
        BOB,
        json!({"host": HOST, "configured": false, "supported": true}),
    );
    wait().await;
    assert_eq!(
        prefs(BOB).await,
        (json!(false), json!(true), json!("no_sites"))
    );
    poll.abort();
    // A new desktop does not require or report saved sites.
    let poll = background_claim(
        &s,
        BOB,
        json!({"host": HOST, "configured": true, "supported": true, "public_always": true}),
    );
    wait().await;
    assert_eq!(prefs(BOB).await, (json!(true), json!(true), json!("ready")));
    poll.abort();
    // An older app that omits both claimed only when it could browse.
    let poll = background_claim(&s, CAROL, json!({"host": HOST}));
    wait().await;
    assert_eq!(
        prefs(CAROL).await,
        (json!(true), json!(true), json!("ready"))
    );
    poll.abort();
    // Nobody else's app counts.
    assert_eq!(
        prefs(ALICE).await,
        (json!(false), json!(false), json!("offline"))
    );
}
