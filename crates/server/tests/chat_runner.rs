//! A personal Chat's own runner over real HTTP with a scripted runner: who
//! may attach what, revision guards, the folder (with other people's folders
//! on the same runner), and what moves or removes an attachment.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use metro_server::auth::{AuthFailure, AuthFuture, HumanAuth, UserIdentity};
use metro_server::db::Db;
use metro_server::{AppState, Config, Limits, router};
use reqwest::StatusCode;
use serde_json::{Value, json};

const ALICE: &str = "alice-token";
const BOB: &str = "bob-token";
const CAROL: &str = "carol-token";
const PROTOCOL: &str = "X-Metro-Runner-Protocol";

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
    _dir: tempfile::TempDir,
    db_path: std::path::PathBuf,
    base: String,
    http: reqwest::Client,
}

impl Server {
    async fn start() -> Self {
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            db_path: ":memory:".into(),
            model: None,
            limits: Limits {
                claim_timeout: Duration::from_secs(3),
                run_timeout: Duration::from_secs(5),
                ..Limits::default()
            },
            org_admins: vec!["carol".to_owned()],
        };
        let user = |id: &str, actor: &str| UserIdentity {
            id: id.to_owned(),
            actor: actor.to_owned(),
        };
        let auth = Arc::new(FakeAuth(HashMap::from([
            (ALICE.to_owned(), user("alice", "Alice")),
            (BOB.to_owned(), user("bob", "Bob")),
            (CAROL.to_owned(), user("carol", "Carol")),
        ])));
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("metro.db");
        let state = AppState::new(config, Db::open(&db_path).unwrap(), auth)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        Self {
            _dir: dir,
            db_path,
            base,
            http: reqwest::Client::new(),
        }
    }

    /// A second connection to the same database, for facts only it holds.
    fn conn(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(&self.db_path).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c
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
            .bearer_auth(token);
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

    async fn space(&self, token: &str, name: &str) -> String {
        let (status, space) = self.post(token, "/v1/spaces", json!({"name": name})).await;
        assert_eq!(status, StatusCode::CREATED, "{space}");
        space["id"].as_str().unwrap().to_owned()
    }

    async fn register(
        &self,
        token: &str,
        name: &str,
        visibility: &str,
        built_in: bool,
    ) -> (String, String) {
        let (status, body) = self
            .post(
                token,
                "/v1/runners",
                json!({"name": name, "visibility": visibility, "built_in": built_in}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        (
            body["runner"]["id"].as_str().unwrap().to_owned(),
            body["token"].as_str().unwrap().to_owned(),
        )
    }

    async fn attach(&self, owner: &str, space: &str, runner: &str) {
        let (status, body) = self
            .post(
                owner,
                &format!("/v1/spaces/{space}/runner/attach-if-empty"),
                json!({"runner_id": runner}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn snapshot(&self, user: &str, sid: &str) -> Value {
        let (status, body) = self.get(user, &format!("/v1/spaces/{sid}/runner")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// One claim by a runner that sends `features` (or an empty body).
    async fn claim_once(&self, runner: &str, features: Option<&[&str]>) -> (StatusCode, Value) {
        let body = features.map_or(json!({}), |f| json!({"runner": {"features": f}}));
        let r = self
            .http
            .post(format!("{}/v1/runner/claim", self.base))
            .bearer_auth(runner)
            .header(PROTOCOL, "2")
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = r.status();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn claim(&self, runner: &str, features: Option<&[&str]>) -> Value {
        for _ in 0..300 {
            match self.claim_once(runner, features).await {
                (StatusCode::OK, job) => return job,
                (StatusCode::NO_CONTENT, _) => tokio::time::sleep(Duration::from_millis(20)).await,
                (other, body) => panic!("claim returned {other}: {body}"),
            }
        }
        panic!("no job to claim");
    }

    async fn answer(&self, runner: &str, job: &Value, ok: bool, output: &str) {
        let id = job["id"].as_str().unwrap();
        let r = self
            .http
            .post(format!("{}/v1/runner/jobs/{id}/result", self.base))
            .bearer_auth(runner)
            .header(PROTOCOL, "2")
            .json(&json!({"ok": ok, "output": output}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    /// Choose `folder` for `sid` while a scripted runner answers the check.
    async fn choose(
        self: &Arc<Self>,
        owner: &str,
        sid: &str,
        runner_token: &str,
        folder: &str,
        revision: &Value,
        reply: (bool, Value),
    ) -> ((StatusCode, Value), Value) {
        let (me, owner, sid, folder, revision) = (
            self.clone(),
            owner.to_owned(),
            sid.to_owned(),
            folder.to_owned(),
            revision.clone(),
        );
        let request = tokio::spawn(async move {
            me.post(
                &owner,
                &format!("/v1/spaces/{sid}/runner/folder"),
                json!({"folder": folder, "assignment_revision": revision}),
            )
            .await
        });
        let job = self.claim(runner_token, Some(&["folders_v1"])).await;
        self.answer(runner_token, &job, reply.0, &reply.1.to_string())
            .await;
        (request.await.unwrap(), job)
    }
}

/// The runner reports `folders_v1` once, as a real one does in every claim.
async fn announce(s: &Server, token: &str) {
    assert_eq!(
        s.claim_once(token, Some(&["folders_v1"])).await.0,
        StatusCode::NO_CONTENT
    );
}

impl Server {
    async fn chat(&self, user: &str) -> Value {
        let (status, body) = self.get(user, "/v1/chat/runner").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn chat_attach(&self, user: &str, runner: &str, revision: Value) -> (StatusCode, Value) {
        self.post(
            user,
            "/v1/chat/runner/attach",
            json!({"runner_id": runner, "assignment_revision": revision}),
        )
        .await
    }

    /// Choose the Chat's folder while a scripted runner answers the check.
    async fn chat_choose(
        self: &Arc<Self>,
        user: &str,
        runner_token: &str,
        folder: &str,
        reply: (bool, Value),
    ) -> ((StatusCode, Value), Value) {
        let revision = self.chat(user).await["assignment_revision"].clone();
        let (me, user, folder) = (self.clone(), user.to_owned(), folder.to_owned());
        let request = tokio::spawn(async move {
            me.post(
                &user,
                "/v1/chat/runner/folder",
                json!({"folder": folder, "assignment_revision": revision}),
            )
            .await
        });
        let job = self.claim(runner_token, Some(&["folders_v1"])).await;
        self.answer(runner_token, &job, reply.0, &reply.1.to_string())
            .await;
        (request.await.unwrap(), job)
    }
}

#[tokio::test]
async fn only_your_own_personal_runner_or_an_organization_one_attaches_to_your_chat() {
    let s = Arc::new(Server::start().await);
    let (mine, _) = s.register(ALICE, "Laptop", "personal", false).await;
    let (bobs, _) = s.register(BOB, "Bob's", "personal", false).await;
    let (org, _) = s.register(CAROL, "Shared", "organization", false).await;

    // Nothing yet: no runner, revision 0.
    let empty = s.chat(ALICE).await;
    assert_eq!(empty["runner"], Value::Null);
    assert_eq!(empty["assignment_revision"], "0");
    // Someone else's personal runner doesn't exist for you; neither does a
    // made-up one.
    for id in [bobs.as_str(), "rn-nope"] {
        let (status, _) = s.chat_attach(ALICE, id, Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id}");
    }
    assert_eq!(s.chat(ALICE).await["assignment_revision"], "0");

    let (status, body) = s.chat_attach(ALICE, &mine, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["runner"]["id"], mine.as_str());
    assert_eq!(body["assignment_revision"], "1");
    assert_eq!(body["folder"], json!({"custom": false}));
    // Your Chat is yours alone: Bob's is empty, and he sees nothing of it.
    assert_eq!(s.chat(BOB).await["runner"], Value::Null);

    // `null` attaches only while empty; the same runner changes nothing.
    let (status, body) = s.chat_attach(ALICE, &org, Value::Null).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("runner_present"))
    );
    let (status, body) = s.chat_attach(ALICE, &mine, json!("1")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["assignment_revision"], "1");
    // Replacing needs the current revision, and it moves it.
    let (status, _) = s.chat_attach(ALICE, &org, json!("0")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = s.chat_attach(ALICE, &org, json!("01")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = s.chat_attach(ALICE, &org, json!("1")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["runner"]["id"], org.as_str());
    assert_eq!(body["runner"]["visibility"], "organization");
    assert_eq!(body["assignment_revision"], "2");
    // Anyone may attach an organization runner to their own Chat; the admin
    // who manages it gets no access to the Chats, only a count.
    let (status, _) = s.chat_attach(BOB, &org, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let (status, view) = s
        .get(CAROL, &format!("/v1/runners/{org}/shell-policy"))
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["chats"], 2);
    assert!(!view.to_string().contains("c-"), "{view}");

    // A Space and a Chat on one runner don't hide each other.
    assert_eq!(s.chat(ALICE).await["runner"]["id"], org.as_str());
}

#[tokio::test]
async fn the_chats_folder_is_checked_against_everyone_elses_on_the_same_runner() {
    let s = Arc::new(Server::start().await);
    let space = s.space(ALICE, "Project").await;
    let (org, ot) = s.register(CAROL, "Shared", "organization", false).await;
    let (status, _) = s
        .post(
            ALICE,
            &format!("/v1/spaces/{space}/runner/attach-if-empty"),
            json!({"runner_id": org}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    for who in [ALICE, BOB] {
        let (status, body) = s.chat_attach(who, &org, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    announce(&s, &ot).await;

    // The Space owner's folder first.
    let rev = s.snapshot(ALICE, &space).await["assignment_revision"].clone();
    let ((status, body), _) = s
        .choose(
            ALICE,
            &space,
            &ot,
            "/srv/a",
            &rev,
            (true, json!({"folder": "/srv/a"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Alice's Chat: the check carries the Space's folder; the runner says ok.
    let ((status, body), job) = s
        .chat_choose(
            ALICE,
            &ot,
            "/srv/chat-alice",
            (true, json!({"folder": "/srv/chat-alice"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(job["tool"], "folder.check");
    assert!(job["space_id"].as_str().unwrap().starts_with("c-"));
    assert_eq!(
        job["arguments"]["others"],
        json!([{"scope": space, "folder": "/srv/a"}])
    );
    let alice_view = s.chat(ALICE).await;
    assert_eq!(
        alice_view["folder"],
        json!({"custom": true, "path": "/srv/chat-alice"})
    );
    assert_eq!(alice_view["assignment_revision"], "2");

    // Bob's Chat on the same runner: the runner is told every other folder
    // (a different person's Chat and a Space he isn't in), refuses an overlap,
    // and he's told nothing about whose it is.
    let ((status, body), job) = s
        .chat_choose(
            BOB,
            &ot,
            "/srv/chat-alice/inner",
            (
                false,
                json!({"code": "folder_overlaps",
                       "message": "That folder is the same as, inside or around another folder on this runner."}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "folder_overlaps");
    let mut others: Vec<String> = job["arguments"]["others"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["folder"].as_str().unwrap().to_owned())
        .collect();
    others.sort();
    assert_eq!(others, ["/srv/a", "/srv/chat-alice"]);
    assert!(
        !body.to_string().contains("alice") && !body.to_string().contains(&space),
        "{body}"
    );
    assert_eq!(s.chat(BOB).await["folder"], json!({"custom": false}));
    // A stale revision does nothing.
    let (status, _) = s
        .post(
            ALICE,
            "/v1/chat/runner/folder",
            json!({"folder": "/y", "assignment_revision": "1"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // Browsing works for the Chat's owner, and needs a runner.
    let (status, body) = s
        .post(CAROL, "/v1/chat/runner/folders/browse", json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "runner_not_configured");
}

#[tokio::test]
async fn detaching_replacing_deleting_or_rotating_moves_the_chats_assignment() {
    let s = Arc::new(Server::start().await);
    let (r1, t1) = s.register(ALICE, "One", "personal", false).await;
    let (r2, _) = s.register(ALICE, "Two", "personal", false).await;
    let (status, _) = s.chat_attach(ALICE, &r1, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    announce(&s, &t1).await;
    let ((status, body), _) = s
        .chat_choose(ALICE, &t1, "/p/chat", (true, json!({"folder": "/p/chat"})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rev = s.chat(ALICE).await["assignment_revision"].clone();
    assert_eq!(rev, "2");

    // Detach: guarded, removes the folder, moves the revision, and a second
    // detach has nothing to do.
    let (status, _) = s
        .post(
            ALICE,
            "/v1/chat/runner/detach",
            json!({"assignment_revision": "1"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = s
        .post(
            ALICE,
            "/v1/chat/runner/detach",
            json!({"assignment_revision": rev}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["runner"], Value::Null);
    assert_eq!(body["folder"], json!({"custom": false}));
    assert_eq!(body["assignment_revision"], "3");
    let kept: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM scope_folders", [], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 0);
    let (status, _) = s
        .post(
            ALICE,
            "/v1/chat/runner/detach",
            json!({"assignment_revision": "3"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = s
        .post(
            ALICE,
            "/v1/chat/runner/folder",
            json!({"folder": "/x", "assignment_revision": "3"}),
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("runner_not_configured"))
    );

    // Replacing drops the folder of the one before; a token rotation keeps
    // the folder and moves the revision; deleting the runner detaches.
    let (status, _) = s.chat_attach(ALICE, &r1, json!("3")).await;
    assert_eq!(status, StatusCode::OK);
    let ((status, _), _) = s
        .chat_choose(ALICE, &t1, "/p/chat", (true, json!({"folder": "/p/chat"})))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = s.chat_attach(ALICE, &r2, json!("5")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["folder"], json!({"custom": false}));
    let (status, _) = s.chat_attach(ALICE, &r1, json!("6")).await;
    assert_eq!(status, StatusCode::OK);
    let ((status, _), _) = s
        .chat_choose(ALICE, &t1, "/p/chat", (true, json!({"folder": "/p/chat"})))
        .await;
    assert_eq!(status, StatusCode::OK);
    let before = s.chat(ALICE).await["assignment_revision"].clone();
    let (status, _) = s
        .post(ALICE, &format!("/v1/runners/{r1}/token"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);
    let after = s.chat(ALICE).await;
    assert_ne!(after["assignment_revision"], before);
    assert_eq!(
        after["folder"]["path"], "/p/chat",
        "a rotation keeps the folder"
    );
    let (status, _) = s
        .send(
            reqwest::Method::DELETE,
            ALICE,
            &format!("/v1/runners/{r1}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let gone = s.chat(ALICE).await;
    assert_eq!(gone["runner"], Value::Null);
    assert_eq!(gone["folder"], json!({"custom": false}));
    assert_ne!(gone["assignment_revision"], after["assignment_revision"]);
}

#[tokio::test]
async fn a_chat_counts_as_an_attachment_for_the_built_in_runners_exactly_one_rule() {
    let s = Arc::new(Server::start().await);
    let space = s.space(ALICE, "Only").await;
    let (bi, _) = s.register(ALICE, "This computer", "personal", true).await;
    s.attach(ALICE, &space, &bi).await;
    let (status, _) = s
        .send(
            reqwest::Method::PUT,
            ALICE,
            &format!("/v1/runners/{bi}/shell-policy"),
            Some(json!({"shell_mode": "allow", "approver": "owner"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let policy = |v: &Value| {
        (
            v["shell"]["effective_mode"].clone(),
            v["shell"]["downgraded_reason"].clone(),
        )
    };
    assert_eq!(policy(&s.snapshot(ALICE, &space).await).0, "allow");
    // One Space and a Chat: `allow` becomes `approve`.
    let (status, _) = s.chat_attach(ALICE, &bi, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let (mode, why) = policy(&s.snapshot(ALICE, &space).await);
    assert_eq!(
        (mode, why),
        (json!("approve"), json!("built_in_multiple_spaces"))
    );
    let (_, view) = s
        .get(ALICE, &format!("/v1/runners/{bi}/shell-policy"))
        .await;
    assert_eq!(view["chats"], 1);
}

#[tokio::test]
async fn a_chat_works_in_its_default_folder_until_its_owner_chooses_one_and_use_default_goes_back()
{
    let s = Arc::new(Server::start().await);
    let (rid, rt) = s.register(ALICE, "Laptop", "personal", false).await;
    let (status, _) = s.chat_attach(ALICE, &rid, Value::Null).await;
    assert_eq!(status, StatusCode::OK);

    // A runner that never said it serves folders gets no Chat job and Chat
    // has no tools yet; one that does, serves the Chat at once, in no chosen folder.
    assert_eq!(s.claim_once(&rt, Some(&[])).await.0, StatusCode::NO_CONTENT);
    let tools = s.get(ALICE, "/v1/chat/runner/tools").await.1;
    assert_eq!(tools["state"], "update_required", "{tools}");
    announce(&s, &rt).await;
    let tools = s.get(ALICE, "/v1/chat/runner/tools").await.1;
    assert_eq!(tools["state"], "ready", "{tools}");
    assert_eq!(s.chat(ALICE).await["folder"], json!({"custom": false}));

    let me = s.clone();
    let listing = tokio::spawn(async move { me.get(ALICE, "/v1/chat/files").await });
    let job = s.claim(&rt, Some(&["folders_v1"])).await;
    assert_eq!(job["tool"], "workspace.list");
    assert_eq!(job["scope"], "chat");
    assert!(job["folder"].is_null(), "no choice is the default: {job}");
    s.answer(
        &rt,
        &job,
        true,
        &json!({"path": ".", "entries": [], "truncated": false}).to_string(),
    )
    .await;
    assert_eq!(listing.await.unwrap().0, StatusCode::OK);

    // Use Default with nothing chosen changes nothing and says so.
    let rev = s.chat(ALICE).await["assignment_revision"].clone();
    let clear = |rev: Value| {
        let s = s.clone();
        async move {
            s.post(
                ALICE,
                "/v1/chat/runner/folder/clear",
                json!({"assignment_revision": rev}),
            )
            .await
        }
    };
    let (status, body) = clear(rev.clone()).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("folder_not_set")),
        "{body}"
    );
    assert_eq!(s.chat(ALICE).await["assignment_revision"], rev);

    // Choosing one moves the revision; the next job carries it.
    let ((status, body), _) = s
        .chat_choose(ALICE, &rt, "/p/chat", (true, json!({"folder": "/p/chat"})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chosen = s.chat(ALICE).await;
    assert_eq!(chosen["folder"], json!({"custom": true, "path": "/p/chat"}));
    let me = s.clone();
    let listing = tokio::spawn(async move { me.get(ALICE, "/v1/chat/files").await });
    let job = s.claim(&rt, Some(&["folders_v1"])).await;
    assert_eq!(job["folder"], "/p/chat");
    s.answer(
        &rt,
        &job,
        true,
        &json!({"path": ".", "entries": [], "truncated": false}).to_string(),
    )
    .await;
    assert_eq!(listing.await.unwrap().0, StatusCode::OK);

    // Use Default is guarded by the revision, only the owner's, and goes back.
    let (status, body) = clear(json!("1")).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("assignment_changed")),
        "{body}"
    );
    let (status, body) = s
        .post(
            BOB,
            "/v1/chat/runner/folder/clear",
            json!({"assignment_revision": chosen["assignment_revision"]}),
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("runner_not_configured")),
        "{body}"
    );
    let (status, body) = clear(chosen["assignment_revision"].clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = s.chat(ALICE).await;
    assert_eq!(after["folder"], json!({"custom": false}));
    assert_ne!(after["assignment_revision"], chosen["assignment_revision"]);
    assert_eq!(body["assignment_revision"], after["assignment_revision"]);

    // A choice that has gone stale is never "no choice": nothing falls back
    // to the default until its owner repairs it.
    let ((status, _), _) = s
        .chat_choose(ALICE, &rt, "/p/chat", (true, json!({"folder": "/p/chat"})))
        .await;
    assert_eq!(status, StatusCode::OK);
    s.conn()
        .execute("UPDATE scope_folders SET runner_key = 'runner:other'", [])
        .unwrap();
    let stale = s.chat(ALICE).await;
    assert_eq!(stale["folder"]["stale"], true, "{stale}");
    let tools = s.get(ALICE, "/v1/chat/runner/tools").await.1;
    assert_eq!(tools["state"], "stale_folder", "{tools}");
    let (status, body) = s.get(ALICE, "/v1/chat/files").await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("stale_folder")),
        "{body}"
    );
    let (status, body) = clear(stale["assignment_revision"].clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tools = s.get(ALICE, "/v1/chat/runner/tools").await.1;
    assert_eq!(tools["state"], "ready", "{tools}");
}
