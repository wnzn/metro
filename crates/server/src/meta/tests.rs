use std::sync::Arc;

use serde_json::{Value, json};

use super::grant::{Denied, Grant};
use super::prefs::{self, AccessBody};
use super::{Ctx, budget, tools};
use crate::auth::{AuthFuture, HumanAuth};
use crate::db::{Activity, Db};
use crate::{AppState, Config, Limits};

struct NoAuth;

impl HumanAuth for NoAuth {
    fn identity<'a>(&'a self, _bearer: &'a str) -> AuthFuture<'a> {
        Box::pin(async { Err(crate::auth::AuthFailure::Rejected("no".into())) })
    }
    fn namespace(&self) -> &str {
        "dev"
    }
}

async fn state() -> AppState {
    let config = Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        db_path: ":memory:".into(),
        model: None,
        limits: Limits::default(),
        org_admins: Vec::new(),
    };
    AppState::new(config, Db::open_in_memory().unwrap(), Arc::new(NoAuth))
        .await
        .unwrap()
}

/// A Space of alice's with bob in it; its id.
fn space(db: &Db, name: &str) -> String {
    let Ok(s) = db.create_space("alice", name, 10) else {
        panic!("creating a Space");
    };
    db.add_member(&s.id, "bob", 10).ok().unwrap();
    s.id
}

fn ctx(state: &AppState, user: &str) -> Ctx {
    Ctx {
        state: state.clone(),
        user: user.to_owned(),
        thread: None,
        name: user.to_owned(),
        turn: Activity::chat(),
        budget: budget::Budget::default(),
        own_text: Arc::new(super::OwnWords::default()),
        previous_message_at: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(60),
    }
}

fn shown(db: &Db, user: &str) {
    let body = AccessBody {
        notice_shown: Some(true),
        ..Default::default()
    };
    prefs::put(&mut db.lock(), user, &body).unwrap().unwrap();
}

#[tokio::test]
async fn the_grant_needs_switch_notice_membership_and_no_exclusion() {
    let st = state().await;
    let db = &st.db;
    let sid = space(db, "Design");
    let g = Grant::new("bob");
    // On by default, but nothing before the notice was shown.
    assert!(prefs::switch_in(&db.lock(), "bob").unwrap().enabled);
    assert_eq!(g.check(&db.lock(), &sid).unwrap(), Err(Denied::Off));
    shown(db, "bob");
    assert!(g.check(&db.lock(), &sid).unwrap().is_ok());
    assert_eq!(
        Grant::new("carol").check(&db.lock(), &sid).unwrap(),
        Err(Denied::Off)
    );
    shown(db, "carol");
    assert_eq!(
        Grant::new("carol").check(&db.lock(), &sid).unwrap(),
        Err(Denied::NoSpace)
    );
    let exclude = AccessBody {
        excluded_space_ids: Some(vec![sid.clone()]),
        ..Default::default()
    };
    prefs::put(&mut db.lock(), "bob", &exclude)
        .unwrap()
        .unwrap();
    assert_eq!(g.check(&db.lock(), &sid).unwrap(), Err(Denied::NoSpace));
    assert_eq!(g.spaces(&db.lock()).unwrap().unwrap(), Vec::new());
    assert_eq!(
        g.spaces_among(&db.lock(), Some(std::slice::from_ref(&sid)))
            .unwrap(),
        Err(Denied::NoSpace)
    );
    let off = AccessBody {
        enabled: Some(false),
        ..Default::default()
    };
    prefs::put(&mut db.lock(), "bob", &off).unwrap().unwrap();
    assert_eq!(g.spaces(&db.lock()).unwrap(), Err(Denied::Off));
    // Excluding a Space one isn't in is refused, whole.
    assert_eq!(
        prefs::put(&mut db.lock(), "carol", &exclude).unwrap(),
        Err(prefs::PutError::NotFound)
    );
}

#[tokio::test]
async fn leaving_or_deleting_a_space_purges_exclusions() {
    let st = state().await;
    let db = &st.db;
    let a = space(db, "A");
    let b = space(db, "B");
    let both = AccessBody {
        excluded_space_ids: Some(vec![a.clone(), b.clone()]),
        ..Default::default()
    };
    prefs::put(&mut db.lock(), "bob", &both).unwrap().unwrap();
    let rows = |db: &Db| -> i64 {
        db.lock()
            .query_row("SELECT COUNT(*) FROM meta_space_exclusions", [], |r| {
                r.get(0)
            })
            .unwrap()
    };
    assert_eq!(rows(db), 2);
    db.remove_member(&a, "bob").unwrap();
    assert_eq!(rows(db), 1);
    assert!(matches!(
        db.delete_space(&b, "alice", "B").unwrap(),
        crate::spaces::Deleted::Done { .. }
    ));
    assert_eq!(rows(db), 0);
}

