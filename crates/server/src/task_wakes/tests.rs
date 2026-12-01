use super::*;
use crate::auth::{AuthFailure, AuthFuture, Human, HumanAuth};
use crate::db::{LOBBY_ID, now_ms};
use crate::tasks::{End, Outcome, Stopper, TaskState};
use serde_json::{Value, json};

struct NoAuth;

impl HumanAuth for NoAuth {
    fn identity<'a>(&'a self, _bearer: &'a str) -> AuthFuture<'a> {
        Box::pin(async { Err(AuthFailure::Rejected("tests".into())) })
    }

    fn namespace(&self) -> &str {
        "dev"
    }
}

struct Fixture {
    db: Db,
    group: Group,
}

impl Fixture {
    fn new(db: Db) -> Self {
        let s = db.create_space("alice", "Web", 10).unwrap();
        db.add_member(&s.id, "bob", 10).unwrap();
        let agent = crate::space_agents::list_in(&db.lock(), &s.id)
            .unwrap()
            .remove(0);
        Self {
            db,
            group: Group {
                space: s.id,
                room: LOBBY_ID.into(),
                agent: agent.id,
                user: "alice".into(),
            },
        }
    }

    async fn state(&self, model: Option<crate::ModelConfig>) -> AppState {
        AppState::new(
            crate::Config {
                bind: "127.0.0.1:0".parse().unwrap(),
                db_path: ":memory:".into(),
                model,
                limits: crate::Limits::default(),
                org_admins: Vec::new(),
            },
            self.db.clone(),
            Arc::new(NoAuth),
        )
        .await
        .unwrap()
    }

    // Set up an acknowledged running task, then go through the real ending
    // transaction (including its event, stop handling and durable wake hook).
    fn end(&self, g: &Group, origin: &str, label: &str, stop: Option<&str>) -> TaskEnded {
        let task = metro_runner_ext::tasks::task_id(uuid::Uuid::new_v4().as_u128() as u64);
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        tx.execute(
            "INSERT INTO runner_tasks (id, space_id, room_id, started_by, agent_id, run_id,
                 label, command, runner_key, fence, instance, state, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'exit 0', 'runner-test', 1,
                 'ri-00000000000000aa', 'running', ?8)",
            params![
                task,
                g.space,
                g.room,
                g.user,
                g.agent,
                origin,
                label,
                now_ms()
            ],
        )
        .unwrap();
        if let Some(run) = stop {
            crate::tasks::request_stop_in(
                &tx,
                &g.space,
                &task,
                &Stopper::Agent {
                    run_id: run.into(),
                    agent_id: g.agent.clone(),
                    initiator: g.user.clone(),
                },
            )
            .unwrap();
        }
        let end = crate::tasks::end_in(
            &tx,
            &task,
            End {
                how: Outcome::Exited {
                    code: Some(0),
                    signal: None,
                },
                tail: Some("done </task-output>".into()),
                output_bytes: Some(19),
                wake: stop.is_none().then_some(Wake::Run),
            },
        )
        .unwrap()
        .unwrap();
        tx.commit().unwrap();
        end
    }

    fn events(&self, room: &str, kind_: &str) -> Vec<Event> {
        let conn = self.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, kind, actor, actor_id, text, mentions, audience, activity, created_at
             FROM space_events WHERE space_id = ?1 AND room_id = ?2 AND kind = ?3 ORDER BY id",
            )
            .unwrap();
        stmt.query_map(params![self.group.space, room, kind_], crate::db::row_event)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }
}

