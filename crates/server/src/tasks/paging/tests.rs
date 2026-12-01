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
fn fresh_publications_cannot_jump_an_unfinished_sweep_after_turn_rollover_and_restart() {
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
    db.lock()
        .execute(
            "UPDATE runner_task_publications SET sweep_turn = ?2 WHERE runner_key = ?1",
            params![old, i64::MAX],
        )
        .unwrap();
    drop(db);

    let db = Db::open(&path).unwrap();
    batch(&db);
    assert_eq!(after(&db, &old), Some(wire::task_id(SWEEP_BATCH as u64)));
    let turn = db
        .lock()
        .query_row(
            "SELECT sweep_turn FROM runner_task_publications WHERE runner_key = ?1",
            [&old],
            |r| r.get::<_, rusqlite::types::Value>(0),
        )
        .unwrap();
    assert_eq!(turn, rusqlite::types::Value::Blob(vec![0; 8]));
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
    assert_eq!(
        next_sweep_turn(&db.lock()).unwrap(),
        rusqlite::types::Value::Integer(0)
    );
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

async fn state() -> AppState {
    state_on(Db::open_in_memory().unwrap()).await
}

async fn state_on(db: Db) -> AppState {
    let config = Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        db_path: ":memory:".into(),
        model: None,
        limits: Limits::default(),
        org_admins: vec![],
    };
    AppState::new(config, db, Arc::new(NoHuman)).await.unwrap()
}

fn dedicated_runner(db: &Db, token: &str) -> (Runner, axum::http::HeaderMap) {
    let spaces = vec![
        db.runner_by_token_hash(&runner_token_hash(token))
            .unwrap()
            .unwrap(),
    ];
    let runner = Runner {
        credential: RunnerCredential::Dedicated,
        spaces,
        protocol: 2,
    };
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    (runner, headers)
}

async fn terminal_reply(state: &AppState, token: &str, body: &str) -> Value {
    let (runner, headers) = dedicated_runner(&state.db, token);
    let response = post(
        State(state.clone()),
        runner,
        headers,
        body.to_owned().into(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let value: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), wire::MAX_REPORT_BYTES)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(value["progress"]["disposition"]["kind"], "ack");
    assert!(
        value.get("terminal_ids").is_none(),
        "paged receipts belong inside the ACK"
    );
    value
}

