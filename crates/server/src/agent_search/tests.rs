use std::sync::Arc;

use super::*;
use crate::auth::{AuthFuture, HumanAuth};
use crate::db::Addressed;
use crate::library_search::{Kind, Locator, LocatorKind, ScoreKind, SearchResult as FileHit};
use crate::{Config, Limits};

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

/// alice's Space `name` with bob in it: its id.
fn space(db: &Db, name: &str) -> String {
    let Ok(s) = db.create_space("alice", name, 10) else {
        panic!("creating a Space");
    };
    db.add_member(&s.id, "bob", 10).ok().unwrap();
    s.id
}

fn default_agent(db: &Db, sid: &str) -> SpaceAgent {
    crate::space_agents::list_in(&db.lock(), sid)
        .unwrap()
        .into_iter()
        .find(|a| a.is_default)
        .unwrap()
}

fn lobby(db: &Db, sid: &str) -> Room {
    Db::room_in(&db.lock(), sid, "lobby").unwrap().unwrap()
}

fn person(id: &str) -> Author {
    Author {
        id: Some(id.to_owned()),
        name: id.to_owned(),
    }
}

fn say(db: &Db, sid: &str, who: &str, text: &str) -> i64 {
    db.append_event_with(
        sid,
        "lobby",
        kind::MESSAGE,
        &person(who),
        text,
        &Addressed::room(),
        None,
    )
    .unwrap()
    .id
}

