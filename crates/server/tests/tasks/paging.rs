use super::*;
use metro_runner_ext::tasks::paging as wire;
use metro_runner_ext::tasks::{MAX_REPORT_BYTES, TAIL_BYTES};

const OTHER: &str = "ri-0123456789abcdee";

async fn raw(
    s: &Server,
    token: &str,
    path: &str,
    body: impl Into<reqwest::Body>,
) -> reqwest::Response {
    s.http
        .post(format!("{}{path}", s.base))
        .bearer_auth(token)
        .header(PROTOCOL, "2")
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap()
}

async fn claim(s: &Server, token: &str, instance: Option<&str>) -> Option<u64> {
    let mut presence = linux();
    if let Some(instance) = instance {
        wire::advertise(presence.as_object_mut().unwrap(), instance).unwrap();
    }
    let r = raw(
        s,
        token,
        "/v1/runner/claim",
        json!({"runner": presence}).to_string(),
    )
    .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let headers: Vec<_> = r.headers().get_all(wire::OFFER_HEADER).iter().collect();
    match headers.as_slice() {
        [] => None,
        [head] => Some(wire::parse_offer(head.to_str().unwrap()).unwrap()),
        _ => panic!("duplicate offer"),
    }
}

async fn open(s: &Server, token: &str, instance: &str, previous_epoch: u64) -> reqwest::Response {
    raw(
        s,
        token,
        wire::OPEN_PATH,
        json!({"instance": instance, "previous_epoch": previous_epoch}).to_string(),
    )
    .await
}

async fn opened(s: &Server, token: &str, instance: &str, previous_epoch: u64) -> wire::OpenReply {
    let r = open(s, token, instance, previous_epoch).await;
    assert_eq!(r.status(), StatusCode::OK);
    wire::OpenReply::parse(&r.bytes().await.unwrap()).unwrap()
}

async fn exchange(
    s: &Server,
    token: &str,
    body: &str,
) -> (wire::Progress, metro_runner_ext::tasks::TaskOrders) {
    let r = raw(s, token, wire::REPORT_PATH, body.to_owned()).await;
    assert_eq!(r.status(), StatusCode::OK);
    let (progress, orders) = wire::Reply::parse(&r.bytes().await.unwrap()).unwrap();
    (progress.unwrap(), orders)
}

fn page(
    instance: &str,
    epoch: u64,
    position: (u64, u64),
    generation: u64,
    final_page: bool,
    tasks: Vec<Value>,
) -> String {
    json!({"instance": instance, "epoch": epoch, "page": {
        "position": {"snapshot": position.0, "page": position.1},
        "gen": generation, "final": final_page, "tasks": tasks
    }})
    .to_string()
}

async fn start(s: &Server, sid: &str, generation: u64) -> String {
    let (id, key) = s.start_task(sid, "alice").await;
    let r = tasks::start_succeeded(
        &s.state,
        &id,
        &key,
        StartResult {
            task_id: id.clone(),
            instance: INSTANCE.into(),
            generation,
            state: StartState::Running,
            exit_code: None,
            signal: None,
            tail: "from start".into(),
            output_bytes: 10,
        },
    )
    .await
    .unwrap();
    assert!(matches!(r, Started::Running(_)));
    id
}

fn mark(response: &reqwest::Response, status: StatusCode) {
    assert_eq!(response.status(), status);
    let markers: Vec<_> = response
        .headers()
        .get_all(wire::FENCE_HEADER)
        .iter()
        .collect();
    if status == StatusCode::GONE {
        assert_eq!(markers, [wire::SUPERSEDED_MARKER]);
    } else {
        assert!(markers.is_empty());
    }
}

