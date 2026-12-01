use super::*;
use crate::auth::{AuthFailure, AuthFuture, HumanAuth, new_registered_token, runner_token_hash};
use crate::db::LOBBY_ID;
use crate::runners::Visibility;
use crate::{Config, Limits};

const INSTANCE: &str = "ri-00000000000000aa";

fn publish(db: &Db, key: &str) {
    let mut conn = db.lock();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    if Head::get(&tx, key).unwrap().is_none() {
        open_in(
            &tx,
            key,
            &OpenRequest {
                instance: INSTANCE.into(),
                previous_epoch: 0,
            },
        )
        .unwrap()
        .unwrap();
    }
    let head = Head::get(&tx, key).unwrap().unwrap();
    let page = protocol::Page {
        position: head.next,
        generation: 0,
        final_page: true,
        tasks: vec![],
    };
    let exchange = Exchange {
        key,
        instance: INSTANCE,
        epoch: head.session.epoch,
    };
    let (_, progress, published) = accept_in(
        &tx,
        &exchange,
        head,
        Some(page),
        vec![],
        [0; 32],
        &Inner::default(),
    )
    .unwrap();
    assert!(published);
    assert!(matches!(progress.disposition, Disposition::Ack { .. }));
    tx.commit().unwrap();
}

fn batch(db: &Db) {
    let mut conn = db.lock();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(
        sweep_batch(&tx, &Inner::default())
            .unwrap()
            .unwrap()
            .is_empty()
    );
    tx.commit().unwrap();
}

fn after(db: &Db, key: &str) -> Option<String> {
    db.lock()
        .query_row(
            "SELECT after_id FROM runner_task_publications WHERE runner_key = ?1",
            [key],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
}

#[test]
fn fresh_publications_cannot_jump_an_unfinished_sweep_even_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("paging-fair.sqlite");
    let db = Db::open(&path).unwrap();
    let sid = db.create_space("alice", "Old", 1).unwrap().id;
    db.set_runner_token(&sid, b"old-hash").unwrap().unwrap();
    let old = format!("space:{sid}");
    let fresh_sid = db.create_space("alice", "Fresh", 2).unwrap().id;
    db.set_runner_token(&fresh_sid, b"fresh-hash")
        .unwrap()
        .unwrap();
    let fresh = format!("space:{fresh_sid}");
    db.lock()
        .execute(
            "WITH RECURSIVE ids(n) AS (
             VALUES(1) UNION ALL SELECT n + 1 FROM ids WHERE n < ?5
         )
         INSERT INTO runner_tasks
           (id, space_id, room_id, started_by, agent_id, run_id, command,
            runner_key, fence, instance, reg_gen, state, created_at, start_ack)
         SELECT printf('tk-%016x', n), ?1, ?2, 'alice', 'ag-agent', 'run-1', 'true',
                ?3, (SELECT runner_drop_before FROM spaces WHERE id = ?1),
                ?4, 1, 'running', 1, 1 FROM ids",
            params![sid, LOBBY_ID, old, INSTANCE, (3 * SWEEP_BATCH + 1) as i64],
        )
        .unwrap();

    publish(&db, &old);
    batch(&db);
    assert_eq!(after(&db, &old), Some(wire::task_id(SWEEP_BATCH as u64)));
    publish(&db, &fresh);
    drop(db);

    let db = Db::open(&path).unwrap();
    for batches in 2..=3 {
        batch(&db);
        assert_eq!(
            after(&db, &old),
            Some(wire::task_id((batches * SWEEP_BATCH) as u64))
        );
        assert!(
            after(&db, &fresh).is_some(),
            "fresh publication must wait its turn"
        );
        batch(&db);
        assert!(after(&db, &fresh).is_none());
        publish(&db, &fresh);
    }
    batch(&db);
    assert!(after(&db, &old).is_none());
    assert!(after(&db, &fresh).is_some());
    batch(&db);
    assert!(after(&db, &fresh).is_none());
    assert_eq!(next_sweep_turn(&db.lock()).unwrap(), 0);
}

struct NoHuman;
impl HumanAuth for NoHuman {
    fn identity<'a>(&'a self, _: &'a str) -> AuthFuture<'a> {
        Box::pin(async { Err(AuthFailure::Rejected("runner only".into())) })
    }

    fn namespace(&self) -> &str {
        "dev"
    }
}