/// The room's `(kind, text)` events after `after`.
fn events(db: &Db, sid: &str, after: i64) -> Vec<(String, String)> {
    let conn = db.lock();
    let mut stmt = conn
        .prepare("SELECT kind, text FROM space_events WHERE space_id = ?1 AND id > ?2 ORDER BY id")
        .unwrap();
    stmt.query_map(params![sid, after], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The JSON inside a `<search-data>` block.
fn data(text: &str) -> Value {
    assert!(text.starts_with("<search-data id=\""), "{text}");
    let start = text.find('\n').unwrap() + 1;
    let end = text.rfind("\n</search-data").unwrap();
    serde_json::from_str(&text[start..end]).unwrap()
}

fn ctx(st: &AppState, sid: &str, user: &str) -> Ctx {
    Ctx {
        state: st.clone(),
        space: sid.to_owned(),
        room: "lobby".to_owned(),
        user: user.to_owned(),
        name: user.to_owned(),
        agent: default_agent(&st.db, sid).id,
        turn: Activity::chat(),
    }
}

fn output(o: ToolOutput) -> String {
    o.as_text().unwrap().to_owned()
}

#[test]
fn kinds_and_arguments_are_checked() {
    let both = Kinds {
        files: true,
        messages: true,
    };
    assert_eq!(Kinds::parse(None), Ok(both));
    assert_eq!(
        Kinds::parse(Some(&["files".to_owned()])),
        Ok(Kinds {
            files: true,
            messages: false
        })
    );
    assert!(Kinds::parse(Some(&[])).is_err());
    assert!(Kinds::parse(Some(&["pages".to_owned()])).is_err());
    assert_eq!(check("  deploy ", None), Ok(("deploy".to_owned(), 5)));
    for (q, n) in [
        ("", None),
        ("  ", None),
        ("q", Some(0)),
        ("q", Some(LIMIT_MAX + 1)),
    ] {
        assert!(check(q, n).is_err(), "{q:?} {n:?}");
    }
    assert!(check(&"x".repeat(QUERY_MAX + 1), None).is_err());
}

#[test]
fn results_are_interleaved_and_bounded_as_closed_data() {
    let a: Vec<Value> = (0..3).map(|i| json!(format!("a{i}"))).collect();
    let b: Vec<Value> = (0..1).map(|i| json!(format!("b{i}"))).collect();
    assert_eq!(
        interleave(a, b),
        [json!("a0"), json!("b0"), json!("a1"), json!("a2")]
    );
    let items: Vec<Value> = (0..200)
        .map(|i| json!({"n": i, "pad": "<x>".repeat(100)}))
        .collect();
    let text = bounded(json!({"items": items}), 4_096);
    assert!(text.len() <= 4_096);
    let v = data(&text);
    assert_eq!(v["truncated"], true);
    assert!(!v["items"].as_array().unwrap().is_empty());
    // Angle brackets inside can't close the block.
    assert_eq!(text.matches("</search-data").count(), 1);
}

fn hit(id: &str, space: Option<&str>, kind: Kind, excerpt: Option<&str>) -> FileHit {
    FileHit {
        asset_id: id.to_owned(),
        name: format!("{id}.bin"),
        mime_type: "text/plain".to_owned(),
        kind,
        space_id: space.map(str::to_owned),
        locator: Locator {
            kind: if kind == Kind::Image {
                LocatorKind::Image
            } else {
                LocatorKind::Text
            },
            start: None,
            end: None,
            page: None,
            start_ms: None,
            end_ms: None,
        },
        excerpt: excerpt.map(str::to_owned),
        score: 0.5,
        score_kind: ScoreKind::Cosine,
    }
}

#[test]
fn file_items_are_references_with_excerpts_only_for_documents() {
    let doc = file_item(&hit("f1", Some("s-1"), Kind::Document, Some("terms")));
    assert_eq!(doc["ref"], "metro:file/f1");
    assert_eq!(doc["kind"], "file");
    assert_eq!(doc["file_kind"], "document");
    assert_eq!(doc["excerpt"], "terms");
    assert_eq!(doc["locator"], json!({"kind": "text"}));
    let image = file_item(&hit("f2", None, Kind::Image, None));
    assert!(image.get("excerpt").is_none());
    assert_eq!(image["locator"], json!({"kind": "image"}));
    assert_eq!(room_ref("s-1", "lobby"), "metro:room/s-1/lobby");
}

fn upload(db: &Db, id: &str, owner: &str, space: Option<&str>) {
    let c = db.lock();
    c.execute(
        "INSERT INTO library_assets
             (id, uploader_id, space_id, name, kind, mime_type, size_bytes, sha256, created_at)
         VALUES (?1, ?2, ?3, ?1, 'text', 'text/plain', 1, 'aa', 0)",
        params![id, owner, space],
    )
    .unwrap();
    c.execute(
        "INSERT INTO library_blobs (asset_id, bytes) VALUES (?1, X'61')",
        [id],
    )
    .unwrap();
}

#[tokio::test]
async fn each_file_result_is_checked_again_for_this_space_and_reader() {
    let st = state().await;
    let db = &st.db;
    let a = space(db, "A");
    let b = space(db, "B");
    upload(db, "fa", "alice", Some(&a));
    upload(db, "fb", "alice", Some(&b));
    upload(db, "alice-own", "alice", None);
    upload(db, "bob-own", "bob", None);
    let results = [
        hit("fa", Some(&a), Kind::Document, Some("x")),
        hit("fb", Some(&b), Kind::Document, Some("x")),
        hit("alice-own", None, Kind::Document, Some("x")),
        hit("bob-own", None, Kind::Document, Some("x")),
        // A result claiming another library than the file's.
        hit("fb", Some(&a), Kind::Document, Some("x")),
        hit("gone", Some(&a), Kind::Document, Some("x")),
    ];
    let ids = |items: Vec<Value>| -> Vec<String> {
        items
            .iter()
            .map(|v| v["asset_id"].as_str().unwrap().to_owned())
            .collect()
    };
    // space_search in A, as bob: A's file only, never B's or anyone's
    // personal file.
    let c = ctx(&st, &a, "bob");
    let scope: Scope = {
        let (me, space) = (c.clone(), a.clone());
        std::sync::Arc::new(
            move |conn, sid| Ok(sid == Some(space.as_str()) && me.allowed_in(conn)?),
        )
    };
    assert_eq!(
        ids(checked_files(db, "bob", &results, &scope).unwrap()),
        ["fa"]
    );
    // An outsider gets nothing.
    let carol = ctx(&st, &a, "carol");
    let scope: Scope =
        std::sync::Arc::new(move |conn, sid| Ok(sid.is_some() && carol.allowed_in(conn)?));
    assert!(
        checked_files(db, "carol", &results, &scope)
            .unwrap()
            .is_empty()
    );
    // After bob leaves A, nothing of A.
    db.remove_member(&a, "bob").unwrap();
    let scope: Scope = {
        let (me, space) = (c.clone(), a.clone());
        std::sync::Arc::new(
            move |conn, sid| Ok(sid == Some(space.as_str()) && me.allowed_in(conn)?),
        )
    };
    assert!(
        checked_files(db, "bob", &results, &scope)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn merged_space_results_drop_removed_items_before_recording_counts() {
    let st = state().await;
    let db = &st.db;
    let sid = space(db, "Planning");
    upload(db, "notes", "alice", Some(&sid));
    let eid = say(db, &sid, "alice", "Review notes");
    let c = ctx(&st, &sid, "bob");
    let files = || Section {
        items: vec![file_item(&hit(
            "notes",
            Some(&sid),
            Kind::Document,
            Some("Review notes"),
        ))],
        reranked: true,
        ..Section::default()
    };
    let messages = || Section {
        items: vec![
            json!({"kind": "message", "space_id": sid, "room_id": "lobby", "event_id": eid}),
        ],
        reranked: true,
        ..Section::default()
    };
    let conn = db.lock();
    let before = c
        .finish(&conn, Some(files()), Some(messages()))
        .unwrap()
        .unwrap();
    assert_eq!(data(&before)["items"].as_array().unwrap().len(), 2);
    assert_eq!(data(&before)["files_reranked"], true);
    conn.execute("DELETE FROM library_assets WHERE id = 'notes'", [])
        .unwrap();
    conn.execute(
        "UPDATE space_events SET kind = 'deleted', text = '' WHERE id = ?1",
        [eid],
    )
    .unwrap();
    let after = c
        .finish(&conn, Some(files()), Some(messages()))
        .unwrap()
        .unwrap();
    assert_eq!(data(&after)["items"], json!([]));
    assert_eq!(data(&after)["files_reranked"], false);
    drop(conn);
    assert_eq!(
        events(db, &sid, eid).last().unwrap().1,
        "space_search: 0 files, 0 messages"
    );
}

#[tokio::test]
async fn space_search_runs_only_for_members_while_the_agent_allows_it() {
    let st = state().await;
    let db = &st.db;
    let sid = space(db, "A");
    let agent = default_agent(db, &sid);
    assert!(
        agent.allows(SPACE_SEARCH),
        "on by default: {:?}",
        agent.tools
    );
    let room = lobby(db, &sid);
    let turn = Activity::chat();
    assert!(tool(&st, &sid, &room, &person("bob"), &turn, &agent).is_some());
    // No person behind the run: no tool.
    assert!(tool(&st, &sid, &room, &Author::server("Metro"), &turn, &agent).is_none());

    // An outsider is refused, visibly, before anything is searched.
    let start = say(db, &sid, "alice", "deploy notes");
    let err = ctx(&st, &sid, "carol")
        .call(json!({"query": "deploy"}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains(REVOKED), "{err}");
    assert_eq!(
        events(db, &sid, start),
        [(
            "error".to_owned(),
            format!("{SPACE_SEARCH} refused: {REVOKED}")
        )]
    );

    // A member without connections: both parts say why, briefly; the room
    // sees the query and the counts, never content.
    let start = say(db, &sid, "alice", "more");
    let out = ctx(&st, &sid, "bob")
        .call(json!({"query": "deploy"}))
        .await
        .unwrap();
    let v = data(&output(out));
    assert_eq!(v["space_id"], sid.as_str());
    assert_eq!(v["items"], json!([]));
    let notes = v["notes"].to_string();
    assert!(
        notes.contains("hasn't chosen a media embedding model"),
        "{notes}"
    );
    assert!(
        notes.contains("hasn't chosen an embeddings model"),
        "{notes}"
    );
    assert_eq!(
        events(db, &sid, start),
        [
            ("tool_call".to_owned(), "space_search \"deploy\"".to_owned()),
            (
                "tool_result".to_owned(),
                "space_search: 0 files, 0 messages".to_owned()
            ),
        ]
    );

    // One kind only.
    let v = data(&output(
        ctx(&st, &sid, "bob")
            .call(json!({"query": "deploy", "kinds": ["files"], "limit": 3}))
            .await
            .unwrap(),
    ));
    assert!(v.get("messages_reranked").is_none() && v.get("files_reranked").is_some());

    // Bad arguments are refused without searching.
    for bad in [
        json!({}),
        json!({"query": ""}),
        json!({"query": "q", "kinds": []}),
        json!({"query": "q", "limit": 11}),
        json!({"query": "q", "space_id": "s-other"}),
    ] {
        assert!(
            ctx(&st, &sid, "bob").call(bad.clone()).await.is_err(),
            "{bad}"
        );
    }

    // The owner turns the tool off mid-run: the next call is refused.
    db.lock()
        .execute(
            "UPDATE space_agents SET tools = '[]' WHERE id = ?1",
            [&agent.id],
        )
        .unwrap();
    assert!(
        ctx(&st, &sid, "bob")
            .call(json!({"query": "deploy"}))
            .await
            .is_err()
    );
    let off = default_agent(db, &sid);
    assert!(tool(&st, &sid, &room, &person("bob"), &turn, &off).is_none());

    // An ex-member is refused too.
    db.lock()
        .execute(
            "UPDATE space_agents SET tools = ?1 WHERE id = ?2",
            params![
                serde_json::to_string(&crate::space_agents::default_tools()).unwrap(),
                agent.id
            ],
        )
        .unwrap();
    db.remove_member(&sid, "bob").unwrap();
    let err = ctx(&st, &sid, "bob")
        .call(json!({"query": "deploy"}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains(REVOKED), "{err}");
}

#[tokio::test]
async fn message_results_are_checked_again_in_this_space() {
    let st = state().await;
    let db = &st.db;
    let a = space(db, "A");
    let b = space(db, "B");
    let in_a = say(db, &a, "alice", "deploy in A");
    let in_b = say(db, &b, "alice", "deploy in B");
    let r = |event_id: i64| crate::search::SearchResult {
        space_id: Some(a.clone()),
        room_id: Some("lobby".into()),
        event_id,
        actor: "alice".into(),
        actor_id: Some("alice".into()),
        text: "deploy".into(),
        score: 0.9,
    };
    let conn = db.lock();
    let v = message_item(&conn, &a, "lobby", &r(in_a)).unwrap().unwrap();
    assert_eq!(v["ref"], format!("metro:room/{a}/lobby"));
    assert_eq!(v["room_name"], "#lobby");
    assert_eq!(v["kind"], "message");
    // Another Space's event id never resolves here.
    assert!(
        message_item(&conn, &a, "lobby", &r(in_b))
            .unwrap()
            .is_none()
    );
    // Neither does a deleted message.
    conn.execute(
        "UPDATE space_events SET kind = 'deleted' WHERE id = ?1",
        [in_a],
    )
    .unwrap();
    assert!(
        message_item(&conn, &a, "lobby", &r(in_a))
            .unwrap()
            .is_none()
    );
}
