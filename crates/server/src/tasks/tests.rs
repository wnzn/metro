//! Reconciliation, hooks and the sweeper against a real database (§8.2).

use super::*;
use crate::db::LOBBY_ID;
use crate::runners::Visibility;
use metro_runner_ext::tasks::{StartResult, StartState};

const INSTANCE: &str = "ri-00000000000000aa";
const OTHER_INSTANCE: &str = "ri-00000000000000bb";

struct Fixture {
    db: Db,
    sid: String,
    runner_id: String,
    key: String,
}

fn fixture() -> Fixture {
    let db = Db::open_in_memory().unwrap();
    let space = db.create_space("alice", "Web", 10).unwrap();
    db.add_member(&space.id, "bob", 10).unwrap();
    let runner = db
        .create_runner("alice", "Laptop", Visibility::Personal, b"hash-1", 10)
        .unwrap();
    assert!(matches!(
        db.attach_runner(&space.id, &runner.id, "alice").unwrap(),
        crate::runners::Attach::Attached(..)
    ));
    Fixture {
        key: format!("runner:{}", runner.id),
        runner_id: runner.id,
        sid: space.id,
        db,
    }
}

impl Fixture {
    fn start(&self, by: &str, command: &str) -> String {
        let conn = self.db.lock();
        match insert_starting_in(
            &conn,
            &NewTask {
                space_id: self.sid.clone(),
                room_id: LOBBY_ID.into(),
                started_by: by.into(),
                agent_id: "ag-builder".into(),
                run_id: "run-1".into(),
                label: Some("dev server".into()),
                command: command.into(),
                expected_fence: None,
            },
        )
        .unwrap()
        {
            Inserted::Task { id, runner_key, .. } => {
                assert_eq!(runner_key, self.key);
                id
            }
            other => panic!("{other:?}"),
        }
    }

    /// A start whose result was processed (the start tool reported it):
    /// ends wake the agent. Instance and generation stay as reports set them.
    fn started(&self, by: &str, command: &str) -> String {
        let id = self.start(by, command);
        self.db
            .lock()
            .execute("UPDATE runner_tasks SET start_ack = 1 WHERE id = ?1", [&id])
            .unwrap();
        id
    }

    /// The start result, as the start tool hands it over.
    fn start_result(&self, id: &str, state: StartState, code: Option<i64>) -> Started {
        let mut conn = self.db.lock();
        let tx = conn.transaction().unwrap();
        let (started, _) = start_result_in(
            &tx,
            id,
            &self.key,
            &StartResult {
                task_id: id.into(),
                instance: INSTANCE.into(),
                generation: 1,
                state,
                exit_code: code,
                signal: None,
                tail: "first".into(),
                output_bytes: 5,
            },
        )
        .unwrap();
        tx.commit().unwrap();
        started
    }

    fn row(&self, id: &str) -> Option<TaskRow> {
        get_in(&self.db.lock(), id).unwrap()
    }

