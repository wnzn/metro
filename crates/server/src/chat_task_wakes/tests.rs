use super::*;
use crate::db::Event;
use crate::runners::Visibility;
use crate::tasks::{End, Outcome, Wake};

struct Fx {
    db: Db,
    scope: String,
    key: String,
}

/// Alice's Chat with a runner, a Chat thread `ct-1`, and `bob` with none.
fn fx() -> Fx {
    let db = Db::open_in_memory().unwrap();
    let runner = db
        .create_runner("alice", "Laptop", Visibility::Personal, b"h", 5)
        .unwrap();
    let conn = db.lock();
    let chat = crate::scope::ensure_chat_scope_in(&conn, "alice").unwrap();
    conn.execute(
        "UPDATE chat_scopes SET runner_id = ?2, runner_generation = 1, runner_drop_before = 1
         WHERE scope_id = ?1",
        params![chat.scope_id, runner.id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chat_threads (id, user_id, title, created_at) VALUES ('ct-1', 'alice', 'Build', 1)",
        [],
    )
    .unwrap();
    drop(conn);
    Fx {
        key: format!("runner:{}", runner.id),
        scope: chat.scope_id,
        db,
    }
}

impl Fx {
    /// A running Chat task started from `conversation`, its start confirmed.
    fn task(&self, id: &str, conversation: &str) {
        self.db
            .lock()
            .execute(
                "INSERT INTO runner_tasks (id, space_id, room_id, started_by, agent_id, run_id,
                     command, runner_key, fence, instance, state, created_at, start_ack)
                 VALUES (?1, ?2, ?3, 'alice', 'chat', 'run-1', 'npm run dev', ?4, 1,
                         'ri-0000000000000001', 'running', 5, 1)",
                params![id, self.scope, conversation, self.key],
            )
            .unwrap();
    }

    fn end(&self, id: &str) -> Option<TaskEnded> {
        let mut conn = self.db.lock();
        let tx = conn.transaction().unwrap();
        let ended = crate::tasks::end_in(
            &tx,
            id,
            End {
                how: Outcome::Exited {
                    code: Some(1),
                    signal: None,
                },
                tail: Some("boom".into()),
                tail_confirmed: true,
                output_bytes: Some(4),
                wake: None,
            },
        )
        .unwrap();
        tx.commit().unwrap();
        ended
    }

    fn events(&self, thread: Option<&str>) -> Vec<Event> {
        let conn = self.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, kind, actor, actor_id, text, mentions, audience, activity, created_at
                 FROM personal_events WHERE user_id = 'alice' AND thread_id IS ?1 ORDER BY id",
            )
            .unwrap();
        stmt.query_map([thread], crate::db::row_event)
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn wakes(&self) -> Vec<(String, Option<String>, i64)> {
        let conn = self.db.lock();
        let mut stmt = conn
            .prepare("SELECT user_id, thread_id, event_id FROM chat_wakes ORDER BY event_id")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

#[test]
fn a_chat_tasks_end_is_an_event_in_its_conversation_with_a_wake_for_its_owner() {
    let f = fx();
    f.task("tk-0000000000000001", crate::tasks::CHAT_MAIN);
    f.task("tk-0000000000000002", "ct-1");
    let a = f.end("tk-0000000000000001").unwrap();
    let b = f.end("tk-0000000000000002").unwrap();
    assert_eq!((a.wake, b.wake), (Wake::Run, Wake::Run));
    // Each in the conversation it was started from, and nowhere else.
    let main = f.events(None);
    let thread = f.events(Some("ct-1"));
    assert_eq!(main.len(), 1);
    assert_eq!(thread.len(), 1);
    assert_eq!(main[0].kind, kind::TASK_ENDED);
    let payload: serde_json::Value = serde_json::from_str(&main[0].text).unwrap();
    assert_eq!(payload["state"], "exited");
    assert_eq!(payload["exit_code"], 1);
    assert_eq!(payload["agent"]["name"], "Metro");
    assert_eq!(payload["wake"], "run");
    // No Space event was written for a scope that has no room.
    let space_events: i64 =
        f.db.lock()
            .query_row("SELECT COUNT(*) FROM space_events", [], |r| r.get(0))
            .unwrap();
    assert_eq!(space_events, 0);
    // The durable wakes: the thread's and the main Chat's.
    assert_eq!(
        f.wakes(),
        vec![
            ("alice".to_owned(), None, main[0].id),
            ("alice".to_owned(), Some("ct-1".to_owned()), thread[0].id),
        ]
    );
}

#[test]
fn the_drain_takes_every_wake_once_and_batches_a_conversation_into_its_last_end() {
    let f = fx();
    for i in 1..=3 {
        f.task(&format!("tk-000000000000000{i}"), crate::tasks::CHAT_MAIN);
        f.end(&format!("tk-000000000000000{i}")).unwrap();
    }
    f.task("tk-0000000000000009", "ct-1");
    f.end("tk-0000000000000009").unwrap();
    let epoch =
        f.db.lock()
            .query_row("SELECT epoch FROM temp.wake_epoch", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap();
    let first = claim_next_in(&mut f.db.lock(), &epoch).unwrap().unwrap();
    let second = claim_next_in(&mut f.db.lock(), &epoch).unwrap().unwrap();
    assert!(claim_next_in(&mut f.db.lock(), &epoch).unwrap().is_none());
    // One turn for the main Chat (its last end), one for the thread.
    let main = [&first, &second]
        .into_iter()
        .find(|g| g.thread.is_none())
        .unwrap();
    assert!(
        [&first, &second]
            .iter()
            .any(|g| g.thread.as_deref() == Some("ct-1"))
    );
    assert_eq!(main.event.id, f.events(None).last().unwrap().id);
    // Claimed once; and none of it deleted yet: only a started turn does that.
    assert_eq!(f.wakes().len(), 4);
}

#[test]
fn an_end_after_its_thread_was_deleted_writes_no_event_and_no_wake() {
    let f = fx();
    f.task("tk-0000000000000001", "ct-gone");
    // The thread isn't there (deleted a moment ago): the end has nowhere to go.
    let ended = f.end("tk-0000000000000001").unwrap();
    assert_eq!(ended.wake, Wake::None);
    assert_eq!(ended.event_id, None);
    assert!(f.events(Some("ct-gone")).is_empty());
    assert!(f.wakes().is_empty());
}

#[test]
fn deleting_a_thread_or_clearing_a_chat_takes_its_tasks_events_and_wakes_together() {
    let f = fx();
    f.task("tk-0000000000000001", crate::tasks::CHAT_MAIN);
    f.task("tk-0000000000000002", "ct-1");
    f.task("tk-0000000000000003", "ct-1");
    // One had already ended, with its event and its wake waiting.
    f.end("tk-0000000000000002").unwrap();
    assert_eq!(f.wakes().len(), 1);
    {
        let mut conn = f.db.lock();
        let tx = conn.transaction().unwrap();
        // What deleting the thread does with its tasks.
        crate::tasks::chat_conversation_deleted(&tx, "alice", Some("ct-1")).unwrap();
        tx.execute("DELETE FROM personal_events WHERE thread_id = 'ct-1'", [])
            .unwrap();
        tx.commit().unwrap();
    }
    assert!(f.wakes().is_empty(), "the wake went with its task");
    let left: Vec<String> = {
        let conn = f.db.lock();
        let mut s = conn
            .prepare("SELECT id FROM runner_tasks ORDER BY id")
            .unwrap();
        s.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(left, vec!["tk-0000000000000001"]);
    // The task that was still running when its thread went has no row to end.
    assert!(f.end("tk-0000000000000003").is_none());
    assert!(f.events(Some("ct-1")).is_empty());
    // Clearing the main Chat in the same way: its running task can't leave
    // an event or a wake behind either.
    {
        let mut conn = f.db.lock();
        let tx = conn.transaction().unwrap();
        crate::tasks::chat_conversation_deleted(&tx, "alice", None).unwrap();
        tx.commit().unwrap();
    }
    assert!(f.end("tk-0000000000000001").is_none());
    assert!(f.events(None).is_empty());
    assert!(f.wakes().is_empty());
}

#[test]
fn a_wake_left_over_a_restart_is_dropped_with_a_note_when_old_and_kept_when_not() {
    let f = fx();
    f.task("tk-0000000000000001", crate::tasks::CHAT_MAIN);
    f.task("tk-0000000000000002", "ct-1");
    f.end("tk-0000000000000001").unwrap();
    f.end("tk-0000000000000002").unwrap();
    // The first is two hours old now.
    f.db.lock()
        .execute(
            "UPDATE chat_wakes SET created_at = ?1 WHERE task_id = 'tk-0000000000000001'",
            [crate::db::now_ms() - 2 * 3_600_000],
        )
        .unwrap();
    recover_in(&mut f.db.lock(), "new-epoch", crate::db::now_ms()).unwrap();
    let left = f.wakes();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].1.as_deref(), Some("ct-1"));
    let notes: Vec<Event> = f
        .events(None)
        .into_iter()
        .filter(|e| e.kind == kind::ERROR)
        .collect();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].text.contains("npm run dev"), "{}", notes[0].text);
    // The kept one is the new process's to drain.
    let taken = claim_next_in(&mut f.db.lock(), "new-epoch")
        .unwrap()
        .unwrap();
    assert_eq!(taken.thread.as_deref(), Some("ct-1"));
}

