use rusqlite::params;

use super::*;
use crate::db::Db;
use crate::meta::prefs::{self, AccessBody};

fn at(kind: Kind, id: &str, start: usize, end: usize) -> Ref {
    Ref {
        kind,
        id: id.into(),
        start,
        end,
    }
}

/// Alice's Space "Design" (bob a member) with room "plans", a Page and a
/// file; alice's personal Page and file; carol's Space "Ops". Ids.
struct World {
    db: Db,
    design: String,
    ops: String,
    /// `<design>/<plans room id>`.
    plans: String,
}

fn world() -> World {
    let db = Db::open_in_memory().unwrap();
    let Ok(design) = db.create_space("alice", "Design", 10) else {
        panic!("space");
    };
    db.add_member(&design.id, "bob", 10).ok().unwrap();
    let Ok(ops) = db.create_space("carol", "Ops", 10) else {
        panic!("space");
    };
    let Ok(plans) = db.create_room(&design.id, "plans", None, 50, 50) else {
        panic!("room");
    };
    let plans = format!("{}/{}", design.id, plans.id);
    {
        let conn = db.lock();
        let page = |id: &str, owner: Option<&str>, space: Option<&str>, title: &str| {
            conn.execute(
                "INSERT INTO pages (id, scope, owner_id, space_id, creator_id, title, head_version,
                                    created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'alice', ?5, 1, 1, 1)",
                params![
                    id,
                    if owner.is_some() { "personal" } else { "space" },
                    owner,
                    space,
                    title
                ],
            )
            .unwrap();
        };
        page("pg-space", None, Some(&design.id), "Roadmap");
        page("pg-mine", Some("alice"), None, "Diary");
        page("pg-ops", None, Some(&ops.id), "Runbook");
        let file = |id: &str, up: &str, space: Option<&str>, name: &str, mime: &str| {
            conn.execute(
                "INSERT INTO library_assets (id, uploader_id, space_id, name, kind, mime_type,
                                             size_bytes, sha256, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'png', ?5, 1, 'x', 1)",
                params![id, up, space, name, mime],
            )
            .unwrap();
        };
        file("as-space", "bob", Some(&design.id), "mock.png", "image/png");
        file("as-mine", "alice", None, "notes.png", "image/png");
        file("as-bob", "bob", None, "bob.png", "image/png");
    }
    World {
        plans,
        design: design.id,
        ops: ops.id,
        db,
    }
}

fn shown(db: &Db, user: &str) {
    let body = AccessBody {
        notice_shown: Some(true),
        ..Default::default()
    };
    prefs::put(&mut db.lock(), user, &body).unwrap().unwrap();
}

fn found(w: &World, user: &str, scope: &Scope, kind: Kind, id: &str) -> bool {
    resolve_in(&w.db.lock(), user, scope, kind, id)
        .unwrap()
        .is_some()
}