#[tokio::test]
async fn settings_explain_never_shows_endpoints_keys_or_ids() {
    let st = state().await;
    let db = &st.db;
    space(db, "Design");
    shown(db, "bob");
    let secret = "https://secret-endpoint.example/v1";
    db.lock()
        .execute(
            "INSERT INTO provider_connections
               (id, user_id, name, provider_id, base_url, model, is_default, sealed_key,
                capability, created_at, updated_at)
             VALUES ('pc_0123456789abcdef0123456789abcdef', 'bob', 'Work model', 'custom',
                     ?1, 'm', 0, X'0102030405', 'system_one', 1, 1)",
            [secret],
        )
        .unwrap();
    // Someone else's connection is never mentioned either.
    db.lock()
        .execute(
            "INSERT INTO provider_connections
               (id, user_id, name, provider_id, base_url, model, is_default, capability,
                created_at, updated_at)
             VALUES ('pc_ffffffffffffffffffffffffffffffff', 'alice', 'Alice private', 'custom',
                     'https://alice.example', 'm', 0, 'chat', 1, 1)",
            [],
        )
        .unwrap();
    let out = tools::settings_explain(&ctx(&st, "bob"), Value::Null)
        .await
        .unwrap();
    let text = out.value.to_string();
    for leak in [
        "secret-endpoint",
        "pc_0123",
        "Alice private",
        "alice.example",
        "device",
        "custom",
    ] {
        assert!(!text.contains(leak), "{leak} in {text}");
    }
    assert_eq!(out.value["connections"][0]["name"], "Work model");
    assert_eq!(out.value["spaces_in_chat"]["usable_spaces"], 1);
}

#[tokio::test]
async fn output_fits_the_turn_budget_by_dropping_list_items() {
    let st = state().await;
    let c = ctx(&st, "bob");
    let items: Vec<Value> = (0..400)
        .map(|i| json!({"n": i, "pad": "x".repeat(400)}))
        .collect();
    let mut first = json!({"items": items.clone()});
    let text = tools::render(&c, &mut first);
    assert!(text.len() <= st.config.limits.max_tool_output_to_model);
    assert_eq!(first["truncated"], true);
    assert!(text.ends_with("\">"), "a closed block");
    // The rest of the turn's 96 KiB, then nothing.
    let mut second = json!({"items": items.clone()});
    let text = tools::render(&c, &mut second);
    assert!(text.len() <= budget::MAX_OUTPUT_BYTES - st.config.limits.max_tool_output_to_model + 1);
    assert!(c.budget.admit(budget::Kind::Read).is_err());
}

fn upload(db: &Db, id: &str, owner: &str, space: Option<&str>) {
    let c = db.lock();
    c.execute(
        "INSERT INTO library_assets
             (id, uploader_id, space_id, name, kind, mime_type, size_bytes, sha256, created_at)
         VALUES (?1, ?2, ?3, ?1, 'text', 'text/plain', 1, 'aa', 0)",
        rusqlite::params![id, owner, space],
    )
    .unwrap();
}

fn file_hit(id: &str, space: Option<&str>) -> crate::library_search::SearchResult {
    use crate::library_search::{Kind, Locator, LocatorKind, ScoreKind};
    crate::library_search::SearchResult {
        asset_id: id.to_owned(),
        name: id.to_owned(),
        mime_type: "text/plain".to_owned(),
        kind: Kind::Document,
        space_id: space.map(str::to_owned),
        locator: Locator {
            kind: LocatorKind::Text,
            start: None,
            end: None,
            page: None,
            start_ms: None,
            end_ms: None,
        },
        excerpt: Some("x".to_owned()),
        score: 0.5,
        score_kind: ScoreKind::Cosine,
    }
}