#[tokio::test]
async fn paged_sweep_leaves_legacy_provisional_registration_until_start_result() {
    let state = state().await;
    let sid = state.db.create_space("alice", "Web", 1).unwrap().id;
    let token = crate::auth::new_runner_token().unwrap();
    state
        .db
        .set_runner_token(&sid, &runner_token_hash(&token))
        .unwrap()
        .unwrap();
    let (runner, headers) = dedicated_runner(&state.db, &token);
    let key = key_of(&runner);
    let Inserted::Task { id, .. } = insert_starting(
        &state,
        NewTask {
            space_id: sid.clone(),
            room_id: LOBBY_ID.into(),
            started_by: "alice".into(),
            agent_id: "ag-agent".into(),
            run_id: "run-1".into(),
            label: None,
            command: "true".into(),
            expected_fence: None,
        },
    )
    .await
    .unwrap() else {
        panic!("task insertion failed")
    };
    let waiter = state
        .jobs
        .enqueue_at(
            &sid,
            state.db.runner_queue_version(&sid).unwrap().unwrap(),
            wire::START_JOB,
            json!({"task_id": id, "command": "true"}),
        )
        .unwrap();
    let (job, _) = claim(
        &state,
        runner.clone(),
        &headers,
        br#"{"runner":{"features":["tasks_v1"]}}"#,
    )
    .await
    .unwrap();
    let job = job.unwrap();
    let running = json!({
        "id": id, "space_id": sid, "state": "running", "started_at": now_ms(),
        "tail": "running", "output_bytes": 7,
    });
    let report = post_report(
        State(state.clone()),
        runner.clone(),
        headers.clone(),
        json!({"instance": INSTANCE, "gen": 1, "tasks": [running]})
            .to_string()
            .into(),
    )
    .await
    .unwrap();
    assert_eq!(report.status(), StatusCode::OK);
    let row = get_in(&state.db.lock(), &id).unwrap().unwrap();
    assert_eq!(row.state, TaskState::Running);
    assert_eq!(row.instance.as_deref(), Some(INSTANCE));
    assert_eq!(row.reg_gen, Some(1));
    assert!(!row.start_ack);

    let response = open(
        State(state.clone()),
        runner.clone(),
        headers.clone(),
        json!({"instance": INSTANCE, "previous_epoch": 0})
            .to_string()
            .into(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let epoch = protocol::OpenReply::parse(
        &axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap(),
    )
    .unwrap()
    .epoch;
    let page = |snapshot, entry: &Value| {
        json!({"instance": INSTANCE, "epoch": epoch, "page": {
        "position": {"snapshot": snapshot, "page": 0}, "gen": 2, "final": true, "tasks": [entry],
    }}).to_string()
    };
    let first = terminal_reply(&state, &token, &page(1, &running)).await;
    assert!(
        first["progress"]["disposition"]
            .get("terminal_ids")
            .is_none()
    );
    assert_eq!(first["orders"]["stop"], json!([]));
    assert_eq!(first["orders"]["forget"], json!([]));
    assert!(origin(&state.db.lock(), &id).unwrap().seen_epoch.is_none());
    assert!(state.tasks.live_output(&key, &id).is_none());
    let counts = || {
        let db = state.db.lock();
        let events = db
            .query_row(
                "SELECT count(*) FROM space_events WHERE space_id = ?1 AND kind = 'task_ended'",
                [&sid],
                |r| r.get::<_, i64>(0),
            )
            .unwrap();
        let wakes = db
            .query_row(
                "SELECT count(*) FROM pending_wakes WHERE task_id = ?1",
                [&id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap();
        (events, wakes)
    };
    assert!(sweep_once(&state).await.unwrap());
    assert_eq!(get_in(&state.db.lock(), &id).unwrap().unwrap(), row);
    assert_eq!(counts(), (0, 0));

    let result = StartResult {
        task_id: id.clone(),
        instance: INSTANCE.into(),
        generation: 2,
        state: StartState::Running,
        exit_code: None,
        signal: None,
        tail: "running".into(),
        output_bytes: 7,
    };
    complete(
        &state,
        runner,
        &headers,
        job.id,
        crate::jobs::JobOutcome {
            ok: true,
            output: serde_json::to_string(&result).unwrap(),
        },
    )
    .await
    .unwrap()
    .unwrap();
    let accepted = waiter.await.unwrap();
    let result = StartResult::parse(accepted.output.as_bytes()).unwrap();
    assert!(matches!(
        start_succeeded(&state, &id, &key, result).await.unwrap(),
        Started::Running(_)
    ));
    let terminal = page(
        2,
        &json!({
            "id": id, "space_id": sid, "state": "ended", "started_at": now_ms(),
            "ended_at": now_ms(), "ended": {"how": "exited", "code": 0}, "tail": "", "output_bytes": 0,
        }),
    );
    for _ in 0..2 {
        let reply = terminal_reply(&state, &token, &terminal).await;
        assert_eq!(
            reply["progress"]["disposition"]["terminal_ids"],
            json!([id])
        );
        assert_eq!(counts(), (1, 1));
    }
}

#[tokio::test]
async fn both_channels_defer_stale_registration_before_any_task_effect() {
    for paged in [false, true] {
        let state = state().await;
        let sid = state.db.create_space("alice", "Web", 1).unwrap().id;
        let token = crate::auth::new_runner_token().unwrap();
        state
            .db
            .set_runner_token(&sid, &runner_token_hash(&token))
            .unwrap()
            .unwrap();
        let (runner, headers) = dedicated_runner(&state.db, &token);
        let key = key_of(&runner);
        let Inserted::Task { id, .. } = insert_starting(
            &state,
            NewTask {
                space_id: sid.clone(),
                room_id: LOBBY_ID.into(),
                started_by: "alice".into(),
                agent_id: "ag-agent".into(),
                run_id: "run-1".into(),
                label: None,
                command: "true".into(),
                expected_fence: None,
            },
        )
        .await
        .unwrap() else {
            panic!("task insertion failed")
        };
        start_succeeded(
            &state,
            &id,
            &key,
            StartResult {
                task_id: id.clone(),
                instance: INSTANCE.into(),
                generation: 2,
                state: StartState::Running,
                exit_code: None,
                signal: None,
                tail: "current".into(),
                output_bytes: 7,
            },
        )
        .await
        .unwrap();
        let epoch = paged.then(|| {
            open_in(
                &state.db.lock(),
                &key,
                &OpenRequest {
                    instance: INSTANCE.into(),
                    previous_epoch: 0,
                },
            )
            .unwrap()
            .unwrap()
            .epoch
        });
        let row_before = get_in(&state.db.lock(), &id).unwrap().unwrap();
        let counts =
            || {
                let db = state.db.lock();
                let ends = db.query_row(
                "SELECT count(*) FROM space_events WHERE space_id = ?1 AND kind = 'task_ended'",
                [&sid], |r| r.get::<_, i64>(0),
            ).unwrap();
                let wakes = db
                    .query_row(
                        "SELECT count(*) FROM pending_wakes WHERE task_id = ?1",
                        [&id],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap();
                (ends, wakes)
            };
        let report =
            async |snapshot, generation, task: &Value| {
                let mut response =
                    if let Some(epoch) = epoch {
                        terminal_reply(&state, &token, &json!({
                    "instance": INSTANCE, "epoch": epoch, "page": {
                        "position": {"snapshot": snapshot, "page": 0}, "gen": generation,
                        "final": true, "tasks": [task],
                    },
                }).to_string()).await
                    } else {
                        let res = post_report(
                            State(state.clone()),
                            runner.clone(),
                            headers.clone(),
                            json!({
                                "instance": INSTANCE, "gen": generation, "tasks": [task],
                            })
                            .to_string()
                            .into(),
                        )
                        .await
                        .unwrap();
                        assert_eq!(res.status(), StatusCode::OK);
                        serde_json::from_slice(
                            &axum::body::to_bytes(res.into_body(), wire::MAX_REPORT_BYTES)
                                .await
                                .unwrap(),
                        )
                        .unwrap()
                    };
                let ids = if paged {
                    response["progress"]["disposition"]["terminal_ids"].take()
                } else {
                    response["terminal_ids"].take()
                };
                let orders = if paged {
                    &response["orders"]
                } else {
                    &response
                };
                assert_eq!(orders["stop"], json!([]));
                assert_eq!(orders["forget"], json!([]));
                ids
            };
        let running = json!({"id": id, "space_id": sid, "state": "running",
            "started_at": now_ms(), "tail": "stale", "output_bytes": 5});
        assert!(report(1, 1, &running).await.is_null());
        assert_eq!(
            state.tasks.live_output(&key, &id),
            Some((Some("current".into()), 7))
        );
        state.tasks.lock().live.remove(&(key.clone(), id.clone()));
        assert!(report(1, 1, &running).await.is_null());
        assert!(
            state.tasks.live_output(&key, &id).is_none(),
            "stale replay refilled the cache"
        );
        sweep_once(&state).await.unwrap();
        let end = json!({"id": id, "space_id": sid, "state": "ended", "started_at": now_ms(),
            "ended_at": now_ms(), "ended": {"how": "exited", "code": 0}, "tail": "", "output_bytes": 0});
        assert!(report(2, 1, &end).await.is_null());
        sweep_once(&state).await.unwrap();
        assert_eq!(get_in(&state.db.lock(), &id).unwrap().unwrap(), row_before);
        assert!(origin(&state.db.lock(), &id).unwrap().seen_epoch.is_none());
        assert!(state.tasks.live_output(&key, &id).is_none());
        assert_eq!(counts(), (0, 0));
        for _ in 0..2 {
            assert_eq!(report(3, 2, &end).await, json!([id]));
            assert_eq!(counts(), (1, 1));
        }
        let row = get_in(&state.db.lock(), &id).unwrap().unwrap();
        assert_eq!(row.state, TaskState::Exited);
        assert_eq!(row.final_tail.as_deref(), Some(""));
    }
}

#[tokio::test]
async fn terminal_receipts_replay_the_original_ids_through_binding_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("terminal-receipt.sqlite");
    let state = state_on(Db::open(&path).unwrap()).await;
    let sid = state.db.create_space("alice", "Web", 1).unwrap().id;
    let token = crate::auth::new_runner_token().unwrap();
    state
        .db
        .set_runner_token(&sid, &runner_token_hash(&token))
        .unwrap()
        .unwrap();
    let (runner, headers) = dedicated_runner(&state.db, &token);
    let key = key_of(&runner);
    let mut starts = Vec::new();
    let mut epoch = 0;
    for paged in [false, true] {
        let Inserted::Task { id, .. } = insert_starting(
            &state,
            NewTask {
                space_id: sid.clone(),
                room_id: LOBBY_ID.into(),
                started_by: "alice".into(),
                agent_id: "ag-agent".into(),
                run_id: "run-1".into(),
                label: None,
                command: "true".into(),
                expected_fence: None,
            },
        )
        .await
        .unwrap() else {
            panic!("task insertion failed")
        };
        let wait = state
            .jobs
            .enqueue_at(
                &sid,
                state.db.runner_queue_version(&sid).unwrap().unwrap(),
                wire::START_JOB,
                json!({"task_id": id, "command": "true"}),
            )
            .unwrap();
        let mut advert = json!({"features": ["tasks_v1"]});
        if paged {
            protocol::advertise(advert.as_object_mut().unwrap(), INSTANCE).unwrap();
        }
        let (job, _) = claim(
            &state,
            runner.clone(),
            &headers,
            json!({"runner": advert}).to_string().as_bytes(),
        )
        .await
        .unwrap();
        starts.push((id, job.unwrap(), wait));
        if !paged {
            let out = open(
                State(state.clone()),
                runner.clone(),
                headers.clone(),
                json!({"instance": INSTANCE, "previous_epoch": 0})
                    .to_string()
                    .into(),
            )
            .await
            .unwrap();
            epoch = protocol::OpenReply::parse(
                &axum::body::to_bytes(out.into_body(), 1024).await.unwrap(),
            )
            .unwrap()
            .epoch;
        }
    }
    let ids: Vec<_> = starts.iter().map(|(id, _, _)| id.clone()).collect();
    let entries: Vec<_> = ids
        .iter()
        .zip(["", "known tail"])
        .map(|(id, tail)| {
            json!({
                "id": id, "space_id": sid, "state": "ended", "started_at": now_ms(),
                "ended_at": now_ms(), "tail": tail, "output_bytes": tail.len(),
                "ended": {"how": "exited", "code": 0}
            })
        })
        .collect();
    let page = |snapshot, number, final_page, tasks: &[Value]| {
        json!({"instance": INSTANCE, "epoch": epoch, "page": {
            "position": {"snapshot": snapshot, "page": number}, "gen": 2, "final": final_page, "tasks": tasks
        }})
        .to_string()
    };
    let first = page(1, 0, false, &entries);
    let original = terminal_reply(&state, &token, &first).await;
    assert!(
        original["progress"]["disposition"]
            .get("terminal_ids")
            .is_none()
    );
    assert!(original["orders"]["stop"].as_array().unwrap().is_empty());
    assert!(original["orders"]["forget"].as_array().unwrap().is_empty());
    for id in &ids {
        let row = get_in(&state.db.lock(), id).unwrap().unwrap();
        assert!(row.state.is_live() && !row.start_ack);
        assert!(origin(&state.db.lock(), id).unwrap().seen_epoch.is_none());
        assert!(state.tasks.live_output(&key, id).is_none());
    }
    for ((id, job, wait), (status, tail)) in starts.into_iter().zip([
        (StartState::Exited, ""),
        (StartState::Running, "provisional"),
    ]) {
        let result = StartResult {
            task_id: id.clone(),
            instance: INSTANCE.into(),
            generation: 2,
            state: status,
            exit_code: (status == StartState::Exited).then_some(0),
            signal: None,
            tail: tail.into(),
            output_bytes: tail.len() as u64,
        };
        complete(
            &state,
            runner.clone(),
            &headers,
            job.id,
            crate::jobs::JobOutcome {
                ok: true,
                output: serde_json::to_string(&result).unwrap(),
            },
        )
        .await
        .unwrap()
        .unwrap();
        let accepted = wait.await.unwrap();
        start_succeeded(
            &state,
            &id,
            &key,
            StartResult::parse(accepted.output.as_bytes()).unwrap(),
        )
        .await
        .unwrap();
    }
    let replay = terminal_reply(&state, &token, &first).await;
    assert!(
        replay["progress"]["disposition"]
            .get("terminal_ids")
            .is_none()
    );
    // Mimic a database written before the terminal-receipt column was
    // introduced, leaving the original retirement trigger in place.
    state
        .db
        .lock()
        .execute_batch(
            "DROP TRIGGER runner_task_paging_retire_terminal_receipt;
         ALTER TABLE runner_task_paging DROP COLUMN receipt_terminal_ids;",
        )
        .unwrap();
    drop(state);

    let state = state_on(Db::open(&path).unwrap()).await;
    let replay = terminal_reply(&state, &token, &first).await;
    assert!(
        replay["progress"]["disposition"]
            .get("terminal_ids")
            .is_none()
    );
    terminal_reply(&state, &token, &page(1, 1, true, &[])).await;
    sweep_once(&state).await.unwrap();
    assert_eq!(
        get_in(&state.db.lock(), &ids[1]).unwrap().unwrap().state,
        TaskState::Running,
        "a result binding after the partial page must survive that snapshot's sweep"
    );
    let second = page(2, 0, true, &entries);
    let confirmed = terminal_reply(&state, &token, &second).await;
    assert_eq!(
        confirmed["progress"]["disposition"]["terminal_ids"],
        json!(ids)
    );
    assert_eq!(
        get_in(&state.db.lock(), &ids[0])
            .unwrap()
            .unwrap()
            .final_tail
            .as_deref(),
        Some("")
    );
    let wake_count = |db: &Db| {
        db.lock()
            .query_row(
                "SELECT count(*) FROM pending_wakes WHERE task_id = ?1",
                [&ids[1]],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(wake_count(&state.db), 1);
    drop(state);

    let state = state_on(Db::open(&path).unwrap()).await;
    let replacement = crate::auth::new_runner_token().unwrap();
    state
        .db
        .set_runner_token(&sid, &runner_token_hash(&replacement))
        .unwrap()
        .unwrap();
    let stale = post(State(state.clone()), runner, headers, second.clone().into())
        .await
        .unwrap_err();
    assert_eq!(stale.into_response().status(), StatusCode::UNAUTHORIZED);
    let replay = terminal_reply(&state, &replacement, &second).await;
    assert_eq!(
        replay["progress"]["disposition"]["terminal_ids"],
        json!(ids)
    );
    assert_eq!(
        wake_count(&state.db),
        1,
        "replay must not enqueue another wake"
    );
    state.db.clear_runner_token(&sid).unwrap().unwrap();
    let cleared: (Option<String>, Option<i64>) = state.db.lock().query_row(
        "SELECT receipt_terminal_ids, receipt_snapshot FROM runner_task_paging WHERE runner_key = ?1",
        [&key], |r| Ok((r.get(0)?, r.get(1)?)),
    ).unwrap();
    assert_eq!(
        cleared,
        (None, None),
        "retirement must clear both receipt fields"
    );
}

#[tokio::test]
async fn legacy_claim_handover_defers_until_the_job_result_binds_the_instance() {
    let state = state().await;
    let sid = state.db.create_space("alice", "Web", 1).unwrap().id;
    let token = crate::auth::new_runner_token().unwrap();
    let generation = state
        .db
        .set_runner_token(&sid, &runner_token_hash(&token))
        .unwrap()
        .unwrap();
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    let runner = Runner {
        credential: RunnerCredential::Dedicated,
        spaces: vec![(sid.clone(), generation)],
        protocol: 2,
    };
    let key = key_of(&runner);
    let mut ids = Vec::new();
    for _ in 0..3 {
        let Inserted::Task { id, .. } = insert_starting(
            &state,
            NewTask {
                space_id: sid.clone(),
                room_id: LOBBY_ID.into(),
                started_by: "alice".into(),
                agent_id: "ag-agent".into(),
                run_id: "run-1".into(),
                label: None,
                command: "true".into(),
                expected_fence: None,
            },
        )
        .await
        .unwrap() else {
            panic!("task insertion failed")
        };
        ids.push(id);
    }
    let mut jobs = Vec::new();
    for id in &ids[..2] {
        let waiter = state
            .jobs
            .enqueue_at(
                &sid,
                state.db.runner_queue_version(&sid).unwrap().unwrap(),
                wire::START_JOB,
                json!({"task_id": id, "command": "true"}),
            )
            .unwrap();
        let (job, offer) = claim(
            &state,
            runner.clone(),
            &headers,
            br#"{"runner":{"features":["tasks_v1"]}}"#,
        )
        .await
        .unwrap();
        assert_eq!(offer, None);
        jobs.push((job.unwrap(), waiter));
    }
    let response = open(
        State(state.clone()),
        runner.clone(),
        headers.clone(),
        json!({"instance": INSTANCE, "previous_epoch": 0})
            .to_string()
            .into(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let epoch = protocol::OpenReply::parse(
        &axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap(),
    )
    .unwrap()
    .epoch;
    let entries: Vec<_> = ids
        .iter()
        .map(|id| {
            json!({
                "id": id, "space_id": sid, "state": "running", "started_at": now_ms(),
                "tail": "unverified tail", "output_bytes": 15,
            })
        })
        .collect();
    let page = |snapshot, number, final_page, entries: &[Value]| {
        json!({
            "instance": INSTANCE, "epoch": epoch, "page": {
                "position": {"snapshot": snapshot, "page": number}, "gen": 2,
                "final": final_page, "tasks": entries,
            },
        })
        .to_string()
    };
    let report = async |body: &str| {
        let response = post(
            State(state.clone()),
            runner.clone(),
            headers.clone(),
            body.to_owned().into(),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let (progress, orders) = protocol::Reply::parse(
            &axum::body::to_bytes(response.into_body(), wire::MAX_REPORT_BYTES)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(matches!(
            progress.unwrap().disposition,
            Disposition::Ack { .. }
        ));
        orders
    };
    let first = page(1, 0, false, &entries);
    for _ in 0..2 {
        // Includes exact replay before either result binds.
        let orders = report(&first).await;
        assert_eq!(orders.stop.as_slice(), std::slice::from_ref(&ids[2]));
        assert_eq!(orders.forget, orders.stop);
    }
    for id in &ids[..2] {
        let row = get_in(&state.db.lock(), id).unwrap().unwrap();
        assert_eq!(row.state, TaskState::Starting);
        assert!(row.instance.is_none() && row.reg_gen.is_none());
        assert!(origin(&state.db.lock(), id).unwrap().seen_epoch.is_none());
        assert!(state.tasks.live_output(&key, id).is_none());
    }

    let other = "ri-00000000000000bb";
    for ((job, waiter), (id, instance)) in jobs.into_iter().zip(ids.iter().zip([INSTANCE, other])) {
        let result = StartResult {
            task_id: id.clone(),
            instance: instance.into(),
            generation: 1,
            state: StartState::Running,
            exit_code: None,
            signal: None,
            tail: "from result".into(),
            output_bytes: 11,
        };
        complete(
            &state,
            runner.clone(),
            &headers,
            job.id,
            crate::jobs::JobOutcome {
                ok: true,
                output: serde_json::to_string(&result).unwrap(),
            },
        )
        .await
        .unwrap()
        .unwrap();
        let accepted = waiter.await.unwrap();
        let result = StartResult::parse(accepted.output.as_bytes()).unwrap();
        assert!(matches!(
            start_succeeded(&state, id, &key, result).await.unwrap(),
            Started::Running(_)
        ));
    }
    // Replaying a formerly deferred page must not install that old tail
    // after binding, even if there is no cached output to protect.
    state
        .tasks
        .lock()
        .live
        .remove(&(key.clone(), ids[0].clone()));
    let orders = report(&first).await;
    assert_eq!(orders.stop.len(), 2);
    assert!(orders.stop.contains(&ids[1]) && orders.stop.contains(&ids[2]));
    assert_eq!(orders.forget, orders.stop);
    assert!(state.tasks.live_output(&key, &ids[0]).is_none());
    report(&page(1, 1, true, &[])).await;
    sweep_once(&state).await.unwrap();
    for id in &ids[..2] {
        assert_eq!(
            get_in(&state.db.lock(), id).unwrap().unwrap().state,
            TaskState::Running
        );
    }

    let orders = report(&page(2, 0, true, &entries[..2])).await;
    assert_eq!(orders.stop.as_slice(), std::slice::from_ref(&ids[1]));
    assert_eq!(orders.forget, orders.stop);
    sweep_once(&state).await.unwrap();
    assert_eq!(
        get_in(&state.db.lock(), &ids[0]).unwrap().unwrap().state,
        TaskState::Running
    );
    assert_eq!(
        get_in(&state.db.lock(), &ids[1])
            .unwrap()
            .unwrap()
            .stop_reason
            .as_deref(),
        Some(reason::RUNNER_RESTARTED)
    );
}

#[tokio::test]
async fn stale_assignment_snapshot_cannot_open_accept_or_replay_a_page() {
    let state = state().await;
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