fn pending(db: &Db) -> Vec<Pending> {
    let conn = db.lock();
    let mut sql = conn
        .prepare(&format!(
            "SELECT {FIELDS} FROM pending_wakes ORDER BY event_id"
        ))
        .unwrap();
    sql.query_map([], row)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

fn notices() -> Arc<Notices> {
    Arc::new(Notices::new(Arc::new(Notify::new())))
}

fn claim(db: &Db, p: &Pending, notices: &Notices, commit: bool) -> Vec<(String, Event)> {
    let mut conn = db.lock();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let batch = take_batch_in(&tx, &db.epoch, p, notices).unwrap();
    if commit {
        tx.commit().unwrap();
    }
    batch
}

#[test]
fn overlap_only_the_claimant_settles_and_later_old_writes_wait_for_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("overlap.sqlite");
    let old = Fixture::new(Db::open(&path).unwrap());
    let a = old.end(&old.group, "origin-a", "A", None);
    let next = Db::open(&path).unwrap();
    recover_in(&mut next.lock(), &next.epoch, now_ms()).unwrap();
    let b = old.end(&old.group, "origin-b", "B", None);
    let rows = pending(&next);
    let inboxes = notices();
    assert!(claim(&old.db, &rows[0], &inboxes, true).is_empty());
    assert!(claim(&next, &rows[1], &inboxes, true).is_empty());
    assert_eq!(
        claim(&next, &rows[0], &inboxes, false)[0].0,
        a.task_id,
        "a rollback keeps the wake"
    );
    assert_eq!(claim(&next, &rows[0], &inboxes, true)[0].0, a.task_id);
    assert!(claim(&next, &rows[0], &inboxes, true).is_empty());
    let restart = Db::open(&path).unwrap();
    recover_in(&mut restart.lock(), &restart.epoch, now_ms()).unwrap();
    assert!(claim(&old.db, &rows[1], &inboxes, true).is_empty());
    assert_eq!(claim(&restart, &rows[1], &inboxes, true)[0].0, b.task_id);
    assert!(pending(&restart).is_empty());
}

#[test]
fn takes_the_whole_group_in_event_order_without_crossing_identity_or_destination() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let a = f.end(&f.group, "origin-a", "A", None);
    let mut other = f.group.clone();
    other.user = "bob".into();
    f.end(&other, "origin-b", "Other user", None);
    other.user = f.group.user.clone();
    other.agent = "another-agent".into();
    f.end(&other, "origin-c", "Other agent", None);
    other.agent = f.group.agent.clone();
    other.room =
        f.db.create_room(&other.space, "Other", None, 10, 10)
            .unwrap()
            .id;
    f.end(&other, "origin-d", "Other room", None);
    let seed = pending(&f.db).remove(0);
    let b = f.end(&f.group, "origin-e", "B (ended while routing)", None);
    let batch = claim(&f.db, &seed, &notices(), true);
    assert_eq!(
        batch.iter().map(|(_, e)| Some(e.id)).collect::<Vec<_>>(),
        [a.event_id, b.event_id]
    );
    assert_eq!(pending(&f.db).len(), 3);
}

#[test]
fn durable_delivery_is_atomic_and_unused_offers_are_handed_back() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let inboxes = notices();
    let inbox = inboxes.open("origin", f.group.clone());
    let a = f.end(&f.group, "origin", "A", None);
    let b = f.end(&f.group, "origin", "B", None);
    let rows = pending(&f.db);
    inboxes.announce(&a);
    inboxes.announce(&b);
    assert!(claim(&f.db, &rows[0], &inboxes, true).is_empty());
    let offers = inbox.take();
    assert_eq!(offers.len(), 2);
    let decisions = crate::decisions::Pending::with_epoch(&f.db.epoch);
    let mut marker = Activity::agent("origin", "Builder");
    marker.steered = a.event_id;
    assert!(
        deliver_in(&mut f.db.lock(), &f.group, &decisions, &offers[0], &marker)
            .unwrap()
            .is_some()
    );
    assert!(
        deliver_in(&mut f.db.lock(), &f.group, &decisions, &offers[0], &marker)
            .unwrap()
            .is_none()
    );
    let marker = f.events(&f.group.room, kind::STEERED).remove(0);
    assert_eq!(marker.activity.unwrap().steered, a.event_id);
    assert_eq!(pending(&f.db)[0].task, b.task_id);
    drop(inbox);
    assert_eq!(claim(&f.db, &rows[1], &inboxes, true)[0].0, b.task_id);
    assert!(f.events(&f.group.room, kind::MESSAGE).is_empty());
}