#[tokio::test]
async fn chat_file_results_follow_the_grant() {
    let st = state().await;
    let db = &st.db;
    let design = space(db, "Design");
    let ops = space(db, "Ops");
    let elsewhere = db.create_space("carol", "Carol's", 10).ok().unwrap().id;
    upload(db, "f-design", "alice", Some(&design));
    upload(db, "f-ops", "alice", Some(&ops));
    upload(db, "f-carol", "carol", Some(&elsewhere));
    upload(db, "bob-own", "bob", None);
    upload(db, "alice-own", "alice", None);
    let results = [
        file_hit("f-design", Some(&design)),
        file_hit("f-ops", Some(&ops)),
        file_hit("f-carol", Some(&elsewhere)),
        file_hit("bob-own", None),
        file_hit("alice-own", None),
    ];
    let ids = || -> Vec<String> {
        crate::agent_search::checked_files(db, "bob", &results, &super::reads::file_scope("bob"))
            .unwrap()
            .iter()
            .map(|v| v["asset_id"].as_str().unwrap().to_owned())
            .collect()
    };
    // Before the notice: nothing, not even personal files.
    assert!(ids().is_empty());
    shown(db, "bob");
    // Never another person's file or a Space bob isn't in.
    assert_eq!(ids(), ["f-design", "f-ops", "bob-own"]);
    let exclude = AccessBody {
        excluded_space_ids: Some(vec![ops.clone()]),
        ..Default::default()
    };
    prefs::put(&mut db.lock(), "bob", &exclude)
        .unwrap()
        .unwrap();
    assert_eq!(ids(), ["f-design", "bob-own"]);
    db.remove_member(&design, "bob").unwrap();
    assert_eq!(ids(), ["bob-own"]);
    let off = AccessBody {
        enabled: Some(false),
        ..Default::default()
    };
    prefs::put(&mut db.lock(), "bob", &off).unwrap().unwrap();
    assert!(ids().is_empty());
}

#[tokio::test]
async fn spaces_search_kinds_are_checked_and_missing_models_are_named() {
    let st = state().await;
    let db = &st.db;
    space(db, "Design");
    shown(db, "bob");
    let c = ctx(&st, "bob");
    for bad in [
        json!({"query": "q", "kinds": []}),
        json!({"query": "q", "kinds": ["pages"]}),
    ] {
        assert!(super::reads::search(&c, bad).await.is_err());
    }
    let out = super::reads::search(&c, json!({"query": "invoice", "kinds": ["files"]}))
        .await
        .unwrap();
    assert_eq!(out.value["items"], json!([]));
    assert!(
        out.value["files_notice"]
            .as_str()
            .unwrap()
            .contains("the user hasn't chosen a media embedding model"),
        "{}",
        out.value
    );
    assert!(out.value.get("mode").is_none());
    // Both kinds: messages fall back to literal text, files say why.
    let out = super::reads::search(&c, json!({"query": "invoice"}))
        .await
        .unwrap();
    assert_eq!(out.value["mode"], "text");
    assert!(out.value["files_notice"].is_string());
}