#[tokio::test]
async fn stale_assignment_snapshot_cannot_open_accept_or_replay_a_page() {
    let config = Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        db_path: ":memory:".into(),
        model: None,
        limits: Limits::default(),
        org_admins: vec![],
    };
    let state = AppState::new(config, Db::open_in_memory().unwrap(), Arc::new(NoHuman))
        .await
        .unwrap();
    let token = new_registered_token().unwrap();
    let hash = runner_token_hash(&token);
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    let runner_id = state
        .db
        .create_runner("alice", "Runner", Visibility::Personal, &hash, 1)
        .unwrap()
        .id;
    let sid = state.db.create_space("alice", "Main", 1).unwrap().id;
    let other = state.db.create_space("alice", "Extra", 2).unwrap().id;
    state.db.attach_runner(&sid, &runner_id, "alice").unwrap();
    let snapshot = || {
        // Use exactly the snapshot the real Runner extractor would provide.
        let (runner_id, spaces) = state
            .db
            .registered_runner_by_token_hash(&hash)
            .unwrap()
            .unwrap();
        Runner {
            credential: RunnerCredential::Registered { runner_id },
            spaces,
            protocol: 2,
        }
    };
    let stale = snapshot();
    let key = key_of(&stale);
    state.db.attach_runner(&other, &runner_id, "alice").unwrap();
    let open_body = json!({"instance": INSTANCE, "previous_epoch": 0}).to_string();
    let open_snapshot = |r| {
        open(
            State(state.clone()),
            r,
            headers.clone(),
            open_body.clone().into(),
        )
    };
    let error = open_snapshot(stale.clone())
        .await
        .unwrap_err()
        .into_response();
    assert_eq!(error.status(), StatusCode::CONFLICT);
    assert!(!error.headers().contains_key(protocol::FENCE_HEADER));
    assert!(Head::get(&state.db.lock(), &key).unwrap().is_none());

    let current = snapshot();
    assert_eq!(
        open_snapshot(current.clone()).await.unwrap().status(),
        StatusCode::OK
    );
    let head = Head::get(&state.db.lock(), &key).unwrap().unwrap();
    let page = json!({"instance": INSTANCE, "epoch": head.session.epoch, "page": {
        "position": {"snapshot": 1, "page": 0}, "gen": 0, "final": true, "tasks": []
    }})
    .to_string();
    let report = |r| {
        post(
            State(state.clone()),
            r,
            headers.clone(),
            page.clone().into(),
        )
    };
    let legacy = || {
        json!({"instance": INSTANCE, "gen": 0, "tasks": []})
            .to_string()
            .into()
    };
    let error = report(stale.clone()).await.unwrap_err().into_response();
    assert_eq!(error.status(), StatusCode::CONFLICT);
    assert!(!error.headers().contains_key(protocol::FENCE_HEADER));
    assert_eq!(
        post_report(State(state.clone()), stale, headers.clone(), legacy())
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        post_report(
            State(state.clone()),
            current.clone(),
            headers.clone(),
            legacy()
        )
        .await
        .unwrap_err()
        .into_response()
        .status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(state.tasks.last_report(&key), None);
    let after = Head::get(&state.db.lock(), &key).unwrap().unwrap();
    assert_eq!(after.next, Position::FIRST);
    assert_eq!(after.receipt, None);
    assert!(!pending_in(&state.db.lock(), &key).unwrap());

    assert_eq!(
        report(current.clone()).await.unwrap().status(),
        StatusCode::OK
    );
    let receipt = Head::get(&state.db.lock(), &key).unwrap().unwrap().receipt;
    assert!(receipt.is_some());
    // Reattaching exactly the same Space/runner pair is still a newer
    // assignment generation. Even a digest-matching replay must recheck.
    state.db.detach_runner(&other).unwrap();
    state.db.attach_runner(&other, &runner_id, "alice").unwrap();
    state.tasks.lock().reports.remove(&key);
    assert_eq!(
        report(current).await.unwrap_err().into_response().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(state.tasks.last_report(&key), None);
    assert_eq!(
        Head::get(&state.db.lock(), &key).unwrap().unwrap().receipt,
        receipt
    );
    assert_eq!(report(snapshot()).await.unwrap().status(), StatusCode::OK);
    assert!(state.tasks.last_report(&key).is_some());
}