#[test]
fn task_ends_take_no_room_history_slots() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let human = Human {
        id: "alice".into(),
        name: "Alice".into(),
    }
    .author();
    Db::append_event_in(
        &f.db.lock(),
        &f.group.space,
        &f.group.room,
        kind::MESSAGE,
        &human,
        "Keep this in history",
        &Addressed::room(),
        None,
    )
    .unwrap();
    f.end(&f.group, "original", "Do not replay", None);
    let history =
        Db::events_before_in(&f.db.lock(), &f.group.space, &f.group.room, i64::MAX, 1).unwrap();
    assert_eq!(history[0].text, "Keep this in history");
}

#[test]
fn agent_stop_only_reaches_the_stopping_run_if_the_result_did_not_tell_it() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let inboxes = notices();
    let original = inboxes.open("origin", f.group.clone());
    let mut listener = f.group.clone();
    listener.room =
        f.db.create_room(&listener.space, "Stopping", None, 10, 10)
            .unwrap()
            .id;
    let stopper = inboxes.open("stopper", listener.clone());
    let a = f.end(&f.group, "origin", "Quick A", Some("stopper"));
    let b = f.end(&f.group, "origin", "Quick B", Some("stopper"));
    let c = f.end(&f.group, "origin", "Late", Some("stopper"));
    assert_eq!(c.wake, Wake::None);
    assert_eq!(c.state, TaskState::Stopped);
    // Both sides of the tool result versus announce race.
    inboxes.announce(&a);
    inboxes.stop_result("stopper", &a.task_id);
    inboxes.stop_result("stopper", &b.task_id);
    inboxes.announce(&b);
    inboxes.announce(&c);
    assert!(original.take().is_empty());
    let offers = stopper.take();
    assert_eq!(offers.len(), 1);
    assert_eq!(Some(offers[0].event), c.event_id);
    let mut marker = Activity::agent("stopper", "Builder");
    marker.steered = c.event_id;
    let decisions = crate::decisions::Pending::with_epoch(&f.db.epoch);
    assert!(
        deliver_in(&mut f.db.lock(), &listener, &decisions, &offers[0], &marker)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        f.events(&listener.room, kind::STEERED)[0]
            .activity
            .as_ref()
            .unwrap()
            .steered,
        c.event_id
    );
    assert!(pending(&f.db).is_empty());
}

#[test]
fn stale_cleanup_and_shutting_down_do_not_start_or_steer() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let a = f.end(&f.group, "origin", "Stale", None);
    let b = f.end(&f.group, "origin", "Fresh", None);
    f.db.lock()
        .execute(
            "UPDATE pending_wakes SET created_at = ?2 WHERE task_id = ?1",
            params![a.task_id, now_ms() - 3_700_000],
        )
        .unwrap();
    recover_in(&mut f.db.lock(), &f.db.epoch, now_ms()).unwrap();
    assert_eq!(pending(&f.db)[0].task, b.task_id);
    assert!(
        f.events(&f.group.room, kind::ERROR)[0]
            .text
            .contains("Metro restarted")
    );
    let decisions = crate::decisions::Pending::with_epoch(&f.db.epoch);
    decisions.begin_shutdown();
    let offer = Offer {
        task: b.task_id,
        source_room: b.room_id,
        event: b.event_id.unwrap(),
        durable: true,
    };
    let marker = Activity::agent("origin", "Builder");
    assert!(
        deliver_in(&mut f.db.lock(), &f.group, &decisions, &offer, &marker)
            .unwrap()
            .is_none()
    );
    assert_eq!(pending(&f.db).len(), 1);
    assert!(f.events(&f.group.room, kind::STEERED).is_empty());
}