fn epoch_of(f: &Fx) -> String {
    f.db.lock()
        .query_row("SELECT epoch FROM temp.wake_epoch", [], |r| r.get(0))
        .unwrap()
}

fn dispatched(f: &Fx) -> Vec<(Option<String>, i64)> {
    let conn = f.db.lock();
    let mut s = conn
        .prepare("SELECT thread_id, dispatched FROM chat_wakes ORDER BY event_id")
        .unwrap();
    s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_shutdown_between_two_groups_leaves_the_second_waiting_and_a_restart_takes_both_back() {
    let f = fx();
    f.task("tk-0000000000000001", crate::tasks::CHAT_MAIN);
    f.task("tk-0000000000000002", "ct-1");
    f.end("tk-0000000000000001").unwrap();
    f.end("tk-0000000000000002").unwrap();
    let epoch = epoch_of(&f);
    // The drain claimed the first group and was told to stop: it never
    // claims the second.
    let first = claim_next_in(&mut f.db.lock(), &epoch).unwrap().unwrap();
    assert_eq!(first.thread, None);
    assert_eq!(
        dispatched(&f),
        vec![(None, 1), (Some("ct-1".to_owned()), 0)]
    );
    // Neither is lost: the process dies before either turn's marker.
    assert_eq!(f.wakes().len(), 2);
    // The next start takes both back, fresh.
    recover_in(&mut f.db.lock(), "next", crate::db::now_ms()).unwrap();
    assert_eq!(
        dispatched(&f),
        vec![(None, 0), (Some("ct-1".to_owned()), 0)]
    );
    assert!(claim_next_in(&mut f.db.lock(), "next").unwrap().is_some());
    assert!(claim_next_in(&mut f.db.lock(), "next").unwrap().is_some());
}

#[test]
fn a_turn_that_fails_before_it_starts_gives_its_wake_back_and_one_that_says_why_drops_it() {
    let f = fx();
    f.task("tk-0000000000000001", crate::tasks::CHAT_MAIN);
    f.task("tk-0000000000000002", "ct-1");
    f.end("tk-0000000000000001").unwrap();
    f.end("tk-0000000000000002").unwrap();
    let epoch = epoch_of(&f);
    let main = claim_next_in(&mut f.db.lock(), &epoch).unwrap().unwrap();
    let thread = claim_next_in(&mut f.db.lock(), &epoch).unwrap().unwrap();
    // The main Chat's turn failed before anything was said: it is given
    // back and the next drain claims it again.
    release_in(&f.db.lock(), &epoch, "alice", None, main.event.id).unwrap();
    let again = claim_next_in(&mut f.db.lock(), &epoch).unwrap().unwrap();
    assert_eq!(again.event.id, main.event.id);
    assert_eq!(f.wakes().len(), 2);
    // The thread's turn refused to start and said so in the Chat: dropped.
    drop_in(&f.db.lock(), &epoch, "alice", Some("ct-1"), thread.event.id).unwrap();
    assert_eq!(f.wakes().len(), 1);
}

#[test]
fn the_started_marker_deletes_exactly_the_wakes_of_its_own_conversation_up_to_its_trigger() {
    let f = fx();
    for (i, conv) in [
        (1, crate::tasks::CHAT_MAIN),
        (2, crate::tasks::CHAT_MAIN),
        (3, "ct-1"),
    ] {
        let id = format!("tk-000000000000000{i}");
        f.task(&id, conv);
        f.end(&id).unwrap();
    }
    let epoch = epoch_of(&f);
    let main = f.events(None);
    assert_eq!(main.len(), 2);
    // A later end of the same conversation arrives while the turn starts.
    f.task("tk-0000000000000004", crate::tasks::CHAT_MAIN);
    f.end("tk-0000000000000004").unwrap();
    let marker = crate::db::Activity::agent("turn-1".to_owned(), crate::db::Activity::AGENT_NAME)
        .at(crate::db::activity::STARTED);
    // A process that doesn't hold the wakes writes nothing.
    f.db.append_personal_for_message(
        "someone-else",
        "alice",
        main[1].id,
        kind::ACTIVITY,
        &Author::server(actor::AGENT),
        "",
        Some(&marker),
    )
    .unwrap();
    assert_eq!(f.wakes().len(), 4);
    let written =
        f.db.append_personal_for_message(
            &epoch,
            "alice",
            main[1].id,
            kind::ACTIVITY,
            &Author::server(actor::AGENT),
            "",
            Some(&marker),
        )
        .unwrap();
    assert!(written.is_some());
    // The two answered ends went with the marker; the thread's and the
    // later end stay.
    let left: Vec<_> = f.wakes().into_iter().map(|w| w.1).collect();
    assert_eq!(left, vec![Some("ct-1".to_owned()), None]);
    // An end whose event was deleted meanwhile starts nothing and deletes
    // nothing it doesn't own.
    f.db.lock()
        .execute("DELETE FROM personal_events WHERE id = ?1", [main[1].id])
        .unwrap();
    assert!(
        f.db.append_personal_for_message(
            &epoch,
            "alice",
            main[1].id,
            kind::ACTIVITY,
            &Author::server(actor::AGENT),
            "",
            Some(&marker),
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(f.wakes().len(), 2);
}

#[test]
fn detaching_the_runner_ends_each_chat_task_in_its_own_conversation_and_wakes_that_conversation() {
    let f = fx();
    f.task("tk-0000000000000001", crate::tasks::CHAT_MAIN);
    f.task("tk-0000000000000002", "ct-1");
    {
        let mut conn = f.db.lock();
        let tx = conn.transaction().unwrap();
        tx.execute(
            "UPDATE chat_scopes SET runner_id = NULL, runner_generation = runner_generation + 1
             WHERE scope_id = ?1",
            [&f.scope],
        )
        .unwrap();
        let ended = crate::tasks::assignment_changed_in(&tx, &f.scope).unwrap();
        tx.commit().unwrap();
        assert_eq!(ended.len(), 2);
    }
    for (thread, id) in [
        (None, "tk-0000000000000001"),
        (Some("ct-1"), "tk-0000000000000002"),
    ] {
        let events = f.events(thread);
        assert_eq!(events.len(), 1, "{id}");
        let p: serde_json::Value = serde_json::from_str(&events[0].text).unwrap();
        assert_eq!(p["task_id"], id);
        assert_eq!(p["stop_reason"], "runner_changed");
        assert_eq!(p["wake"], "run");
    }
    assert_eq!(f.wakes().len(), 2);
}