#[tokio::test]
async fn mixed_search_rechecks_both_corpora_after_the_other_branch_finishes() {
    let st = state().await;
    let db = &st.db;
    let design = space(db, "Design");
    let ops = space(db, "Ops");
    shown(db, "bob");
    upload(db, "f-design", "alice", Some(&design));
    upload(db, "f-ops", "alice", Some(&ops));
    let msg = db
        .append_event(
            &ops,
            "lobby",
            crate::db::kind::MESSAGE,
            &crate::db::Author::server("Alice"),
            "notes",
            &crate::db::Addressed::room(),
        )
        .unwrap();
    let files = [&design, &ops]
        .into_iter()
        .zip(["f-design", "f-ops"])
        .map(|(sid, id)| crate::agent_search::file_item(&file_hit(id, Some(sid))))
        .collect::<Vec<_>>();
    let grant = super::grant::Grant::new("bob");
    let message =
        json!({"kind": "message", "space_id": ops, "room_id": "lobby", "event_id": msg.id});
    let out = |files: Vec<Value>, message: Value| {
        super::tools::Out::list(
            files.into_iter().chain([message]).collect(),
            json!({"reranked": true, "files_reranked": true}),
            "Searched",
        )
    };
    let original =
        super::reads::check_search(&db.lock(), &grant, out(files.clone(), message.clone()))
            .unwrap()
            .unwrap();
    assert_eq!(original.count, Some(3));
    assert_eq!(original.spaces, ["Design", "Ops"]);
    // Model the second corpus held by an upstream request while access
    // changes after the first corpus has already returned.
    let (release, later) = tokio::sync::oneshot::channel();
    let pending = tokio::spawn(async move {
        later.await.unwrap();
        out(files, message)
    });
    {
        let mut conn = db.lock();
        prefs::put(
            &mut conn,
            "bob",
            &AccessBody {
                excluded_space_ids: Some(vec![design]),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        conn.execute(
            "UPDATE space_events SET kind = 'deleted', text = '' WHERE id = ?1",
            [msg.id],
        )
        .unwrap();
    }
    release.send(()).unwrap();
    let finished = pending.await.unwrap();
    let current = super::reads::check_search(&db.lock(), &grant, finished)
        .unwrap()
        .unwrap();
    assert_eq!(current.count, Some(1));
    assert_eq!(current.spaces, ["Ops"]);
    assert_eq!(current.value["items"][0]["asset_id"], "f-ops");
    assert_eq!(current.value["reranked"], false);
}

#[tokio::test]
async fn a_tagged_space_counts_as_named_by_the_user() {
    let st = state().await;
    let tagged_space = space(&st.db, "Design");
    let other = space(&st.db, "Design");
    let studio = space(&st.db, "Studio");
    shown(&st.db, "bob");
    let message = |text: &str, refs| crate::db::Event {
        id: 1,
        kind: crate::db::kind::MESSAGE.to_owned(),
        actor: "bob".to_owned(),
        actor_id: Some("bob".to_owned()),
        text: text.to_owned(),
        mentions: json!([]),
        spans: None,
        audience: "agent".to_owned(),
        activity: None,
        created_at: None,
        attachments: Vec::new(),
        meta: crate::db::MessageMeta {
            refs,
            ..Default::default()
        },
        replies: None,
    };
    let space = |id: &str| crate::db::SpaceView {
        id: id.to_owned(),
        name: "Design".to_owned(),
        description: String::new(),
        icon: None,
        role: crate::db::Role::Member,
        runner_paired: false,
    };
    let tagged = Some(vec![crate::refs::Ref {
        kind: crate::refs::Kind::Space,
        id: tagged_space.clone(),
        start: 0,
        end: 7,
    }]);
    let turn = Activity::chat();
    let ctx = Ctx::new(
        &st,
        "bob",
        None,
        &turn,
        &message("#Design post it in Studio", tagged),
        &[],
    );
    assert!(super::send::named_by_user(
        &ctx.own_text,
        &space(&tagged_space)
    ));
    assert!(!super::send::named_by_user(&ctx.own_text, &space(&other)));
    let mut renamed = space(&tagged_space);
    renamed.name = "New name".to_owned();
    assert!(super::send::named_by_user(&ctx.own_text, &renamed));
    let mut independently_named = space(&studio);
    independently_named.name = "Studio".to_owned();
    assert!(super::send::named_by_user(
        &ctx.own_text,
        &independently_named
    ));
    let plain = Ctx::new(
        &st,
        "bob",
        None,
        &turn,
        &message("post it there", None),
        &[],
    );
    assert!(!super::send::named_by_user(
        &plain.own_text,
        &space(&tagged_space)
    ));
    let file = Ctx::new(
        &st,
        "bob",
        None,
        &turn,
        &message(
            "Review #Design brief.txt",
            Some(vec![crate::refs::Ref {
                kind: crate::refs::Kind::File,
                id: "brief-id".to_owned(),
                start: 7,
                end: "Review #Design brief.txt".len(),
            }]),
        ),
        &[],
    );
    assert!(!super::send::named_by_user(
        &file.own_text,
        &space(&tagged_space)
    ));
    let post = |sid: &str| json!({"space_id": sid, "room_id": "lobby", "text": "Please review our notes."});
    let schedule = |sid: &str, prompt: &str| {
        json!({
            "name": "Review notes", "prompt": prompt,
            "destination": {"space_id": sid, "room_id": "lobby"},
            "schedule": {"kind": "once", "at": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339()},
        })
    };
    assert!(
        matches!(super::send::space_send(&ctx, post(&other)).await, Err(e) if e == super::send::NOT_NAMED)
    );
    assert!(
        matches!(tools::schedule_create(&ctx, schedule(&other, "Review notes")).await, Err(e) if e == super::send::NOT_NAMED)
    );
    // A prompt using the ambiguous label is also refused; use the exact id.
    assert!(
        tools::schedule_create(&ctx, schedule(&tagged_space, "Review notes in Design"))
            .await
            .is_err()
    );
    st.db
        .lock()
        .execute(
            "UPDATE spaces SET name = 'Design team' WHERE id = ?1",
            [&tagged_space],
        )
        .unwrap();
    for sid in [&tagged_space, &studio] {
        assert!(super::send::space_send(&ctx, post(sid)).await.is_ok());
        assert!(
            tools::schedule_create(&ctx, schedule(sid, "Review notes"))
                .await
                .is_ok()
        );
    }
}