#[test]
fn deleting_thread_room_space_and_retaining_tasks_settles_wakes() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let room =
        f.db.create_room(&f.group.space, "Room", None, 10, 10)
            .unwrap();
    let thread =
        f.db.create_room(&f.group.space, "Thread", Some(&room.id), 10, 10)
            .unwrap();
    let by = Human {
        id: "alice".into(),
        name: "Alice".into(),
    };
    let mut group = f.group.clone();
    group.room = thread.id.clone();
    f.end(&group, "origin", "Thread end", None);
    crate::thread_deletion::delete_in(&f.db, &group.space, &thread.id, &by, None)
        .unwrap()
        .unwrap();
    assert!(pending(&f.db).is_empty());
    let child =
        f.db.create_room(&group.space, "Child", Some(&room.id), 10, 10)
            .unwrap();
    group.room = child.id;
    f.end(&group, "origin", "Child end", None);
    group.room = room.id;
    f.end(&group, "origin", "Room end", None);
    crate::thread_deletion::delete_in(&f.db, &group.space, &group.room, &by, None)
        .unwrap()
        .unwrap();
    assert!(pending(&f.db).is_empty());

    let expired = f.end(&f.group, "origin", "Expired", None);
    f.db.lock()
        .execute(
            "UPDATE runner_tasks SET ended_at = 0 WHERE id = ?1",
            [expired.task_id],
        )
        .unwrap();
    {
        let mut conn = f.db.lock();
        let tx = conn.transaction().unwrap();
        crate::tasks::sweep_in(&tx, now_ms(), &crate::tasks::SweepInput::default()).unwrap();
        tx.commit().unwrap();
    }
    assert!(pending(&f.db).is_empty());
    assert_eq!(
        f.events(&f.group.room, kind::TASK_ENDED).len(),
        1,
        "retention keeps the activity"
    );
    f.end(&f.group, "origin", "Space end", None);
    f.db.delete_space(&f.group.space, "alice", "Web").unwrap();
    assert!(pending(&f.db).is_empty());
}

#[tokio::test]
async fn declines_removed_member_deleted_agent_and_unusable_model_without_starting() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let state = f.state(None).await;
    let mut g = f.group.clone();
    g.user = "bob".into();
    f.end(&g, "origin", "Removed", None);
    f.db.remove_member(&g.space, &g.user).unwrap();
    f.end(&f.group, "origin", "No model", None);
    g.user = f.group.user.clone();
    g.agent = "deleted".into();
    f.db.lock().execute(
        "INSERT INTO space_agents (id, space_id, name, handle, description, color, created_at, updated_at)
             VALUES (?1, ?2, 'Builder', 'builder', 'Builds', 'blue', ?3, ?3)",
        params![g.agent, g.space, now_ms()],
    ).unwrap();
    f.end(&g, "origin", "Deleted agent", None);
    f.db.lock()
        .execute("DELETE FROM space_agents WHERE id = ?1", [&g.agent])
        .unwrap();
    drain(&state).await.unwrap();
    assert!(pending(&f.db).is_empty());
    let notes: Vec<_> = f
        .events(&g.room, kind::ERROR)
        .into_iter()
        .map(|e| e.text)
        .collect();
    assert_eq!(notes.len(), 3);
    assert!(notes[0].contains("no longer a member"));
    assert!(notes[1].contains("model connection can't be used here"));
    assert!(notes[2].contains("@builder wasn't told: the agent was deleted"));
    assert!(state.runs.list().is_empty());
}

#[tokio::test]
async fn a_sweep_with_no_new_ends_still_nudges_pending_work() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let state = f.state(None).await;
    f.end(&f.group, "original", "Missed announcement", None);
    assert_eq!(pending(&f.db).len(), 1);
    crate::tasks::sweep_once(&state).await.unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        state.tasks.ended().notified(),
    )
    .await
    .unwrap();
    drain(&state).await.unwrap();
    assert!(pending(&f.db).is_empty());
    assert_eq!(f.events(&f.group.room, kind::ERROR).len(), 1);
}

#[tokio::test]
async fn an_unusable_preferred_connection_does_not_fall_back_to_the_server_model() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let state = f
        .state(Some(crate::ModelConfig {
            model: "must-not-run".into(),
            base_url: "http://127.0.0.1:1/v1".into(),
            api_key: String::new(),
        }))
        .await;
    let choice = json!({ "provider_connection_id": "pc_removed" });
    f.db.lock()
        .execute(
            "INSERT INTO space_member_prefs (space_id, user_id, default_model, updated_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![f.group.space, f.group.user, choice.to_string(), now_ms()],
        )
        .unwrap();
    f.end(&f.group, "origin", "No fallback", None);
    drain(&state).await.unwrap();
    assert!(state.runs.list().is_empty());
    let notes = f.events(&f.group.room, kind::ERROR);
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0]
            .text
            .contains("model connection can't be used here")
    );
    assert!(!notes[0].text.contains("pc_removed"));
}