async fn queue_read(
    s: &Server,
    sid: &str,
    key: &str,
    id: &str,
) -> tokio::task::JoinHandle<ReadOutcome> {
    let (state, sid, id) = (s.state.clone(), sid.to_owned(), id.to_owned());
    let task = tokio::spawn(async move {
        tasks::read_output(&state, &sid, &id, Some(0), 10)
            .await
            .unwrap()
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while s.state.tasks.pending_reads(key).0 == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    task
}

#[tokio::test]
async fn contiguous_pages_and_exact_final_replay_survive_restart_mid_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("paging.sqlite");
    let s = Server::start_on(Db::open(&path).unwrap()).await;
    let sid = s.space(ALICE, "Web").await;
    let (token, rid) = s.runner(ALICE, &sid).await;
    let key = format!("runner:{rid}");
    assert_eq!(claim(&s, &token, None).await, None);
    assert_eq!(
        s.report(&token, json!({"instance": INSTANCE, "gen": 0, "tasks": []}))
            .await
            .0,
        StatusCode::OK
    );
    let mut ids = Vec::new();
    for _ in 0..270 {
        ids.push(start(&s, &sid, 1).await);
    }
    ids.sort();
    let first_omitted = &ids[0];
    let last_omitted = &ids[269];
    let to_stop = &ids[268];
    assert_eq!(claim(&s, &token, Some(INSTANCE)).await, Some(0));
    assert_eq!(
        s.report(&token, json!({"instance": INSTANCE, "gen": 0, "tasks": []}))
            .await
            .0,
        StatusCode::OK
    );
    let epoch = opened(&s, &token, INSTANCE, 0).await.epoch;
    let last_report = s.state.tasks.last_report(&key);
    assert_eq!(
        s.report(&token, json!({"instance": OTHER, "gen": 99, "tasks": []}))
            .await
            .0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(
        s.report(&token, json!([])).await.0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(s.state.tasks.last_report(&key), last_report);

    let payload = "\n".repeat(TAIL_BYTES);
    let entries: Vec<_> = ids[1..269]
        .iter()
        .map(|id| running(id, &sid, Some(&payload)))
        .collect();
    assert!(page(INSTANCE, epoch, (1, 0), 2, true, entries.clone()).len() > MAX_REPORT_BYTES);
    let p0 = page(INSTANCE, epoch, (1, 0), 2, false, entries[..60].to_vec());
    let gap = page(INSTANCE, epoch, (1, 2), 2, true, vec![]);
    assert_eq!(
        exchange(&s, &token, &gap).await.0.disposition,
        wire::Disposition::Conflict
    );
    assert_eq!(exchange(&s, &token, &p0).await.0.next.page, 1);
    let fresh = start(&s, &sid, 4).await;
    assert!(task_ended_events(&s, &sid).await.is_empty());
    assert_eq!(
        s.post(
            ALICE,
            &format!("/v1/spaces/{sid}/tasks/{to_stop}/stop"),
            json!({})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let read = queue_read(&s, &sid, &key, to_stop).await;
    let bad_cutoff = page(INSTANCE, epoch, (1, 1), 3, false, entries[60..120].to_vec());
    let (p, orders) = exchange(&s, &token, &bad_cutoff).await;
    assert_eq!(p.disposition, wire::Disposition::Conflict);
    assert_eq!(orders.stop.as_slice(), std::slice::from_ref(to_stop));
    assert_eq!(orders.reads[0].task_id, *to_stop);
    let read_id = &orders.reads[0].id;

    for (index, entries) in entries.chunks(60).enumerate().skip(1).take(3) {
        let body = page(
            INSTANCE,
            epoch,
            (1, index as u64),
            2,
            false,
            entries.to_vec(),
        );
        let (progress, orders) = exchange(&s, &token, &body).await;
        assert_eq!(progress.next.page, index as u64 + 1);
        assert_eq!(orders.reads[0].id, *read_id);
    }
    assert!(task_ended_events(&s, &sid).await.is_empty());

    // Lose the final ack. A control exchange can still answer the read and
    // carry Stop while acceptance of the next page is blocked.
    let final_page = page(INSTANCE, epoch, (1, 4), 2, true, entries[240..].to_vec());
    assert_eq!(
        raw(&s, &token, wire::REPORT_PATH, final_page.clone())
            .await
            .status(),
        StatusCode::OK
    );
    let next_page = page(INSTANCE, epoch, (2, 0), 4, true, vec![]);
    let mut blocked: Value = serde_json::from_str(&next_page).unwrap();
    blocked["reads"] = json!([{"id": read_id, "task_id": to_stop, "ok": true,
        "from": 0, "to": 2, "total": 2, "dropped": 0, "text": "ok"}]);
    let (p, orders) = exchange(&s, &token, &blocked.to_string()).await;
    assert_eq!(p.disposition, wire::Disposition::SweepPending);
    assert_eq!(orders.stop.as_slice(), std::slice::from_ref(to_stop));
    assert!(orders.reads.is_empty());
    assert!(matches!(read.await.unwrap(), ReadOutcome::Output { text, .. } if text == "ok"));
    let late = start(&s, &sid, 2).await; // registration arrived after publication

    tasks::sweep_once(&s.state).await.unwrap();
    let events = task_ended_events(&s, &sid).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["task_id"], first_omitted.as_str());
    drop(s);

    let s = Server::start_on(Db::open(&path).unwrap()).await;
    let resumed = opened(&s, &token, INSTANCE, 0).await;
    assert_eq!(resumed.epoch, epoch);
    assert_eq!(resumed.next.snapshot, 2);
    assert!(resumed.sweep_pending);
    assert_eq!(
        exchange(&s, &token, &format!(" {final_page}"))
            .await
            .0
            .disposition,
        wire::Disposition::Conflict
    );
    let (p, orders) = exchange(&s, &token, &final_page).await;
    assert!(matches!(p.disposition, wire::Disposition::Ack { accepted } if accepted.page == 4));
    assert!(p.sweep_pending);
    assert_eq!(orders.stop.as_slice(), std::slice::from_ref(to_stop));
    assert!(
        s.state
            .tasks
            .live_output(&key, to_stop)
            .unwrap()
            .0
            .is_some()
    );
    let mut announcements = s.state.tasks.subscribe_ended();
    tasks::sweep_once(&s.state).await.unwrap();
    assert_eq!(announcements.try_recv().unwrap(), *last_omitted);
    assert!(announcements.try_recv().is_err());
    let p = exchange(&s, &token, &final_page).await.0;
    assert!(matches!(p.disposition, wire::Disposition::Ack { .. }));
    assert!(!p.sweep_pending);
    let events = task_ended_events(&s, &sid).await;
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["task_id"], last_omitted.as_str());
    assert!(announcements.try_recv().is_err());
    for id in [&fresh, &late] {
        let path = format!("/v1/spaces/{sid}/tasks/{id}/stop");
        assert_eq!(
            s.post(ALICE, &path, json!({})).await.0,
            StatusCode::ACCEPTED
        );
    }

    // Independent control orders rotate even when none of these targets is
    // on the last page. Keep read orders pending across multiple exchanges.
    let expected_stop: std::collections::HashSet<_> =
        ids[1..269].iter().chain([&fresh, &late]).cloned().collect();
    for id in ids[1..268].iter() {
        let path = format!("/v1/spaces/{sid}/tasks/{id}/stop");
        assert_eq!(
            s.post(ALICE, &path, json!({})).await.0,
            StatusCode::ACCEPTED
        );
    }
    let mut readers = Vec::new();
    for id in &ids[1..7] {
        let (state, sid, id) = (s.state.clone(), sid.clone(), id.clone());
        readers.push(tokio::spawn(async move {
            tasks::read_output(&state, &sid, &id, None, 8)
                .await
                .unwrap()
        }));
    }
    tokio::time::timeout(Duration::from_secs(3), async {
        while s.state.tasks.pending_reads(&key).0 != 6 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let control = json!({"instance": INSTANCE, "epoch": epoch}).to_string();
    let (_, first) = exchange(&s, &token, &control).await;
    let (_, second) = exchange(&s, &token, &control).await;
    assert_eq!(first.stop.len(), 256);
    assert_eq!(second.stop.len(), 256);
    let both: std::collections::HashSet<_> = first.stop.into_iter().chain(second.stop).collect();
    assert_eq!(both, expected_stop);
    assert_eq!(first.reads.len(), 4);
    assert_eq!(second.reads.len(), 4);
    assert_eq!(
        first
            .reads
            .iter()
            .chain(&second.reads)
            .map(|r| &r.id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        6
    );
    assert_eq!(s.state.tasks.pending_reads(&key), (6, 6));
    for task in readers {
        task.abort();
    }
}

#[tokio::test]
async fn supersession_rotation_and_dedicated_retirement_are_distinct() {
    let s = Server::start().await;
    let sid = s.space(ALICE, "Web").await;
    let token_path = format!("/v1/spaces/{sid}/runner-token");
    let (status, v) = s.post(ALICE, &token_path, json!({})).await;
    assert!(status.is_success(), "{v}");
    let token = v["token"].as_str().unwrap();
    let e1 = opened(&s, token, INSTANCE, 0).await.epoch;
    let page1 = page(INSTANCE, e1, (1, 0), 0, true, vec![]);
    assert!(exchange(&s, token, &page1).await.0.sweep_pending);
    let next = opened(&s, token, OTHER, e1).await;
    assert!(next.sweep_pending);
    let e2 = next.epoch;
    let key = format!("space:{sid}");
    let last_report = s.state.tasks.last_report(&key);
    mark(&open(&s, token, INSTANCE, 0).await, StatusCode::GONE);
    mark(
        &raw(&s, token, wire::REPORT_PATH, page1).await,
        StatusCode::GONE,
    );
    assert_eq!(s.state.tasks.last_report(&key), last_report);
    let next_page = page(OTHER, e2, (1, 0), 0, true, vec![]);
    assert_eq!(
        exchange(&s, token, &next_page).await.0.disposition,
        wire::Disposition::SweepPending
    );

    let (status, rotated) = s.post(ALICE, &token_path, json!({})).await;
    assert!(status.is_success(), "{rotated}");
    let rotated = rotated["token"].as_str().unwrap();
    mark(&open(&s, token, OTHER, e1).await, StatusCode::UNAUTHORIZED);
    mark(
        &raw(&s, token, wire::REPORT_PATH, next_page.clone()).await,
        StatusCode::UNAUTHORIZED,
    );
    assert_eq!(claim(&s, rotated, Some(OTHER)).await, Some(e2));
    assert_eq!(opened(&s, rotated, OTHER, e1).await.epoch, e2);
    assert_eq!(
        s.report(rotated, json!({"instance": OTHER, "gen": 0, "tasks": []}))
            .await
            .0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    tasks::sweep_once(&s.state).await.unwrap();
    assert!(matches!(
        exchange(&s, rotated, &next_page).await.0.disposition,
        wire::Disposition::Ack { .. }
    ));

    assert!(
        s.send(reqwest::Method::DELETE, ALICE, &token_path, None)
            .await
            .0
            .is_success()
    );
    let (status, replacement) = s.post(ALICE, &token_path, json!({})).await;
    assert!(status.is_success());
    let replacement = replacement["token"].as_str().unwrap();
    mark(
        &open(&s, rotated, OTHER, e1).await,
        StatusCode::UNAUTHORIZED,
    );
    mark(&open(&s, replacement, OTHER, e1).await, StatusCode::GONE);
    assert_eq!(
        s.report(
            replacement,
            json!({"instance": INSTANCE, "gen": 0, "tasks": []})
        )
        .await
        .0,
        StatusCode::OK
    );
    let tombstone = claim(&s, replacement, Some(INSTANCE)).await.unwrap();
    assert!(tombstone > e2);
    assert!(
        !opened(&s, replacement, INSTANCE, tombstone)
            .await
            .sweep_pending
    );
}

#[tokio::test]
async fn registered_detach_reattach_and_rotation_do_not_restore_legacy_mode() {
    let s = Server::start().await;
    let sid = s.space(ALICE, "Web").await;
    let (token, rid) = s.runner(ALICE, &sid).await;
    let epoch = opened(&s, &token, INSTANCE, 0).await.epoch;
    let path = format!("/v1/spaces/{sid}/runner");
    assert_eq!(
        s.send(reqwest::Method::DELETE, ALICE, &path, None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(claim(&s, &token, Some(INSTANCE)).await, Some(epoch));
    assert_eq!(
        s.report(&token, json!({"instance": INSTANCE, "gen": 0, "tasks": []}))
            .await
            .0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(
        s.send(
            reqwest::Method::PUT,
            ALICE,
            &path,
            Some(json!({"runner_id": rid}))
        )
        .await
        .0,
        StatusCode::OK
    );
    let (status, rotated) = s
        .post(ALICE, &format!("/v1/runners/{rid}/token"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);
    let replacement = rotated["token"].as_str().unwrap();
    let control = json!({"instance": INSTANCE, "epoch": epoch}).to_string();
    mark(
        &raw(&s, &token, wire::REPORT_PATH, control.clone()).await,
        StatusCode::UNAUTHORIZED,
    );
    assert_eq!(opened(&s, replacement, INSTANCE, epoch).await.epoch, epoch);
    assert_eq!(
        exchange(&s, replacement, &control).await.0.disposition,
        wire::Disposition::Control
    );
    assert_eq!(
        s.report(
            replacement,
            json!({"instance": INSTANCE, "gen": 0, "tasks": []})
        )
        .await
        .0,
        StatusCode::METHOD_NOT_ALLOWED
    );
}