#[test]
fn a_space_message_tags_only_that_spaces_items() {
    let w = world();
    let here = Scope::Space(w.design.clone());
    for (kind, id) in [
        (Kind::Room, w.plans.as_str()),
        (Kind::Page, "pg-space"),
        (Kind::File, "as-space"),
    ] {
        assert!(found(&w, "bob", &here, kind, id), "{id}");
        // Not a member: nothing.
        assert!(!found(&w, "carol", &here, kind, id), "{id}");
    }
    // Personal items, Spaces and another Space's items are out of scope.
    for (kind, id) in [
        (Kind::Page, "pg-mine"),
        (Kind::File, "as-mine"),
        (Kind::Space, w.design.as_str()),
        (Kind::Page, "pg-ops"),
    ] {
        assert!(!found(&w, "alice", &here, kind, id), "{id}");
    }
    let elsewhere = w.plans.replace(&w.design, &w.ops);
    assert!(!found(&w, "alice", &here, Kind::Room, &elsewhere));
    let names: Vec<_> = suggest_in(&w.db.lock(), "bob", &here, "")
        .unwrap()
        .into_iter()
        .map(|i| (i.kind, i.name))
        .collect();
    assert!(names.contains(&(Kind::Room, "plans".into())));
    assert!(names.contains(&(Kind::Page, "Roadmap".into())));
    assert!(names.contains(&(Kind::File, "mock.png".into())));
    assert!(names.iter().all(|(k, _)| *k != Kind::Space));
    assert!(!names.iter().any(|(_, n)| n == "Diary" || n == "bob.png"));
    // Not a member: no suggestions.
    assert!(
        suggest_in(&w.db.lock(), "carol", &here, "")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn chat_tags_own_items_and_granted_spaces_only() {
    let w = world();
    let chat = Scope::Chat;
    // Own items without the grant; Space items need it.
    assert!(found(&w, "alice", &chat, Kind::Page, "pg-mine"));
    assert!(found(&w, "alice", &chat, Kind::File, "as-mine"));
    assert!(!found(&w, "alice", &chat, Kind::File, "as-bob"));
    assert!(!found(&w, "alice", &chat, Kind::Space, &w.design));
    assert!(!found(&w, "alice", &chat, Kind::Page, "pg-space"));
    shown(&w.db, "alice");
    assert!(found(&w, "alice", &chat, Kind::Space, &w.design));
    assert!(found(&w, "alice", &chat, Kind::Page, "pg-space"));
    assert!(found(&w, "alice", &chat, Kind::File, "as-space"));
    assert!(found(&w, "alice", &chat, Kind::Room, &w.plans));
    // Never a Space one isn't in.
    assert!(!found(&w, "alice", &chat, Kind::Space, &w.ops));
    assert!(!found(&w, "alice", &chat, Kind::Page, "pg-ops"));
    let items = suggest_in(&w.db.lock(), "alice", &chat, "").unwrap();
    assert!(
        items
            .iter()
            .any(|i| i.kind == Kind::Space && i.name == "Design")
    );
    assert!(items.iter().any(|i| i.name == "Diary"));
    assert!(!items.iter().any(|i| i.name == "Ops" || i.name == "Runbook"));
    // An excluded Space drops out with its items.
    let exclude = AccessBody {
        excluded_space_ids: Some(vec![w.design.clone()]),
        ..Default::default()
    };
    prefs::put(&mut w.db.lock(), "alice", &exclude)
        .unwrap()
        .unwrap();
    assert!(!found(&w, "alice", &chat, Kind::Space, &w.design));
    assert!(!found(&w, "alice", &chat, Kind::File, "as-space"));
    let items = suggest_in(&w.db.lock(), "alice", &chat, "").unwrap();
    assert!(
        items
            .iter()
            .all(|i| i.space_id.is_none() && i.kind != Kind::Space)
    );
    // The query narrows, literally.
    let items = suggest_in(&w.db.lock(), "alice", &chat, "dia").unwrap();
    assert_eq!(items.len(), 1);
    assert!(
        suggest_in(&w.db.lock(), "alice", &chat, "%")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn picker_limits_only_eligible_matches_and_labels_reply_threads() {
    let w = world();
    shown(&w.db, "alice");
    w.db.add_member(&w.ops, "alice", 10).unwrap();
    prefs::put(
        &mut w.db.lock(),
        "alice",
        &AccessBody {
            excluded_space_ids: Some(vec![w.ops.clone()]),
            ..Default::default()
        },
    )
    .unwrap()
    .unwrap();
    let anchor =
        w.db.append_event(
            &w.design,
            "lobby",
            crate::db::kind::MESSAGE,
            &crate::db::Author::server("Alice"),
            "Planning the rollout",
            &crate::db::Addressed::room(),
        )
        .unwrap();
    let (thread, _) =
        crate::replies::get_or_create(&w.db, &w.design, "lobby", anchor.id, "alice", 10)
            .unwrap()
            .unwrap();
    let conn = w.db.lock();
    conn.execute(
        "UPDATE pages SET title = 'Planning' WHERE id = 'pg-space'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE library_assets SET name = 'Planning.png' WHERE id = 'as-space'",
        [],
    )
    .unwrap();
    for n in 0..(SUGGEST_MAX * 4 + 1) {
        let id = format!("more-{n}");
        conn.execute(
            "INSERT INTO space_rooms (space_id, id, name, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![w.ops, id, format!("Planning {n}"), i64::MAX],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pages (id, scope, space_id, creator_id, title, head_version, created_at, updated_at)
             VALUES (?1, 'space', ?2, 'alice', 'Planning', 1, 2, 2)",
            params![id, w.ops],
        ).unwrap();
        conn.execute(
            "INSERT INTO library_assets (id, uploader_id, space_id, name, kind, mime_type, size_bytes, sha256, created_at)
             VALUES (?1, 'alice', ?2, 'Planning.png', 'png', 'image/png', 1, 'x', 2)",
            params![id, w.ops],
        ).unwrap();
    }
    for scope in [Scope::Chat, Scope::Space(w.design.clone())] {
        let items = suggest_in(&conn, "alice", &scope, "planning").unwrap();
        let tag = &items.iter().find(|i| i.kind == Kind::Room).unwrap();
        assert_eq!(tag.id, format!("{}/{}", w.design, thread.id));
        assert_eq!(tag.name, "Reply in #lobby: Planning the rollout");
        let text = format!("#{}", tag.name);
        assert_eq!(
            check_in(
                &conn,
                "alice",
                &scope,
                &text,
                &[at(Kind::Room, &tag.id, 0, text.len())]
            )
            .unwrap(),
            Ok(())
        );
        assert!(items.iter().any(|i| i.id == "pg-space"));
        assert!(items.iter().any(|i| i.id == "as-space"));
        assert!(
            items
                .iter()
                .all(|i| i.space_id.as_deref() == Some(w.design.as_str()))
        );
    }
}

#[test]
fn ranges_move_onto_the_trimmed_text_and_must_be_hash_tokens() {
    let raw = "  ask #Design about it ";
    let out = normalize(raw, vec![at(Kind::Space, "s-1", 6, 13)]).unwrap();
    assert_eq!(out, vec![at(Kind::Space, "s-1", 4, 11)]);
    assert_eq!(&raw.trim()[4..11], "#Design");
    let raw = "ask #Design, then x#Ops";
    for bad in [
        at(Kind::Space, "s-1", 5, 11),  // no #
        at(Kind::Space, "s-1", 4, 8),   // not a whole token
        at(Kind::Space, "s-1", 19, 23), // glued to a word
        at(Kind::Space, "s-1", 4, 40),  // past the text
        at(Kind::Space, "s-1", 4, 5),   // just "#"
        at(Kind::Space, "", 4, 11),
    ] {
        assert!(normalize(raw, vec![bad.clone()]).is_err(), "{bad:?}");
    }
    assert!(
        normalize(
            raw,
            vec![at(Kind::Space, "s-1", 4, 11), at(Kind::Space, "s-2", 4, 11)]
        )
        .is_err()
    );
    let many = (0..=MAX).map(|_| at(Kind::Space, "s-1", 4, 11)).collect();
    assert!(normalize(raw, many).is_err());
}

#[test]
fn labels_must_be_the_current_name_never_retargeted() {
    let w = world();
    shown(&w.db, "alice");
    let conn = w.db.lock();
    let ok = |text: &str, r: Ref| check_in(&conn, "alice", &Scope::Chat, text, &[r]).unwrap();
    assert_eq!(ok("see #Design", at(Kind::Space, &w.design, 4, 11)), Ok(()));
    // Renamed or a different spelling: refused.
    assert_eq!(
        ok("see #design", at(Kind::Space, &w.design, 4, 11)),
        Err(Refused::Stale)
    );
    // Not in scope: refused, whatever the label says.
    assert_eq!(
        ok("see #Ops", at(Kind::Space, &w.ops, 4, 8)),
        Err(Refused::Stale)
    );
    assert_eq!(
        for_model("see #Design", &[at(Kind::Space, &w.design, 4, 11)]),
        vec![json!({"name": "Design", "kind": "space", "id": w.design})]
    );
}

#[test]
fn agent_links_keep_only_what_the_initiator_may_tag_here() {
    let w = world();
    let conn = w.db.lock();
    let here = Scope::Space(w.design.clone());
    let text = format!(
        "See [the mock](metro:file/as-space), [diary](metro:page/pg-mine), \
         [x](metro:bogus/1), [ops](metro:space/{ops}) and `[code](metro:file/as-mine)`.\n\
         ```\n[fenced](metro:page/pg-ops)\n```",
        ops = w.ops
    );
    let out = sanitize_reply_in(&conn, Some("bob"), &here, &text).unwrap();
    assert!(
        out.starts_with(
            "See [the mock](metro:file/as-space), diary, x, ops and `[code](metro:file/as-mine)`."
        ),
        "{out}"
    );
    assert!(
        out.contains("[fenced](metro:page/pg-ops)"),
        "code stays as written"
    );
    // Nobody behind the run: nothing is valid.
    let none = sanitize_reply_in(&conn, None, &here, "[m](metro:file/as-space)").unwrap();
    assert_eq!(none, "m");
    // Plain text and ordinary links are untouched.
    let plain = "a [link](https://example.com) and ](metro: alone";
    assert_eq!(
        sanitize_reply_in(&conn, Some("bob"), &here, plain).unwrap(),
        plain
    );
}

#[test]
fn agent_search_refs_are_valid_tags() {
    // One format: what space_search and spaces_search return is what a reply may link.
    let w = world();
    let conn = w.db.lock();
    let here = Scope::Space(w.design.clone());
    let (sid, rid) = w.plans.split_once('/').unwrap();
    let text = format!(
        "[mock]({}) and [plans]({})",
        crate::agent_search::asset_ref("as-space"),
        crate::agent_search::room_ref(sid, rid)
    );
    assert_eq!(
        sanitize_reply_in(&conn, Some("bob"), &here, &text).unwrap(),
        text
    );
}