#[tokio::test]
async fn refuses_a_wake_when_its_space_is_at_the_run_limit() {
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let state = f
        .state(Some(crate::ModelConfig {
            model: "must-not-run".into(),
            base_url: "http://127.0.0.1:1/v1".into(),
            api_key: String::new(),
        }))
        .await;
    let limit = state.config.limits.max_space_runs;
    let active: Vec<_> = (0..limit)
        .map(|_| {
            state
                .runs
                .start(&f.group.space, &f.group.room, "alice", "other job")
                .unwrap()
        })
        .collect();
    f.end(&f.group, "origin", "Busy", None);
    drain(&state).await.unwrap();
    assert_eq!(state.runs.list().len(), active.len());
    assert!(pending(&f.db).is_empty());
    let notes = f.events(&f.group.room, kind::ERROR);
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0]
            .text
            .contains("the Space is running too many agents")
    );
}

#[tokio::test]
async fn a_batched_wake_has_one_started_marker_and_can_wake_again() {
    let (requests, mut model_calls) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let model_endpoint = axum::Router::new().route("/v1/chat/completions",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let requests = requests.clone();
            async move {
                requests.send(body).unwrap();
                axum::Json(json!({
                    "id":"stub","object":"chat.completion","created":1,"model":"fixture",
                    "choices": [{"index":0,"message":{"role":"assistant","content":"METRO_NO_REPLY"},"finish_reason":"stop"}],
                    "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
                }))
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listen = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, model_endpoint).await.unwrap() });
    let f = Fixture::new(Db::open_in_memory().unwrap());
    let state = f
        .state(Some(crate::ModelConfig {
            model: "fixture".into(),
            base_url: format!("http://{listen}/v1"),
            api_key: String::new(),
        }))
        .await;
    let a = f.end(&f.group, "original", "First", None);
    let b = f.end(&f.group, "original", "Second", None);
    f.db.lock()
        .execute(
            "UPDATE pending_wakes SET created_at = ?2 WHERE task_id = ?1",
            params![b.task_id, a.created_at - 1],
        )
        .unwrap();
    drain(&state).await.unwrap();
    let request = tokio::time::timeout(std::time::Duration::from_secs(5), model_calls.recv())
        .await
        .unwrap()
        .unwrap()
        .to_string();
    assert!(request.contains("Metro started this run because a background task ended"));
    assert!(request.contains(&a.task_id) && request.contains(&b.task_id));
    assert!(request.contains("task_ended") && request.contains("task-output"));
    let started = |f: &Fixture| {
        f.events(&f.group.room, kind::ACTIVITY)
            .into_iter()
            .filter_map(|e| e.activity)
            .filter(|a| a.phase.as_deref() == Some(crate::db::activity::STARTED))
            .collect::<Vec<_>>()
    };
    let markers = started(&f);
    assert_eq!(markers.len(), 1);
    let marker = &markers[0];
    assert_eq!(marker.woken_by.as_ref().unwrap(), &[a.task_id, b.task_id]);
    assert!(marker.pick.is_none());
    assert_eq!(
        state.runs.get(&marker.id).unwrap().task,
        "Background task \"First\" ended"
    );
    assert_eq!(
        state.runs.get(&marker.id).unwrap().trigger_event_id,
        a.event_id
    );
    assert!(pending(&f.db).is_empty());
    let c = f.end(&f.group, &marker.id, "Chained", None);
    drain(&state).await.unwrap();
    assert_eq!(started(&f)[1].woken_by.as_ref().unwrap(), &[c.task_id]);
    assert!(f.events(&f.group.room, kind::MESSAGE).is_empty());
}
