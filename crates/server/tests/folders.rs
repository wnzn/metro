//! Per-assignment folders over real HTTP with a scripted runner: who may
//! choose, the runner's check, revision guards, what a claim carries, the
//! `folders_v1` gate, and what removes a choice.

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

    async fn add(&self, owner: &str, space: &str, user: &str) {
        let (status, body) = self
            .post(
                owner,
                &format!("/v1/spaces/{space}/members"),
                json!({"user_id": user}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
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

#[tokio::test]
async fn the_owner_chooses_a_folder_the_runner_checks_and_members_see_only_that_it_is_custom() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "Proj A").await;
    let b = s.space(ALICE, "Proj B").await;
    s.add(ALICE, &a, "bob").await;
    let (rid, rt) = s.register(ALICE, "Laptop", "personal", false).await;
    s.attach(ALICE, &a, &rid).await;
    s.attach(ALICE, &b, &rid).await;
    announce(&s, &rt).await;

    // Everyone starts on the default folder.
    let snap = s.snapshot(ALICE, &a).await;
    assert_eq!(snap["folder"], json!({"custom": false}));
    assert_eq!(snap["folder_support"], "supported");
    let rev0 = snap["assignment_revision"].clone();

    // Bob (a member) can't choose, Carol (not a member) doesn't see the Space.
    for (who, want) in [(BOB, StatusCode::FORBIDDEN), (CAROL, StatusCode::NOT_FOUND)] {
        let (status, _) = s
            .post(
                who,
                &format!("/v1/spaces/{a}/runner/folder"),
                json!({"folder": "/x", "assignment_revision": rev0}),
            )
            .await;
        assert_eq!(status, want, "{who}");
        let (status, _) = s
            .post(
                who,
                &format!("/v1/spaces/{a}/runner/folders/browse"),
                json!({}),
            )
            .await;
        assert_eq!(status, want, "browse {who}");
    }

    // A: the runner is asked, answers with the canonical path, it is stored.
    let ((status, body), job) = s
        .choose(
            ALICE,
            &a,
            &rt,
            "/home/ann/proj/a/./",
            &rev0,
            (true, json!({"folder": "/home/ann/proj/a"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["folder"], "/home/ann/proj/a");
    assert_eq!(job["tool"], "folder.check");
    assert_eq!(job["space_id"], a.as_str());
    assert_eq!(job["arguments"]["folder"], "/home/ann/proj/a/./");
    assert_eq!(job["arguments"]["others"], json!([]));
    // Choosing moved the assignment's revision.
    let rev1 = body["assignment_revision"].clone();
    assert_ne!(rev1, rev0);
    let owner_view = s.snapshot(ALICE, &a).await;
    assert_eq!(owner_view["assignment_revision"], rev1);
    assert_eq!(
        owner_view["folder"],
        json!({"custom": true, "path": "/home/ann/proj/a"})
    );
    // A member learns only that it's custom; never the path.
    let member_view = s.snapshot(BOB, &a).await;
    assert_eq!(member_view["folder"], json!({"custom": true}));
    assert!(member_view.get("folder_support").is_none());

    // A stale revision is refused and changes nothing.
    let (status, _) = s
        .post(
            ALICE,
            &format!("/v1/spaces/{a}/runner/folder"),
            json!({"folder": "/y", "assignment_revision": rev0}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(s.snapshot(ALICE, &a).await["assignment_revision"], rev1);

    // B: the check carries A's folder so the runner can refuse an overlap.
    let revb = s.snapshot(ALICE, &b).await["assignment_revision"].clone();
    let ((status, body), job) = s
        .choose(
            ALICE,
            &b,
            &rt,
            "/home/ann/proj/a/inner",
            &revb,
            (
                false,
                json!({"code": "folder_overlaps",
                       "message": "That folder is the same as, inside or around another folder on this runner."}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "folder_overlaps");
    assert!(!body["error"].as_str().unwrap().contains(&a));
    assert_eq!(
        job["arguments"]["others"],
        json!([{"scope": a, "folder": "/home/ann/proj/a"}])
    );
    // Nothing was stored, and the revision didn't move.
    let b_view = s.snapshot(ALICE, &b).await;
    assert_eq!(b_view["folder"], json!({"custom": false}));
    assert_eq!(b_view["assignment_revision"], revb);
}

#[tokio::test]
async fn a_claim_carries_the_folder_and_the_other_folders_of_the_same_runner_only() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "A").await;
    let b = s.space(ALICE, "B").await;
    let (rid, rt) = s.register(ALICE, "Laptop", "personal", false).await;
    let (other, ot) = s.register(ALICE, "Other", "personal", false).await;
    let c = s.space(ALICE, "C").await;
    s.attach(ALICE, &a, &rid).await;
    s.attach(ALICE, &b, &rid).await;
    s.attach(ALICE, &c, &other).await;
    announce(&s, &rt).await;
    announce(&s, &ot).await;
    for (sid, token, dir) in [(&a, &rt, "/p/a"), (&b, &rt, "/p/b"), (&c, &ot, "/q/c")] {
        let rev = s.snapshot(ALICE, sid).await["assignment_revision"].clone();
        let ((status, body), _) = s
            .choose(ALICE, sid, token, dir, &rev, (true, json!({"folder": dir})))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    // A job of A: its folder, B's folder as the only other; C is another runner's.
    let (server, a2) = (s.clone(), a.clone());
    let job_a = tokio::spawn(async move {
        server
            .get(ALICE, &format!("/v1/spaces/{a2}/files?path=."))
            .await
    });
    let claimed = s.claim(&rt, Some(&["folders_v1"])).await;
    assert_eq!(claimed["space_id"], a.as_str());
    assert_eq!(claimed["tool"], "workspace.list");
    assert_eq!(claimed["folder"], "/p/a");
    assert_eq!(claimed["others"], json!([{"scope": b, "folder": "/p/b"}]));
    assert!(claimed.get("scope").is_none());
    s.answer(
        &rt,
        &claimed,
        true,
        r#"{"path":".","entries":[],"truncated":false}"#,
    )
    .await;
    assert_eq!(job_a.await.unwrap().0, StatusCode::OK);

    // A job in the default folder still carries the runner's folders, so a
    // runner can keep what configures it clear of all of them.
    let plain = s.space(ALICE, "Plain").await;
    s.attach(ALICE, &plain, &rid).await;
    let (server, plain2) = (s.clone(), plain.clone());
    let job_plain = tokio::spawn(async move {
        server
            .get(ALICE, &format!("/v1/spaces/{plain2}/files?path=."))
            .await
    });
    let claimed = s.claim(&rt, Some(&["folders_v1"])).await;
    assert_eq!(claimed["space_id"], plain.as_str());
    assert!(claimed.get("folder").is_none());
    let mut others = claimed["others"].as_array().unwrap().clone();
    others.sort_by_key(|o| o["folder"].as_str().unwrap().to_owned());
    assert_eq!(
        others,
        vec![
            json!({"scope": a, "folder": "/p/a"}),
            json!({"scope": b, "folder": "/p/b"})
        ]
    );
    s.answer(
        &rt,
        &claimed,
        true,
        r#"{"path":".","entries":[],"truncated":false}"#,
    )
    .await;
    assert_eq!(job_plain.await.unwrap().0, StatusCode::OK);
}

#[tokio::test]
async fn a_runner_that_did_not_say_folders_v1_never_gets_a_scope_with_a_folder() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "A").await;
    let plain = s.space(ALICE, "Plain").await;
    let (rid, rt) = s.register(ALICE, "Laptop", "personal", false).await;
    s.attach(ALICE, &a, &rid).await;
    s.attach(ALICE, &plain, &rid).await;
    announce(&s, &rt).await;
    let rev = s.snapshot(ALICE, &a).await["assignment_revision"].clone();
    let ((status, _), _) = s
        .choose(
            ALICE,
            &a,
            &rt,
            "/p/a",
            &rev,
            (true, json!({"folder": "/p/a"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // An older runner claims without the feature: it still serves the Space
    // that has no folder, never the one that does.
    let (server, plain2, a2) = (s.clone(), plain.clone(), a.clone());
    let for_a = tokio::spawn(async move {
        server
            .get(ALICE, &format!("/v1/spaces/{a2}/files?path=."))
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.claim_once(&rt, None).await.0, StatusCode::NO_CONTENT);
    let server = s.clone();
    let for_plain = tokio::spawn(async move {
        server
            .get(ALICE, &format!("/v1/spaces/{plain2}/files?path=."))
            .await
    });
    let job = s.claim(&rt, None).await;
    assert_eq!(job["space_id"], plain.as_str());
    assert!(job.get("folder").is_none());
    s.answer(
        &rt,
        &job,
        true,
        r#"{"path":".","entries":[],"truncated":false}"#,
    )
    .await;
    assert_eq!(for_plain.await.unwrap().0, StatusCode::OK);
    // A's request times out, and says what's wrong.
    let (status, body) = for_a.await.unwrap();
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("Update this runner to choose a folder."),
        "{body}"
    );
    // And the owner can't choose another one for a runner known to be old.
    let snap = s.snapshot(ALICE, &a).await;
    assert_eq!(snap["folder_support"], "unsupported");
    let (status, body) = s
        .post(
            ALICE,
            &format!("/v1/spaces/{a}/runner/folder"),
            json!({"folder": "/z", "assignment_revision": snap["assignment_revision"]}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "runner_update_required");
}

#[tokio::test]
async fn clearing_and_replacing_the_runner_remove_the_choice() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "A").await;
    let (r1, t1) = s.register(ALICE, "One", "personal", false).await;
    let (r2, t2) = s.register(ALICE, "Two", "personal", false).await;
    s.attach(ALICE, &a, &r1).await;
    announce(&s, &t1).await;
    announce(&s, &t2).await;
    let clear = format!("/v1/spaces/{a}/runner/folder/clear");

    let rev = s.snapshot(ALICE, &a).await["assignment_revision"].clone();
    // Nothing to clear yet.
    let (status, body) = s
        .post(ALICE, &clear, json!({"assignment_revision": rev}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "folder_not_set");

    let ((status, body), _) = s
        .choose(
            ALICE,
            &a,
            &t1,
            "/p/a",
            &rev,
            (true, json!({"folder": "/p/a"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rev1 = body["assignment_revision"].clone();
    // A member can't clear; a stale revision can't.
    s.add(ALICE, &a, "bob").await;
    assert_eq!(
        s.post(BOB, &clear, json!({"assignment_revision": rev1}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        s.post(ALICE, &clear, json!({"assignment_revision": rev}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    let (status, body) = s
        .post(ALICE, &clear, json!({"assignment_revision": rev1}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(body["assignment_revision"], rev1);
    assert_eq!(
        s.snapshot(ALICE, &a).await["folder"],
        json!({"custom": false})
    );

    // Choose again, then replace the runner: the path was for another host.
    let rev2 = s.snapshot(ALICE, &a).await["assignment_revision"].clone();
    let ((status, _), _) = s
        .choose(
            ALICE,
            &a,
            &t1,
            "/p/a",
            &rev2,
            (true, json!({"folder": "/p/a"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = s
        .send(
            reqwest::Method::PUT,
            ALICE,
            &format!("/v1/spaces/{a}/runner"),
            Some(json!({"runner_id": r2})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        s.snapshot(ALICE, &a).await["folder"],
        json!({"custom": false})
    );
    // And going back to the first runner doesn't bring it back.
    let (status, _) = s
        .send(
            reqwest::Method::PUT,
            ALICE,
            &format!("/v1/spaces/{a}/runner"),
            Some(json!({"runner_id": r1})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        s.snapshot(ALICE, &a).await["folder"],
        json!({"custom": false})
    );
}

#[tokio::test]
async fn browsing_relays_only_directories_and_only_to_the_owner() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "A").await;
    let (rid, rt) = s.register(ALICE, "Laptop", "personal", false).await;
    s.attach(ALICE, &a, &rid).await;
    announce(&s, &rt).await;
    let (server, a2) = (s.clone(), a.clone());
    let request = tokio::spawn(async move {
        server
            .post(
                ALICE,
                &format!("/v1/spaces/{a2}/runner/folders/browse"),
                json!({"path": "/home/ann"}),
            )
            .await
    });
    let job = s.claim(&rt, Some(&["folders_v1"])).await;
    assert_eq!(job["tool"], "folder.list");
    assert_eq!(job["arguments"]["path"], "/home/ann");
    s.answer(
        &rt,
        &job,
        true,
        &json!({"path": "/home/ann", "parent": "/home", "leak": "x",
                "entries": [{"name": "proj", "usable": true, "mode": 7},
                            {"name": "data", "usable": false}]})
        .to_string(),
    )
    .await;
    let (status, body) = request.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"path": "/home/ann", "parent": "/home", "truncated": false,
               "entries": [{"name": "proj", "usable": true},
                           {"name": "data", "usable": false}]})
    );
}

#[tokio::test]
async fn the_built_in_runner_imports_its_folders_once_and_only_for_spaces_it_serves() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "A").await;
    let b = s.space(ALICE, "B").await;
    let c = s.space(ALICE, "Not served").await;
    let (bi, bt) = s.register(ALICE, "This computer", "personal", true).await;
    let (plain, pt) = s.register(ALICE, "Plain", "personal", false).await;
    s.attach(ALICE, &a, &bi).await;
    s.attach(ALICE, &b, &bi).await;
    let import = |token: String, body: Value| {
        let s = s.clone();
        async move {
            let r = s
                .http
                .post(format!("{}/v1/runner/folders/import", s.base))
                .bearer_auth(token)
                .header(PROTOCOL, "2")
                .json(&body)
                .send()
                .await
                .unwrap();
            let status = r.status();
            (status, r.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    let body = json!({"folders": {a.clone(): "/p/a", b.clone(): "/p/b", c.clone(): "/p/c", "bogus": "/x"}});
    let (status, got) = import(bt.clone(), body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["applied"].as_array().unwrap().len(), 2);
    let skipped: Vec<_> = got["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["reason"].as_str().unwrap())
        .collect();
    assert_eq!(skipped, vec!["not_served", "not_served"]);
    assert_eq!(
        s.snapshot(ALICE, &a).await["folder"],
        json!({"custom": true, "path": "/p/a"})
    );
    // Again: nothing changes.
    let (_, again) = import(bt.clone(), json!({"folders": {a.clone(): "/other"}})).await;
    assert_eq!(again["skipped"][0]["reason"], "already_set");
    assert_eq!(s.snapshot(ALICE, &a).await["folder"]["path"], "/p/a");
    // A runner that isn't the built-in one imports nothing.
    s.attach(ALICE, &c, &plain).await;
    let (_, none) = import(pt, json!({"folders": {c.clone(): "/p/c"}})).await;
    assert_eq!(none["applied"], json!([]));
    assert_eq!(none["skipped"][0]["reason"], "not_built_in");
    assert_eq!(
        s.snapshot(ALICE, &c).await["folder"],
        json!({"custom": false})
    );
}

#[tokio::test]
async fn choosing_a_folder_fails_jobs_in_flight_and_ends_live_tasks() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "A").await;
    let (rid, rt) = s.register(ALICE, "Laptop", "personal", false).await;
    s.attach(ALICE, &a, &rid).await;
    announce(&s, &rt).await;
    let key = format!("runner:{rid}");
    {
        let conn = s.conn();
        conn.execute(
            "INSERT INTO runner_tasks (id, space_id, room_id, started_by, agent_id, run_id,
                 command, runner_key, fence, instance, state, created_at)
             SELECT 'tk-0000000000000001', id, 'lobby', 'alice', 'agent', 'run',
                 'sleep 100', ?2, runner_drop_before, 'ri-0000000000000001', 'running', 1
             FROM spaces WHERE id = ?1",
            rusqlite::params![a, key],
        )
        .unwrap();
    }
    // A job waiting for the runner when the folder changes fails visibly.
    let (server, a2) = (s.clone(), a.clone());
    let waiting = tokio::spawn(async move {
        server
            .get(ALICE, &format!("/v1/spaces/{a2}/files?path=."))
            .await
    });
    // The runner has claimed it and is still working.
    let claimed = s.claim(&rt, Some(&["folders_v1"])).await;
    assert_eq!(claimed["tool"], "workspace.list");
    let rev = s.snapshot(ALICE, &a).await["assignment_revision"].clone();
    let ((status, _), _) = s
        .choose(
            ALICE,
            &a,
            &rt,
            "/p/a",
            &rev,
            (true, json!({"folder": "/p/a"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = waiting.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "runner_changed");
    let (state, reason): (String, Option<String>) = s
        .conn()
        .query_row(
            "SELECT state, stop_reason FROM runner_tasks WHERE id = 'tk-0000000000000001'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, "stopped");
    assert_eq!(reason.as_deref(), Some("runner_changed"));
}

/// A folder row that belongs to another runner (the triggers delete those, so
/// this plants one directly): it is never read as "no folder".
fn plant_stale_row(s: &Server, sid: &str) {
    s.conn()
        .execute(
            "INSERT INTO scope_folders (scope_id, runner_key, folder, set_by, set_at)
             VALUES (?1, 'runner:rn-someone-else', '/elsewhere', 'alice', 1)
             ON CONFLICT (scope_id) DO UPDATE SET runner_key = excluded.runner_key",
            rusqlite::params![sid],
        )
        .unwrap();
}

#[tokio::test]
async fn a_stale_folder_row_fails_the_job_and_can_be_repaired_by_choosing_or_clearing() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "A").await;
    let b = s.space(ALICE, "B").await;
    s.add(ALICE, &a, "bob").await;
    let (rid, rt) = s.register(ALICE, "Laptop", "personal", false).await;
    s.attach(ALICE, &a, &rid).await;
    s.attach(ALICE, &b, &rid).await;
    announce(&s, &rt).await;
    plant_stale_row(&s, &a);

    // The owner and members are told; no path is shown.
    for who in [ALICE, BOB] {
        let folder = s.snapshot(who, &a).await["folder"].clone();
        assert_eq!(folder["stale"], true, "{folder}");
        assert!(folder.get("path").is_none(), "{folder}");
        assert!(
            folder["problem"]
                .as_str()
                .unwrap()
                .contains("choose it again")
        );
    }
    // A job of that Space is not handed out: it fails, and the runner never
    // sees it (nothing could run in the default folder).
    let (server, a2) = (s.clone(), a.clone());
    let request = tokio::spawn(async move {
        server
            .get(ALICE, &format!("/v1/spaces/{a2}/files?path=."))
            .await
    });
    let mut idle = false;
    for _ in 0..100 {
        if s.claim_once(&rt, Some(&["folders_v1"])).await.0 == StatusCode::NO_CONTENT {
            idle = true;
        }
        if request.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(idle);
    assert_eq!(request.await.unwrap().0, StatusCode::UNPROCESSABLE_ENTITY);
    // The other Space is unaffected.
    let (server, b2) = (s.clone(), b.clone());
    let other = tokio::spawn(async move {
        server
            .get(ALICE, &format!("/v1/spaces/{b2}/files?path=."))
            .await
    });
    let job = s.claim(&rt, Some(&["folders_v1"])).await;
    assert_eq!(job["space_id"], b.as_str());
    s.answer(
        &rt,
        &job,
        true,
        r#"{"path":".","entries":[],"truncated":false}"#,
    )
    .await;
    assert_eq!(other.await.unwrap().0, StatusCode::OK);
    // An import never treats it as unset.
    let imported = s
        .http
        .post(format!("{}/v1/runner/folders/import", s.base))
        .bearer_auth(&rt)
        .header(PROTOCOL, "2")
        .json(&json!({"folders": {a.clone(): "/legacy"}}))
        .send()
        .await
        .unwrap();
    // (Not a built-in runner: skipped for that reason, which also changes nothing.)
    let got: Value = imported.json().await.unwrap();
    assert_eq!(got["applied"], json!([]));

    // Choosing repairs it.
    let rev = s.snapshot(ALICE, &a).await["assignment_revision"].clone();
    let ((status, body), _) = s
        .choose(
            ALICE,
            &a,
            &rt,
            "/p/a",
            &rev,
            (true, json!({"folder": "/p/a"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(s.snapshot(ALICE, &a).await["folder"]["path"], "/p/a");

    // Clearing repairs it too.
    plant_stale_row(&s, &a);
    let snap = s.snapshot(ALICE, &a).await;
    assert_eq!(snap["folder"]["stale"], true);
    let (status, body) = s
        .post(
            ALICE,
            &format!("/v1/spaces/{a}/runner/folder/clear"),
            json!({"assignment_revision": snap["assignment_revision"]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        s.snapshot(ALICE, &a).await["folder"],
        json!({"custom": false})
    );
}

#[tokio::test]
async fn the_built_in_runners_import_skips_a_stale_row_as_stale_not_unset() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "A").await;
    let (bi, bt) = s.register(ALICE, "This computer", "personal", true).await;
    s.attach(ALICE, &a, &bi).await;
    plant_stale_row(&s, &a);
    let r = s
        .http
        .post(format!("{}/v1/runner/folders/import", s.base))
        .bearer_auth(&bt)
        .header(PROTOCOL, "2")
        .json(&json!({"folders": {a.clone(): "/legacy"}}))
        .send()
        .await
        .unwrap();
    let got: Value = r.json().await.unwrap();
    assert_eq!(got["applied"], json!([]));
    assert_eq!(got["skipped"][0]["reason"], "stale");
    // The planted row is untouched.
    let kept: String = s
        .conn()
        .query_row(
            "SELECT folder FROM scope_folders WHERE scope_id = ?1",
            [&a],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept, "/elsewhere");
}

#[tokio::test]
async fn a_job_queued_before_a_folder_change_is_never_handed_out_with_the_new_folder() {
    let s = Arc::new(Server::start().await);
    let a = s.space(ALICE, "A").await;
    let (rid, rt) = s.register(ALICE, "Laptop", "personal", false).await;
    s.attach(ALICE, &a, &rid).await;
    announce(&s, &rt).await;
    // Queue a job; then commit a folder change the way the owner's request
    // does, but before the in-memory queue hears about it (as happens
    // between that commit and its revoke).
    let (server, a2) = (s.clone(), a.clone());
    let request = tokio::spawn(async move {
        server
            .get(ALICE, &format!("/v1/spaces/{a2}/files?path=."))
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    {
        let conn = s.conn();
        conn.execute(
            "INSERT INTO scope_folders (scope_id, runner_key, folder, set_by, set_at)
             VALUES (?1, ?2, '/p/new', 'alice', 1)",
            rusqlite::params![a, format!("runner:{rid}")],
        )
        .unwrap();
        conn.execute(
            "UPDATE spaces SET runner_generation = runner_generation + 1,
                 runner_drop_before = runner_generation + 1 WHERE id = ?1",
            [&a],
        )
        .unwrap();
    }
    // The claim reads the new fence and the new folder together: the old job
    // is failed by that fence, so nothing is handed out.
    assert_eq!(
        s.claim_once(&rt, Some(&["folders_v1"])).await.0,
        StatusCode::NO_CONTENT
    );
    let (status, body) = request.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "runner_changed");
}