    fn wake_count(&self, id: &str) -> i64 {
        self.db
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM pending_wakes WHERE task_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn report(&self, instance: &str, generation: u64, tasks: Value) -> Reconciled {
        self.report_body(json!({"instance": instance, "gen": generation, "tasks": tasks}))
    }

    fn report_body(&self, body: Value) -> Reconciled {
        let parsed = parse_report(body.to_string().as_bytes()).unwrap();
        let mut conn = self.db.lock();
        let tx = conn.transaction().unwrap();
        let served = served_in(
            &tx,
            &RunnerCredential::Registered {
                runner_id: self.runner_id.clone(),
            },
            None,
        )
        .unwrap();
        let out = reconcile_in(&tx, &self.key, &served, &parsed, &HashMap::new()).unwrap();
        tx.commit().unwrap();
        out
    }

    fn events(&self, kind_: &str) -> Vec<Value> {
        let conn = self.db.lock();
        let mut stmt = conn
            .prepare("SELECT text FROM space_events WHERE space_id = ?1 AND kind = ?2 ORDER BY id")
            .unwrap();
        stmt.query_map(params![self.sid, kind_], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|t| {
                let t = t.unwrap();
                serde_json::from_str(&t).unwrap_or(Value::String(t))
            })
            .collect()
    }
}

fn running(id: &str, sid: &str) -> Value {
    json!({"id": id, "space_id": sid, "state": "running", "started_at": 1_764_633_600_000i64,
           "output_bytes": 5, "tail": "ready"})
}

fn ended(id: &str, sid: &str, end: Value) -> Value {
    json!({"id": id, "space_id": sid, "state": "ended", "started_at": 1_764_633_600_000i64,
           "output_bytes": 9, "tail": "bye", "ended": end, "ended_at": 1_764_633_700_000i64})
}

#[test]
fn a_report_confirms_a_start_and_an_end_is_recorded_once() {
    let f = fixture();
    let id = f.start("alice", "npm run dev");
    assert_eq!(f.row(&id).unwrap().state, TaskState::Starting);
    let out = f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    assert!(out.stop.is_empty() && out.forget.is_empty(), "{out:?}");
    assert!(out.live.is_empty(), "pre-ack output isn't authoritative");
    let row = f.row(&id).unwrap();
    assert_eq!(row.state, TaskState::Running);
    assert_eq!(row.instance.as_deref(), Some(INSTANCE));
    assert_eq!(row.reg_gen, Some(1));
    assert!(!row.start_ack);
    // The start result arrives: from now on an end wakes the agent.
    assert!(matches!(
        f.start_result(&id, StartState::Running, None),
        Started::Running(_)
    ));
    assert!(f.row(&id).unwrap().start_ack);
    let out = f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    assert_eq!(out.live, vec![(id.clone(), Some("ready".into()), 5)]);

    let end = json!({"how": "exited", "code": 1});
    let out = f.report(INSTANCE, 2, json!([ended(&id, &f.sid, end.clone())]));
    assert_eq!(out.ended.len(), 1);
    assert_eq!(out.ended[0].wake, Wake::Run);
    let row = f.row(&id).unwrap();
    assert_eq!((row.state, row.exit_code), (TaskState::Exited, Some(1)));
    assert_eq!(row.final_tail.as_deref(), Some("bye"));
    // Reported again: idempotent, no second event, no orders.
    let out = f.report(INSTANCE, 3, json!([ended(&id, &f.sid, end)]));
    assert!(out.ended.is_empty() && out.stop.is_empty() && out.forget.is_empty());
    let events = f.events(kind::TASK_ENDED);
    assert_eq!(events.len(), 1);
    let e = &events[0];
    assert_eq!(e["task_id"], id.as_str());
    assert_eq!(e["state"], "exited");
    assert_eq!(e["exit_code"], 1);
    assert_eq!(e["label"], "dev server");
    assert_eq!(e["started_by"]["id"], "alice");
    assert_eq!(e["tail"], "bye");
    assert_eq!(e["wake"], "run");
    // Not a message: no unread, no model history.
    assert!(f.events(kind::MESSAGE).is_empty());
}

#[test]
fn receipt_requires_matching_outcome_origin_generation_and_confirmed_tail() {
    let f = fixture();
    let id = f.start("alice", "true");
    f.start_result(&id, StartState::Running, None);
    request_stop_in(&f.db.lock(), &f.sid, &id, &Stopper::Person("alice".into())).unwrap();
    let mut entry = ended(&id, &f.sid, json!({"how": "exited", "code": 7}));
    entry.as_object_mut().unwrap().remove("tail");
    let out = f.report(INSTANCE, 1, json!([entry.clone()]));
    assert!(out.terminal_ids.as_slice().is_empty());
    assert_eq!(out.ended.len(), 1);
    let r = f.row(&id).unwrap();
    assert_eq!(r.state, TaskState::Stopped);
    assert_eq!(r.exit_code, Some(7));
    assert!(!r.final_tail_confirmed);

    entry["tail"] = json!("");
    assert!(
        f.report(OTHER_INSTANCE, 1, json!([entry.clone()]))
            .terminal_ids
            .as_slice()
            .is_empty()
    );
    assert!(!f.row(&id).unwrap().final_tail_confirmed);
    assert!(
        f.report(INSTANCE, 0, json!([entry.clone()]))
            .terminal_ids
            .as_slice()
            .is_empty()
    );
    let mut mismatched = entry.clone();
    mismatched["ended"]["code"] = json!(8);
    mismatched["tail"] = json!("must not replace the provisional tail");
    assert!(
        f.report(INSTANCE, 1, json!([mismatched]))
            .terminal_ids
            .as_slice()
            .is_empty()
    );
    assert!(!f.row(&id).unwrap().final_tail_confirmed);
    let confirmed = f.report(INSTANCE, 1, json!([entry.clone()]));
    assert_eq!(confirmed.terminal_ids.as_slice(), std::slice::from_ref(&id));
    assert!(confirmed.ended.is_empty());
    let r = f.row(&id).unwrap();
    assert_eq!(r.stop_by_user.as_deref(), Some("alice"));
    assert_eq!(r.final_tail.as_deref(), Some(""));
    entry["ended"]["code"] = json!(8);
    assert!(
        f.report(INSTANCE, 1, json!([entry.clone()]))
            .terminal_ids
            .as_slice()
            .is_empty()
    );
    entry["ended"]["code"] = json!(7);
    entry["tail"] = json!("other tail");
    assert!(
        f.report(INSTANCE, 1, json!([entry]))
            .terminal_ids
            .as_slice()
            .is_empty()
    );
    assert_eq!(f.events(kind::TASK_ENDED).len(), 1);
}

#[test]
fn matching_tail_on_an_unrelated_server_end_is_not_a_receipt() {
    let f = fixture();
    let id = f.start("alice", "true");
    f.start_result(&id, StartState::Running, None);
    // Omission and an explicit runner failure can both normalize to lost /
    // runner_lost with no exit details. The matching tail isn't enough.
    let omission = f.report(INSTANCE, 1, json!([]));
    assert_eq!(omission.ended.len(), 1);
    let entry = ended(
        &id,
        &f.sid,
        json!({"how": "failed", "reason": "wait_failed"}),
    );
    let out = f.report(INSTANCE, 1, json!([entry]));
    assert!(out.terminal_ids.as_slice().is_empty());
    assert!(out.ended.is_empty());
    let row = f.row(&id).unwrap();
    assert_eq!(row.stop_reason.as_deref(), Some(reason::RUNNER_LOST));
    assert_eq!(row.final_tail.as_deref(), Some("bye"));
    assert!(row.final_tail_confirmed);
}

#[tokio::test]
async fn announcing_an_end_removes_only_its_runner_cache_entry_and_signals_wakes() {
    let f = fixture();
    let id = f.start("alice", "true");
    assert!(matches!(
        f.start_result(&id, StartState::Running, None),
        Started::Running(_)
    ));
    let tasks = Tasks::new();
    let different_runner = "runner:unrelated";
    {
        let mut inner = tasks.lock();
        inner
            .live
            .insert((f.key.clone(), id.clone()), Live::default());
        inner
            .live
            .insert((different_runner.to_owned(), id.clone()), Live::default());
    }
    let mut ended_ids = tasks.subscribe_ended();
    let report = f.report(
        INSTANCE,
        2,
        json!([ended(&id, &f.sid, json!({"how": "exited", "code": 0}))]),
    );
    assert_eq!(report.ended[0].wake, Wake::Run);
    let count: i64 =
        f.db.lock()
            .query_row(
                "SELECT count(*) FROM pending_wakes WHERE task_id = ?1",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(count, 1);
    tasks.announce(&report.ended);
    assert!(tasks.live_output(&f.key, &id).is_none());
    assert!(tasks.live_output(different_runner, &id).is_some());
    assert_eq!(ended_ids.try_recv().unwrap(), id);
    tokio::time::timeout(Duration::from_secs(1), tasks.ended().notified())
        .await
        .unwrap();
}

#[test]
fn unknown_foreign_rejected_and_fenced_off_tasks_are_stopped_and_forgotten() {
    let f = fixture();
    let id = f.started("alice", "sleep 100");
    f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    // Another Space, another runner.
    let other = f.db.create_space("carol", "Other", 10).unwrap();
    let r2 =
        f.db.create_runner("carol", "Box", Visibility::Personal, b"hash-2", 10)
            .unwrap();
    f.db.attach_runner(&other.id, &r2.id, "carol").unwrap();
    let foreign = {
        let conn = f.db.lock();
        match insert_starting_in(
            &conn,
            &NewTask {
                space_id: other.id.clone(),
                room_id: LOBBY_ID.into(),
                started_by: "carol".into(),
                agent_id: "ag".into(),
                run_id: "run-2".into(),
                label: None,
                command: "true".into(),
                expected_fence: None,
            },
        )
        .unwrap()
        {
            Inserted::Task { id, .. } => id,
            o => panic!("{o:?}"),
        }
    };
    let unknown = wire::task_id(7);
    let bad = wire::task_id(8);
    let out = f.report(
        INSTANCE,
        2,
        json!([
            running(&id, &f.sid),
            running(&unknown, &f.sid),
            running(&foreign, &other.id),
            // Invalid entry (a tail with a control character): refused by id.
            {"id": bad, "space_id": f.sid, "state": "running", "started_at": 1, "output_bytes": 0,
             "tail": "\u{7}"},
        ]),
    );
    let mut expect = vec![unknown.clone(), foreign.clone(), bad.clone()];
    expect.sort();
    assert_eq!(out.stop, expect);
    assert_eq!(out.forget, expect);
    // The foreign row is untouched.
    assert_eq!(f.row(&foreign).unwrap().state, TaskState::Starting);
    assert_eq!(f.row(&id).unwrap().state, TaskState::Running);
}

#[test]
fn a_rejected_entry_counts_as_omitted() {
    let f = fixture();
    let id = f.started("alice", "sleep 100");
    f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    let out = f.report(
        INSTANCE,
        2,
        json!([{"id": id, "space_id": f.sid, "state": "running", "started_at": 1,
                "output_bytes": 0, "tail": "\u{1b}"}]),
    );
    assert_eq!(out.stop, vec![id.clone()]);
    let row = f.row(&id).unwrap();
    assert_eq!(
        (row.state, row.stop_reason.as_deref()),
        (TaskState::Lost, Some(reason::RUNNER_LOST))
    );
}

#[test]
fn the_gen_check_removes_the_start_race_and_an_omission_is_lost() {
    let f = fixture();
    let id = f.started("alice", "sleep 100");
    // The start result registered it at gen 5 on INSTANCE.
    f.db.lock()
        .execute(
            "UPDATE runner_tasks SET instance = ?2, reg_gen = 5, state = 'running', started_at = 1
             WHERE id = ?1",
            params![id, INSTANCE],
        )
        .unwrap();
    // A snapshot taken before the spawn omits it: not lost.
    let out = f.report(INSTANCE, 4, json!([]));
    assert!(out.ended.is_empty());
    assert_eq!(f.row(&id).unwrap().state, TaskState::Running);
    // A later snapshot that omits it: lost.
    let out = f.report(INSTANCE, 5, json!([]));
    assert_eq!(out.ended.len(), 1);
    let row = f.row(&id).unwrap();
    assert_eq!(row.state, TaskState::Lost);
    assert_eq!(row.stop_reason.as_deref(), Some(reason::RUNNER_LOST));
    // Reported again later: it ended here, so the runner stops it.
    let out = f.report(INSTANCE, 6, json!([running(&id, &f.sid)]));
    assert_eq!(out.stop, vec![id.clone()]);
    assert_eq!(out.forget, vec![id]);
}

#[test]
fn a_new_instance_means_the_runner_restarted() {
    let f = fixture();
    let id = f.started("alice", "sleep 100");
    f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    let out = f.report(OTHER_INSTANCE, 1, json!([]));
    assert_eq!(out.ended.len(), 1);
    let row = f.row(&id).unwrap();
    assert_eq!(
        (row.state, row.stop_reason.as_deref()),
        (TaskState::Lost, Some(reason::RUNNER_RESTARTED))
    );
    assert_eq!(f.events(kind::TASK_ENDED)[0]["state"], "lost");
}

#[test]
fn failed_and_unknown_ends_are_lost_keeping_the_exit_details() {
    let f = fixture();
    let a = f.started("alice", "a");
    let b = f.started("alice", "b");
    f.report(
        INSTANCE,
        1,
        json!([running(&a, &f.sid), running(&b, &f.sid)]),
    );
    f.report(
        INSTANCE,
        2,
        json!([
            ended(&a, &f.sid, json!({"how": "failed", "reason": "wait_failed"})),
            {"id": b, "space_id": f.sid, "state": "vanished", "started_at": 1, "output_bytes": 0,
             "ended": {"how": "teleported", "code": 3}, "ended_at": 2},
        ]),
    );
    let (a, b) = (f.row(&a).unwrap(), f.row(&b).unwrap());
    assert_eq!(
        (a.state, a.stop_reason.as_deref()),
        (TaskState::Lost, Some(reason::RUNNER_LOST))
    );
    assert_eq!(
        (b.state, b.stop_reason.as_deref(), b.exit_code),
        (TaskState::Lost, Some(reason::RUNNER_LOST), Some(3))
    );
}

#[test]
fn a_late_tail_fills_a_missing_final_tail_only() {
    let f = fixture();
    let id = f.start("alice", "x");
    assert!(matches!(
        f.start_result(&id, StartState::Running, None),
        Started::Running(_)
    ));
    assert!(f.row(&id).unwrap().start_ack);
    let mut e = ended(&id, &f.sid, json!({"how": "exited", "code": 0}));
    e.as_object_mut().unwrap().remove("tail");
    f.report(INSTANCE, 2, json!([e.clone()]));
    assert_eq!(f.wake_count(&id), 1);
    assert_eq!(f.row(&id).unwrap().final_tail, None);
    e["tail"] = json!("late");
    f.report(INSTANCE, 3, json!([e.clone()]));
    assert_eq!(f.row(&id).unwrap().final_tail.as_deref(), Some("late"));
    e["tail"] = json!("later");
    f.report(INSTANCE, 4, json!([e]));
    assert_eq!(f.row(&id).unwrap().final_tail.as_deref(), Some("late"));
    assert!(f.row(&id).unwrap().final_tail_confirmed);
    assert_eq!(f.wake_count(&id), 1);
    assert_eq!(f.events(kind::TASK_ENDED).len(), 1);
}

#[test]
fn a_stop_is_ordered_until_it_ends_and_keeps_the_requester() {
    let f = fixture();
    let id = f.started("alice", "npm run dev");
    f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    let by = Stopper::Person("bob".into());
    assert_eq!(
        request_stop_in(&f.db.lock(), &f.sid, &id, &by).unwrap(),
        StopOutcome::Stopping
    );
    assert_eq!(
        request_stop_in(&f.db.lock(), &f.sid, &id, &by).unwrap(),
        StopOutcome::AlreadyStopping
    );
    // Outsiders and other Spaces see nothing.
    assert_eq!(
        request_stop_in(&f.db.lock(), &f.sid, &id, &Stopper::Person("carol".into())).unwrap(),
        StopOutcome::NotFound
    );
    for _ in 0..2 {
        let out = f.report(INSTANCE, 2, json!([running(&id, &f.sid)]));
        assert_eq!(out.stop, vec![id.clone()]);
        assert!(out.forget.is_empty());
    }
    // It exits on its own after the stop: stopped, by Bob, code kept.
    f.report(
        INSTANCE,
        3,
        json!([ended(&id, &f.sid, json!({"how": "exited", "code": 143}))]),
    );
    let row = f.row(&id).unwrap();
    assert_eq!(row.state, TaskState::Stopped);
    assert_eq!(row.stop_reason.as_deref(), Some(reason::PERSON));
    assert_eq!(row.stop_by_user.as_deref(), Some("bob"));
    assert_eq!(row.exit_code, Some(143));
    let e = &f.events(kind::TASK_ENDED)[0];
    assert_eq!(e["stopped_by"]["name"], "bob");
    assert_eq!(e["wake"], "run");
    assert_eq!(
        request_stop_in(&f.db.lock(), &f.sid, &id, &by).unwrap(),
        StopOutcome::Ended(TaskState::Stopped)
    );
}

#[test]
fn an_agent_stop_does_not_wake() {
    let f = fixture();
    let id = f.started("alice", "x");
    f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    let by = Stopper::Agent {
        run_id: "run-9".into(),
        agent_id: "ag-builder".into(),
        initiator: "bob".into(),
    };
    request_stop_in(&f.db.lock(), &f.sid, &id, &by).unwrap();
    let out = f.report(
        INSTANCE,
        2,
        json!([ended(
            &id,
            &f.sid,
            json!({"how": "stopped", "reason": "requested"})
        )]),
    );
    assert_eq!(out.ended[0].wake, Wake::None);
    assert_eq!(out.ended[0].stop_by_run.as_deref(), Some("run-9"));
    assert_eq!(f.wake_count(&id), 0);
    assert_eq!(
        f.row(&id).unwrap().stop_reason.as_deref(),
        Some(reason::AGENT)
    );
}

#[test]
fn a_starter_who_left_gets_a_room_note_instead_of_a_wake() {
    let f = fixture();
    let id = f.started("bob", "sleep 1");
    f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    f.db.remove_member(&f.sid, "bob").unwrap();
    // It keeps running.
    assert_eq!(f.row(&id).unwrap().state, TaskState::Running);
    let out = f.report(
        INSTANCE,
        2,
        json!([ended(&id, &f.sid, json!({"how": "exited", "code": 0}))]),
    );
    assert_eq!(out.ended[0].wake, Wake::Refused);
    assert_eq!(f.events(kind::TASK_ENDED)[0]["wake"], "refused");
    let notes = f.events(kind::ERROR);
    assert_eq!(notes.len(), 1);
    assert_eq!(
        notes[0],
        "Background task \"dev server\" ended, but the agent wasn't told: bob is no longer a \
         member of this Space."
    );
}

#[test]
fn detach_and_runner_deletion_stop_tasks_with_events() {
    let f = fixture();
    let a = f.started("alice", "a");
    let b = f.started("alice", "b");
    f.report(INSTANCE, 1, json!([running(&a, &f.sid)]));
    f.db.detach_runner(&f.sid).unwrap();
    for id in [&a, &b] {
        let row = f.row(id).unwrap();
        assert_eq!(
            (row.state, row.stop_reason.as_deref()),
            (TaskState::Stopped, Some(reason::RUNNER_CHANGED))
        );
    }
    assert_eq!(f.events(kind::TASK_ENDED).len(), 2);
    // The old runner is told to stop and forget them.
    let out = f.report(INSTANCE, 2, json!([running(&a, &f.sid)]));
    assert_eq!(out.stop, vec![a.clone()]);
    assert_eq!(out.forget, vec![a]);

    let g = fixture();
    let c = g.started("alice", "c");
    g.db.delete_runner(&g.runner_id).unwrap();
    assert_eq!(g.row(&c).unwrap().state, TaskState::Stopped);
}

#[test]
fn rotation_keeps_tasks_and_revoking_a_dedicated_token_stops_them() {
    let f = fixture();
    let id = f.started("alice", "x");
    f.db.rotate_runner_token(&f.runner_id, b"hash-3").unwrap();
    assert_eq!(f.row(&id).unwrap().state, TaskState::Starting);

    let db = Db::open_in_memory().unwrap();
    let space = db.create_space("alice", "Ded", 10).unwrap();
    db.set_runner_token(&space.id, b"ded-1").unwrap();
    let id = match insert_starting_in(
        &db.lock(),
        &NewTask {
            space_id: space.id.clone(),
            room_id: LOBBY_ID.into(),
            started_by: "alice".into(),
            agent_id: "ag".into(),
            run_id: "run".into(),
            label: None,
            command: "x".into(),
            expected_fence: None,
        },
    )
    .unwrap()
    {
        Inserted::Task { id, runner_key, .. } => {
            assert_eq!(runner_key, format!("space:{}", space.id));
            id
        }
        o => panic!("{o:?}"),
    };
    // Rotation (fence unchanged): nothing ends.
    db.set_runner_token(&space.id, b"ded-2").unwrap();
    assert!(get_in(&db.lock(), &id).unwrap().unwrap().state.is_live());
    db.clear_runner_token(&space.id).unwrap();
    let row = get_in(&db.lock(), &id).unwrap().unwrap();
    assert_eq!(
        (row.state, row.stop_reason.as_deref()),
        (TaskState::Stopped, Some(reason::RUNNER_CHANGED))
    );
}

#[test]
fn a_fence_moved_since_approval_refuses_the_start() {
    let f = fixture();
    let fence = assignment_in(&f.db.lock(), &f.sid).unwrap().unwrap().1;
    let mut new = NewTask {
        space_id: f.sid.clone(),
        room_id: LOBBY_ID.into(),
        started_by: "alice".into(),
        agent_id: "ag".into(),
        run_id: "run".into(),
        label: None,
        command: "x".into(),
        expected_fence: Some(fence - 1),
    };
    assert_eq!(
        insert_starting_in(&f.db.lock(), &new).unwrap(),
        Inserted::FenceMoved
    );
    new.started_by = "carol".into();
    new.expected_fence = Some(fence);
    assert_eq!(
        insert_starting_in(&f.db.lock(), &new).unwrap(),
        Inserted::NotMember
    );
    new.started_by = "alice".into();
    new.label = Some("bad\nlabel".into());
    assert!(matches!(
        insert_starting_in(&f.db.lock(), &new).unwrap(),
        Inserted::Invalid(_)
    ));
}

#[test]
fn deleting_the_space_or_room_deletes_its_tasks_without_events() {
    let f = fixture();
    let room = f.db.create_room(&f.sid, "web", None, 50, 50).unwrap();
    let in_room = {
        let conn = f.db.lock();
        match insert_starting_in(
            &conn,
            &NewTask {
                space_id: f.sid.clone(),
                room_id: room.id.clone(),
                started_by: "alice".into(),
                agent_id: "ag".into(),
                run_id: "run".into(),
                label: None,
                command: "x".into(),
                expected_fence: None,
            },
        )
        .unwrap()
        {
            Inserted::Task { id, .. } => id,
            o => panic!("{o:?}"),
        }
    };
    let in_lobby = f.started("alice", "y");
    let who = Human {
        id: "alice".into(),
        name: "Alice".into(),
    };
    crate::thread_deletion::delete_in(&f.db, &f.sid, &room.id, &who, None)
        .unwrap()
        .unwrap();
    assert!(f.row(&in_room).is_none());
    assert!(f.row(&in_lobby).is_some());
    assert!(f.events(kind::TASK_ENDED).is_empty());
    let out = f.report(INSTANCE, 1, json!([running(&in_room, &f.sid)]));
    assert_eq!(out.stop, vec![in_room]);

    match f.db.delete_space(&f.sid, "alice", "Web").unwrap() {
        crate::spaces::Deleted::Done { .. } => {}
        _ => panic!("not deleted"),
    }
    assert!(f.row(&in_lobby).is_none());
}

#[test]
fn the_sweeper_loses_silent_runners_deletes_stale_starts_and_old_ended_rows() {
    let f = fixture();
    let live = f.started("alice", "a");
    let stale = f.start("alice", "b");
    let old = f.started("alice", "c");
    f.report(
        INSTANCE,
        1,
        json!([running(&live, &f.sid), running(&old, &f.sid)]),
    );
    f.report(
        INSTANCE,
        2,
        json!([
            running(&live, &f.sid),
            ended(&old, &f.sid, json!({"how": "exited", "code": 0}))
        ]),
    );
    let now = now_ms();
    let mut input = SweepInput {
        reports: HashMap::from([(f.key.clone(), now)]),
        since: now - 1_000,
        start_grace_ms: 70_000,
        known: HashMap::new(),
    };
    let sweep = |at: i64, input: &SweepInput| {
        let mut conn = f.db.lock();
        let tx = conn.transaction().unwrap();
        let out = sweep_in(&tx, at, input).unwrap();
        tx.commit().unwrap();
        out
    };
    // Recent report: nothing happens.
    let (ended_, live_ids) = sweep(now + 1_000, &input);
    assert!(ended_.is_empty());
    assert!(live_ids.contains(&live) && live_ids.contains(&stale));
    // The start never reached a runner: deleted after its grace.
    let (_, live_ids) = sweep(now + 71_000, &input);
    assert!(f.row(&stale).is_none() && !live_ids.contains(&stale));
    // No report for two minutes: lost, unreachable.
    let (ended_, _) = sweep(now + LOST_AFTER_MS + 1, &input);
    assert_eq!(ended_.len(), 1);
    let row = f.row(&live).unwrap();
    assert_eq!(
        (row.state, row.stop_reason.as_deref()),
        (TaskState::Lost, Some(reason::RUNNER_UNREACHABLE))
    );
    // After a server restart the baseline is the start time.
    let g = fixture();
    let t = g.started("alice", "a");
    g.report(INSTANCE, 1, json!([running(&t, &g.sid)]));
    input.reports.clear();
    input.since = now;
    let mut conn = g.db.lock();
    let tx = conn.transaction().unwrap();
    assert!(sweep_in(&tx, now + 60_000, &input).unwrap().0.is_empty());
    assert_eq!(
        sweep_in(&tx, now + LOST_AFTER_MS + 10_000, &input)
            .unwrap()
            .0
            .len(),
        1
    );
    drop(tx);
    drop(conn);
    // Retention: ended rows go after `ended_tasks_kept_days` (7 by default).
    assert!(f.row(&old).is_some());
    sweep(now + 6 * 86_400_000, &input);
    assert!(f.row(&old).is_some());
    sweep(now + 8 * 86_400_000, &input);
    assert!(f.row(&old).is_none() && f.row(&live).is_none());
}

#[test]
fn the_list_shows_live_first_then_ended_within_the_window() {
    let f = fixture();
    let a = f.started("alice", "a");
    let b = f.started("alice", "b");
    f.report(
        INSTANCE,
        1,
        json!([running(&a, &f.sid), running(&b, &f.sid)]),
    );
    f.report(
        INSTANCE,
        2,
        json!([
            running(&a, &f.sid),
            ended(&b, &f.sid, json!({"how": "exited", "code": 0}))
        ]),
    );
    let conn = f.db.lock();
    let all = list_in(&conn, &f.sid, ListFilter::All).unwrap();
    assert_eq!(
        all.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        [a.as_str(), b.as_str()]
    );
    assert_eq!(list_in(&conn, &f.sid, ListFilter::Live).unwrap().len(), 1);
    assert_eq!(list_in(&conn, &f.sid, ListFilter::Ended).unwrap().len(), 1);
    conn.execute(
        "UPDATE runner_tasks SET ended_at = ended_at - 25 * 3600000 WHERE id = ?1",
        [&b],
    )
    .unwrap();
    assert!(
        list_in(&conn, &f.sid, ListFilter::Ended)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn refusal_notes_name_no_connection_details() {
    assert_eq!(
        refusal_note(
            "dev server",
            Some("builder"),
            &Refusal::NotMember("Alice".into())
        ),
        "Background task \"dev server\" ended, but @builder wasn't told: Alice is no longer a \
         member of this Space."
    );
    assert_eq!(
        refusal_note("x", Some("b"), &Refusal::Connection("Alice".into())),
        "Background task \"x\" ended, but @b wasn't told: Alice's model connection can't be used \
         here."
    );
    assert!(refusal_note("x", None, &Refusal::Restarted).starts_with("Metro restarted;"));
}

#[test]
fn an_end_reported_before_the_start_result_waits_for_it() {
    let f = fixture();
    let id = f.start("alice", "true");
    // The runner's report beats the start result: still live, no event.
    let out = f.report(
        INSTANCE,
        1,
        json!([ended(&id, &f.sid, json!({"how": "exited", "code": 0}))]),
    );
    assert!(out.ended.is_empty() && out.stop.is_empty() && out.forget.is_empty());
    assert_eq!(f.row(&id).unwrap().state, TaskState::Starting);
    assert!(f.events(kind::TASK_ENDED).is_empty());
    assert_eq!(f.wake_count(&id), 0);
    // A row the start tool still reports on ends without a wake when the
    // assignment changes.
    f.db.detach_runner(&f.sid).unwrap();
    let e = &f.events(kind::TASK_ENDED)[0];
    assert_eq!(e["state"], "stopped");
    assert_eq!(e["wake"], "none");
    assert_eq!(f.wake_count(&id), 0);
}

#[test]
fn a_quick_exit_before_ack_is_in_the_start_result_and_never_queues_a_wake() {
    let f = fixture();
    let id = f.start("alice", "true");
    let e = ended(&id, &f.sid, json!({"how": "exited", "code": 0}));
    assert!(f.report(INSTANCE, 1, json!([e.clone()])).ended.is_empty());
    assert_eq!(f.wake_count(&id), 0);
    let Started::Ended(row) = f.start_result(&id, StartState::Exited, Some(0)) else {
        panic!("the start result should tell the agent it already exited");
    };
    assert_eq!(row.state, TaskState::Exited);
    assert_eq!(row.final_tail.as_deref(), Some("first"));
    assert!(f.report(INSTANCE, 2, json!([e])).ended.is_empty());
    assert_eq!(f.events(kind::TASK_ENDED)[0]["wake"], "none");
    assert_eq!(f.events(kind::TASK_ENDED).len(), 1);
    assert_eq!(f.wake_count(&id), 0);
}

#[test]
fn a_report_time_written_by_another_process_keeps_tasks_alive() {
    let f = fixture();
    let id = f.started("alice", "a");
    f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    let now = now_ms();
    // This process saw no report since long ago; another process did.
    record_report_in(&f.db.lock(), &f.key, INSTANCE, now + LOST_AFTER_MS).unwrap();
    let input = SweepInput {
        reports: HashMap::new(),
        since: now - 10 * LOST_AFTER_MS,
        start_grace_ms: 70_000,
        known: HashMap::new(),
    };
    let mut conn = f.db.lock();
    let tx = conn.transaction().unwrap();
    assert!(
        sweep_in(&tx, now + LOST_AFTER_MS + 10_000, &input)
            .unwrap()
            .0
            .is_empty()
    );
    assert_eq!(
        sweep_in(&tx, now + 2 * LOST_AFTER_MS + 10_000, &input)
            .unwrap()
            .0
            .len(),
        1
    );
}

#[test]
fn an_unclean_late_tail_is_ignored() {
    let f = fixture();
    let id = f.started("alice", "x");
    f.report(INSTANCE, 1, json!([running(&id, &f.sid)]));
    let mut e = ended(&id, &f.sid, json!({"how": "exited", "code": 0}));
    e.as_object_mut().unwrap().remove("tail");
    f.report(INSTANCE, 2, json!([e.clone()]));
    // Built directly: `parse_lenient` would already refuse it.
    let mut parsed = parse_report(
        json!({"instance": INSTANCE, "gen": 3, "tasks": [e]})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    parsed.tasks[0].tail = Some("bad\u{1b}[31m".into());
    let mut conn = f.db.lock();
    let tx = conn.transaction().unwrap();
    let served = served_in(
        &tx,
        &RunnerCredential::Registered {
            runner_id: f.runner_id.clone(),
        },
        None,
    )
    .unwrap();
    reconcile_in(&tx, &f.key, &served, &parsed, &HashMap::new()).unwrap();
    tx.commit().unwrap();
    drop(conn);
    assert_eq!(f.row(&id).unwrap().final_tail, None);
}

#[test]
fn pages_cover_every_task_live_first_and_the_room_first() {
    let f = fixture();
    let room = f.db.create_room(&f.sid, "web", None, 50, 50).unwrap();
    let mut ids = Vec::new();
    for i in 0..5 {
        let id = f.started("alice", &format!("cmd {i}"));
        if i == 1 {
            f.db.lock()
                .execute(
                    "UPDATE runner_tasks SET room_id = ?2 WHERE id = ?1",
                    params![id, room.id],
                )
                .unwrap();
        }
        // Distinct creation times, newest last.
        f.db.lock()
            .execute(
                "UPDATE runner_tasks SET created_at = ?2 WHERE id = ?1",
                params![id, 1_000 + i],
            )
            .unwrap();
        ids.push(id);
    }
    f.report(
        INSTANCE,
        1,
        json!([running(&ids[0], &f.sid), running(&ids[1], &f.sid)]),
    );
    f.report(
        INSTANCE,
        2,
        json!([
            running(&ids[1], &f.sid),
            ended(&ids[0], &f.sid, json!({"how": "exited", "code": 0}))
        ]),
    );
    let conn = f.db.lock();
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let (rows, next) = list_page_at(
            &conn,
            &f.sid,
            ListFilter::All,
            Some(&room.id),
            after.as_ref(),
            2,
            now_ms(),
        )
        .unwrap();
        seen.extend(rows.into_iter().map(|t| t.id));
        let Some(c) = next else { break };
        let again = Cursor::parse(&c.encode()).unwrap();
        assert_eq!(again, c);
        after = Some(again);
    }
    // Live: the room's task first, then the others newest first; then ended.
    assert_eq!(
        seen,
        [&ids[1], &ids[4], &ids[3], &ids[2], &ids[0]]
            .map(String::as_str)
            .to_vec()
    );
    assert!(Cursor::parse("5.2.0.1.tk-0000000000000000").is_none());
    assert!(Cursor::parse("5.0.0.1.nope").is_none());
    assert!(Cursor::parse("0.0.1.tk-0000000000000000").is_none());
}

#[test]
fn stale_authenticated_reports_cannot_change_replacement_tasks() {
    let f = fixture();
    let auth =
        |credential, token_hash: &[u8], hash_snapshot: Option<Vec<(String, u64)>>| ReportAuth {
            credential,
            token_hash: token_hash.to_vec(),
            spaces: hash_snapshot.unwrap_or_else(|| {
                vec![(
                    f.sid.clone(),
                    f.db.space_runner_generation(&f.sid).unwrap().unwrap(),
                )]
            }),
        };
    let registered = RunnerCredential::Registered {
        runner_id: f.runner_id.clone(),
    };
    let before_rotation = auth(registered.clone(), b"hash-1", None);
    f.db.rotate_runner_token(&f.runner_id, b"rotated").unwrap();
    let check = |auth: &ReportAuth, key: &str, tid: &str, why| {
        let report = parse_report(
            json!({
                "instance": INSTANCE, "gen": 1, "tasks": [running(tid, &f.sid)]
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let mut conn = f.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            reconcile_report_in(&tx, auth, key, &report, &HashMap::new())
                .unwrap()
                .unwrap_err(),
            why
        );
        assert_eq!(
            get_in(&tx, tid).unwrap().unwrap().state,
            TaskState::Starting
        );
    };
    let rotated_task = f.start("alice", "true");
    check(
        &before_rotation,
        &f.key,
        &rotated_task,
        ReportRefused::Credential,
    );
    let before_detach = auth(registered, b"rotated", None);
    f.db.detach_runner(&f.sid).unwrap();
    f.db.attach_runner(&f.sid, &f.runner_id, "alice").unwrap();
    let replacement = f.start("alice", "true");
    check(
        &before_detach,
        &f.key,
        &replacement,
        ReportRefused::AssignmentChanged,
    );

    f.db.detach_runner(&f.sid).unwrap();
    f.db.set_runner_token(&f.sid, b"dedicated").unwrap();
    let before_revoke = auth(RunnerCredential::Dedicated, b"dedicated", None);
    f.db.clear_runner_token(&f.sid).unwrap();
    f.db.set_runner_token(&f.sid, b"reissued").unwrap();
    let (replacement, key) = match insert_starting_in(
        &f.db.lock(),
        &NewTask {
            space_id: f.sid.clone(),
            room_id: LOBBY_ID.into(),
            started_by: "alice".into(),
            agent_id: "ag".into(),
            run_id: "run".into(),
            command: "true".into(),
            label: None,
            expected_fence: None,
        },
    )
    .unwrap()
    {
        Inserted::Task { id, runner_key, .. } => (id, runner_key),
        other => panic!("{other:?}"),
    };
    check(
        &before_revoke,
        &key,
        &replacement,
        ReportRefused::Credential,
    );
}

#[test]
fn paging_keeps_original_group_even_if_tasks_end_in_the_same_millisecond() {
    let f = fixture();
    let a = f.started("alice", "a");
    let b = f.started("alice", "b");
    let mut conn = f.db.lock();
    let tx = conn.transaction().unwrap();
    let now = now_ms();
    let (first, cursor) = list_page_at(&tx, &f.sid, ListFilter::Live, None, None, 1, now).unwrap();
    let cursor = cursor.unwrap();
    for id in [&a, &b] {
        tx.execute(
            "UPDATE runner_tasks SET state = 'exited', ended_at = ?2 WHERE id = ?1",
            params![id, now],
        )
        .unwrap();
    }
    let (next, cursor_after) =
        list_page_at(&tx, &f.sid, ListFilter::Live, None, Some(&cursor), 4, now).unwrap();
    assert!(cursor_after.is_none());
    assert_eq!(next.len(), 1);
    assert_ne!(first[0].id, next[0].id);
    assert_eq!(next[0].state, TaskState::Exited);
}

#[test]
fn an_existing_cursor_cannot_keep_expired_rows_visible_after_policy_decreases() {
    let f = fixture();
    let a = f.started("alice", "a");
    let b = f.started("alice", "b");
    let conn = f.db.lock();
    let now = now_ms();
    for (id, hours) in [(a, 1), (b, 12)] {
        conn.execute(
            "UPDATE runner_tasks SET state = 'exited', ended_at = ?2 WHERE id = ?1",
            params![id, now - hours * 3_600_000i64],
        )
        .unwrap();
    }
    let (_, cursor) = list_page_at(&conn, &f.sid, ListFilter::Ended, None, None, 1, now).unwrap();
    let cursor = Cursor::parse(&cursor.unwrap().encode()).unwrap();
    conn.execute(
        "UPDATE admin_settings SET ended_tasks_visible_hours = 6",
        [],
    )
    .unwrap();
    let (rows, _) = list_page_at(
        &conn,
        &f.sid,
        ListFilter::Ended,
        None,
        Some(&cursor),
        1,
        now,
    )
    .unwrap();
    assert!(rows.is_empty());
}

// ---- Chat scopes (0.7.5) ----

/// A running task row of a Chat scope, written directly (the Chat runtime
/// that starts them is separate).
fn chat_task(conn: &Connection, id: &str, scope: &str, conversation: &str, key: &str, fence: i64) {
    conn.execute(
        "INSERT INTO runner_tasks (id, space_id, room_id, started_by, agent_id, run_id,
             command, runner_key, fence, instance, state, created_at)
         VALUES (?1, ?2, ?3, 'alice', 'chat', 'run', 'sleep 100', ?4, ?5, ?6, 'running', 1)",
        params![id, scope, conversation, key, fence, INSTANCE],
    )
    .unwrap();
}

fn chat_with_runner(db: &Db) -> (String, String, String) {
    let runner = db
        .create_runner("alice", "Laptop", Visibility::Personal, b"hash-chat", 10)
        .unwrap();
    let conn = db.lock();
    let chat = crate::scope::ensure_chat_scope_in(&conn, "alice").unwrap();
    conn.execute(
        "UPDATE chat_scopes SET runner_id = ?2, runner_generation = 1, runner_drop_before = 1
         WHERE scope_id = ?1",
        params![chat.scope_id, runner.id],
    )
    .unwrap();
    (
        chat.scope_id,
        runner.id.clone(),
        format!("runner:{}", runner.id),
    )
}

#[test]
fn a_chats_tasks_follow_its_runner_and_fence_like_a_spaces() {
    let db = Db::open_in_memory().unwrap();
    let (scope, runner, key) = chat_with_runner(&db);
    assert!(scope.starts_with("c-") && !scope.contains("alice"));
    let conn = db.lock();
    chat_task(&conn, "tk-0000000000000001", &scope, "main", &key, 1);
    // The runner serves the Chat scope and its fence.
    let served = served_in(
        &conn,
        &RunnerCredential::Registered {
            runner_id: runner.clone(),
        },
        None,
    )
    .unwrap();
    assert_eq!(served.get(&scope), Some(&1));
    assert_eq!(
        assignment_in(&conn, &scope).unwrap(),
        Some((key.clone(), 1))
    );
    assert!(fenced_off_in(&conn, Some(&scope)).unwrap().is_empty());
    assert!(fenced_off_in(&conn, None).unwrap().is_empty());
    // The fence moves (a detach, a replacement, a folder change): it's fenced off.
    conn.execute(
        "UPDATE chat_scopes SET runner_generation = 2, runner_drop_before = 2 WHERE scope_id = ?1",
        [&scope],
    )
    .unwrap();
    assert_eq!(
        fenced_off_in(&conn, None).unwrap(),
        vec!["tk-0000000000000001"]
    );
    let ended = assignment_changed_in(&conn, &scope).unwrap();
    assert_eq!(ended.len(), 1);
    let (state, why): (String, Option<String>) = conn
        .query_row(
            "SELECT state, stop_reason FROM runner_tasks WHERE id = 'tk-0000000000000001'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (state.as_str(), why.as_deref()),
        ("stopped", Some("runner_changed"))
    );
    // No Space event was written for a scope that has no room.
    let events: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM space_events WHERE space_id = ?1",
            [&scope],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(events, 0);
}

#[test]
fn the_update_inventory_counts_a_chats_running_tasks_at_its_fence() {
    let db = Db::open_in_memory().unwrap();
    let (scope, runner, key) = chat_with_runner(&db);
    let conn = db.lock();
    chat_task(&conn, "tk-0000000000000001", &scope, "main", &key, 1);
    assert_eq!(
        crate::runners::running_tasks_in(&conn, &runner, &key).unwrap(),
        1
    );
    conn.execute("UPDATE runner_tasks SET fence = 0", [])
        .unwrap();
    assert_eq!(
        crate::runners::running_tasks_in(&conn, &runner, &key).unwrap(),
        0
    );
}

#[test]
fn deleting_or_clearing_a_chat_conversation_deletes_only_its_tasks() {
    let db = Db::open_in_memory().unwrap();
    let (scope, _, key) = chat_with_runner(&db);
    let conn = db.lock();
    for (id, conv) in [
        ("tk-0000000000000001", "main"),
        ("tk-0000000000000002", "ct-1"),
        ("tk-0000000000000003", "ct-2"),
    ] {
        chat_task(&conn, id, &scope, conv, &key, 1);
    }
    // Someone else's Chat has none of ours.
    chat_conversation_deleted(&conn, "bob", None).unwrap();
    let left = |conn: &Connection| -> Vec<String> {
        let mut s = conn
            .prepare("SELECT id FROM runner_tasks ORDER BY id")
            .unwrap();
        s.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(left(&conn).len(), 3);
    chat_conversation_deleted(&conn, "alice", Some("ct-1")).unwrap();
    assert_eq!(
        left(&conn),
        vec!["tk-0000000000000001", "tk-0000000000000003"]
    );
    chat_conversation_deleted(&conn, "alice", None).unwrap();
    assert_eq!(left(&conn), vec!["tk-0000000000000003"]);
}

#[test]
fn a_database_from_before_chat_scopes_keeps_its_tasks_and_wakes_when_the_reference_goes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metro.db");
    let sid = {
        let db = Db::open(&path).unwrap();
        let sid = db.create_space("alice", "Web", 10).unwrap().id;
        let conn = db.lock();
        // Put the old table back: `space_id` referencing `spaces`.
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        let ddl: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'runner_tasks'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let old = ddl.replacen("runner_tasks", "runner_tasks_old", 1).replace(
            "space_id       TEXT NOT NULL,",
            "space_id       TEXT NOT NULL REFERENCES spaces (id),",
        );
        assert!(old.contains("REFERENCES spaces"), "{old}");
        conn.execute_batch(&format!(
            "{old};
             INSERT INTO runner_tasks_old SELECT * FROM runner_tasks;
             DROP TABLE runner_tasks;
             ALTER TABLE runner_tasks_old RENAME TO runner_tasks;"
        ))
        .unwrap();
        conn.execute(
            "INSERT INTO runner_tasks (id, space_id, room_id, started_by, agent_id, run_id,
                 command, runner_key, fence, state, created_at)
             VALUES ('tk-0000000000000001', ?1, 'lobby', 'alice', 'ag', 'run', 'true',
                     'runner:r', 0, 'exited', 5)",
            [&sid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pending_wakes (task_id, space_id, room_id, event_id, user_id, agent_id,
                 origin_run_id, claimed_by, created_at)
             VALUES ('tk-0000000000000001', ?1, 'lobby', 1, 'alice', 'ag', 'run', 'old', 5)",
            [&sid],
        )
        .unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        sid
    };
    // Opening it again rebuilds the table without the reference.
    let db = Db::open(&path).unwrap();
    let conn = db.lock();
    let ddl: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'runner_tasks'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!ddl.contains("REFERENCES spaces"), "{ddl}");
    let (id, space, created): (String, String, i64) = conn
        .query_row(
            "SELECT id, space_id, created_at FROM runner_tasks",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (id.as_str(), space.as_str(), created),
        ("tk-0000000000000001", sid.as_str(), 5)
    );
    let wakes: i64 = conn
        .query_row("SELECT COUNT(*) FROM pending_wakes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(wakes, 1, "the wake that follows the task is kept");
    for name in ["runner_tasks_space", "runner_tasks_runner"] {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                [name],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "{name}");
    }
    for name in ["runner_task_created", "runner_task_ended"] {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
                [name],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "{name}");
    }
    // A Chat scope's task is accepted with foreign keys on; the old Space
    // row still deletes with its tasks as before.
    let fk: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fk, 1);
    chat_task(
        &conn,
        "tk-0000000000000002",
        "c-0123456789abcdef",
        "main",
        "runner:r",
        0,
    );
    let broken: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_foreign_key_check WHERE parent = 'runner_tasks'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(broken, 0);
    drop(conn);
    // And a second open changes nothing.
    drop(db);
    let db = Db::open(&path).unwrap();
    let n: i64 = db
        .lock()
        .query_row("SELECT COUNT(*) FROM runner_tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 2);
}
