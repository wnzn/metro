use super::*;
use crate::Secret;
use serde_json::json;

fn host() -> Arc<TaskHost> {
    TaskHost::new(
        "rn-1",
        "k",
        Hosted::new("http://127.0.0.1:9").unwrap(),
        Secret::new("test-token"),
        None,
        Vec::new(),
    )
}

fn insert(t: &mut Table, n: u64, tail: &[u8]) -> watch::Receiver<Option<EndedReason>> {
    let (stop, rx) = watch::channel(None);
    let (_, done) = watch::channel(None);
    let mut out = Ring::default();
    out.push(tail);
    t.generation += 1;
    t.tasks.insert(
        wire::task_id(n),
        Task {
            space_id: format!("s-{}", "f".repeat(50)),
            started_at: now_ms(),
            out: Arc::new(Mutex::new(out)),
            running_ack: None,
            terminal_confirmed: false,
            end: None,
            stop,
            done,
            forget_on_end: false,
            registration: Some(t.generation),
        },
    );
    rx
}

fn open(p: &mut Paging, shared: &Shared, next: protocol::Position, sweep_pending: bool) {
    assert!(
        p.reply(
            shared,
            RequestKind::Open,
            &protocol::OpenReply {
                epoch: p.epoch.unwrap_or(p.base + 1),
                next,
                sweep_pending,
            }
            .encode()
            .unwrap()
        )
    );
}

fn response(
    p: &mut Paging,
    s: &Shared,
    kind: RequestKind,
    progress: protocol::Progress,
    orders: TaskOrders,
) {
    let body = protocol::Reply { progress, orders }.encode().unwrap();
    assert!(p.reply(s, kind, &body));
}

fn plan(p: &mut Paging, s: &Shared) -> Option<Exchange> {
    p.plan(&s.instance, &mut lock(&s.table), true)
}

fn control(
    p: &mut Paging,
    s: &Shared,
    sweep_pending: bool,
    orders: TaskOrders,
) -> protocol::Request {
    p.next_control = Instant::now();
    p.last_was_control = false;
    let req = plan(p, s).unwrap();
    let parsed = protocol::Request::parse(&req.body).unwrap().request;
    assert!(parsed.page.is_none());
    response(
        p,
        s,
        req.kind,
        protocol::Progress {
            next: p.position,
            sweep_pending,
            disposition: protocol::Disposition::Control,
        },
        orders,
    );
    parsed
}

#[tokio::test]
async fn slow_http_control_and_pages_both_progress() {
    use axum::{Router, body::Bytes, routing::post};

    let task_id = wire::task_id(1);
    let read_id = wire::read_id(1);
    let (events, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new()
        .route(
            protocol::OPEN_PATH,
            post(|| async {
                protocol::OpenReply {
                    epoch: 1,
                    next: protocol::Position::FIRST,
                    sweep_pending: false,
                }
                .encode()
                .unwrap()
            }),
        )
        .route(
            protocol::REPORT_PATH,
            post({
                let task_id = task_id.clone();
                let read_id = read_id.clone();
                move |body: Bytes| {
                    let (events, task_id, read_id) =
                        (events.clone(), task_id.clone(), read_id.clone());
                    async move {
                        let req = protocol::Request::parse(&body).unwrap().request;
                        let mut orders = TaskOrders::default();
                        let (next, disposition) = if let Some(page) = req.page {
                            assert_eq!(page.position.snapshot, 1);
                            events
                                .send(if page.final_page {
                                    "final page"
                                } else {
                                    "page"
                                })
                                .unwrap();
                            // The old transport discarded this valid ACK.
                            tokio::time::sleep(wire::REPORT_EVERY + Duration::from_millis(100))
                                .await;
                            (
                                page.position.after(page.final_page).unwrap(),
                                protocol::Disposition::Ack {
                                    accepted: page.position,
                                },
                            )
                        } else {
                            let next = if let Some(answer) = req.reads.first() {
                                assert_eq!(answer.id, read_id);
                                assert_eq!(answer.text.as_deref(), Some("slow output"));
                                events.send("read answer").unwrap();
                                protocol::Position::FIRST.after(false).unwrap()
                            } else {
                                events.send("control").unwrap();
                                orders.stop.push(task_id.clone());
                                orders.reads.push(ReadOrder {
                                    id: read_id,
                                    task_id,
                                    offset: Some(0),
                                    max: 32,
                                });
                                protocol::Position::FIRST
                            };
                            // Control is already due when this response returns.
                            // Increasing the timeout alone still starves the page.
                            tokio::time::sleep(wire::REPORT_EVERY + Duration::from_millis(100))
                                .await;
                            (next, protocol::Disposition::Control)
                        };
                        protocol::Reply {
                            progress: protocol::Progress {
                                next,
                                sweep_pending: false,
                                disposition,
                            },
                            orders,
                        }
                        .encode()
                        .unwrap()
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let token = Secret::new("fixture");
    let host = TaskHost::new(
        "rn-1",
        "k",
        Hosted::new(&url).unwrap(),
        token.clone(),
        None,
        Vec::new(),
    );
    let stopped = {
        let mut table = lock(&host.shared.table);
        let stopped = insert(&mut table, 1, b"slow output");
        for n in 2..=protocol::MAX_PAGE_TASKS as u64 + 1 {
            insert(&mut table, n, b"");
        }
        stopped
    };
    assert!(!host.observe_claim(host.claim_stamp(&token), PagingOffer::Epoch(0)));
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        for expected in ["control", "page", "read answer", "final page"] {
            assert_eq!(observed.recv().await, Some(expected));
        }
        // Wait for application of the last ACK, not just its HTTP request.
        loop {
            if lock(&host.shared.cred).paging.as_ref().unwrap().completed == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    host.stop_channel().await;
    server.abort();
    result.expect("slow control and pages must both complete");
    assert_eq!(*stopped.borrow(), Some(EndedReason::Requested));
}

#[tokio::test]
async fn large_snapshot_keeps_the_cutoff_and_serves_stop_and_reads_while_paging_and_sweeping() {
    let host = host();
    let s = &host.shared;
    let mut p = Paging::new(&s.instance, 0);
    open(&mut p, s, protocol::Position::FIRST, false);
    let stopped = {
        let mut t = lock(&s.table);
        let mut stopped = insert(&mut t, 2, b"read me");
        for n in 3..=3_300 {
            insert(&mut t, n, &vec![b'"'; wire::TAIL_BYTES]);
        }
        assert!(bound_now(&t) > wire::MAX_REPORT_BYTES);
        assert!(admit(&mut t, &wire::task_id(1), "s-a").is_ok());
        assert!(!stopped.has_changed().unwrap());
        stopped.mark_unchanged();
        stopped
    };
    assert!(
        s.snapshot().is_none(),
        "never emit partial legacy snapshots"
    );
    host.stop_channel().await;
    let token = Secret::new("test-token");
    assert!(host.observe_claim(host.claim_stamp(&token), PagingOffer::Absent));
    assert_eq!(s.exchange_once(false, true).await, Step::Idle);
    assert_eq!(host.reporting_issue(), Some(LEGACY_OVERFLOW));
    assert_eq!(host.running(), 3299);
    let read_id = wire::read_id(1);
    let read = ReadOrder {
        id: read_id.clone(),
        task_id: wire::task_id(2),
        offset: Some(0),
        max: 32,
    };
    control(
        &mut p,
        s,
        false,
        TaskOrders {
            stop: vec![wire::task_id(2)],
            reads: vec![read.clone()],
            ..Default::default()
        },
    );
    assert!(stopped.has_changed().unwrap());
    let answered = control(&mut p, s, false, TaskOrders::default());
    assert_eq!(answered.reads[0].text.as_deref(), Some("read me"));
    assert_eq!(answered.reads[0].id, read_id);

    let mut seen = BTreeSet::new();
    let mut pages = 0;
    let cutoff = lock(&s.table).generation;
    while p.completed == 0 {
        let Some(req) = plan(&mut p, s) else { continue };
        let parsed = protocol::Request::parse(&req.body).unwrap().request;
        let Some(page) = parsed.page else {
            let position = p.position;
            response(
                &mut p,
                s,
                req.kind,
                protocol::Progress {
                    next: position,
                    sweep_pending: false,
                    disposition: protocol::Disposition::Control,
                },
                TaskOrders::default(),
            );
            continue;
        };
        assert!(page.tasks.len() <= protocol::MAX_PAGE_TASKS);
        assert!(req.body.len() <= wire::MAX_REPORT_BYTES);
        assert_eq!(page.generation, cutoff);
        if pages == 0 {
            let mut t = lock(&s.table);
            insert(&mut t, 1, b"new before first cursor");
            insert(&mut t, 3_301, b"new beyond scan upper bound");
        }
        for item in &page.tasks {
            assert!(item.tail.is_some());
            assert!(seen.insert(item.id.clone()));
        }
        pages += 1;
        response(
            &mut p,
            s,
            req.kind,
            protocol::Progress {
                next: page.position.after(page.final_page).unwrap(),
                sweep_pending: page.final_page,
                disposition: protocol::Disposition::Ack {
                    accepted: page.position,
                },
            },
            TaskOrders::default(),
        );
    }
    assert_eq!(seen.len(), 3299);
    assert!(pages > 20);
    assert!(!seen.contains(&wire::task_id(1)));
    assert!(
        plan(&mut p, s).is_none(),
        "a sweep blocks the next snapshot"
    );
    control(
        &mut p,
        s,
        true,
        TaskOrders {
            reads: vec![ReadOrder {
                id: wire::read_id(2),
                ..read
            }],
            ..Default::default()
        },
    );
    let req = control(&mut p, s, true, TaskOrders::default());
    assert_eq!(req.reads[0].text.as_deref(), Some("read me"));
    control(&mut p, s, false, TaskOrders::default());
    let next = plan(&mut p, s).unwrap();
    let page = protocol::Request::parse(&next.body)
        .unwrap()
        .request
        .page
        .unwrap();
    assert_eq!(page.tasks[0].id, wire::task_id(1));
    assert!(
        page.tasks
            .iter()
            .any(|t| t.id == wire::task_id(2) && t.tail.as_deref() == Some("read me"))
    );
}

#[tokio::test]
async fn lost_open_and_page_ack_keep_original_bytes_across_reconnect_and_cursor_ahead() {
    let host = host();
    let s = &host.shared;
    let mut p = Paging::new(&s.instance, 40);
    let first_open = plan(&mut p, s).unwrap();
    p.reconnect();
    assert_eq!(first_open.body, plan(&mut p, s).unwrap().body);
    assert_eq!(
        protocol::OpenRequest::parse(&first_open.body)
            .unwrap()
            .previous_epoch,
        40
    );
    open(&mut p, s, protocol::Position::FIRST, false);
    control(&mut p, s, false, TaskOrders::default());
    let first_page = plan(&mut p, s).unwrap(); // Empty startup snapshot.
    let accepted = protocol::Position::FIRST;
    let next = accepted.after(true).unwrap();
    p.reconnect();
    let after_rotation = plan(&mut p, s).unwrap();
    assert_eq!(after_rotation.body, first_open.body);
    open(&mut p, s, next, true);
    control(&mut p, s, true, TaskOrders::default());
    let replay = plan(&mut p, s).unwrap();
    assert_eq!(replay.body, first_page.body);
    // Syntactically valid but wrong successor cannot consume the final page.
    response(
        &mut p,
        s,
        replay.kind.clone(),
        protocol::Progress {
            next: accepted.after(false).unwrap(),
            sweep_pending: false,
            disposition: protocol::Disposition::Ack { accepted },
        },
        TaskOrders::default(),
    );
    assert_eq!(p.completed, 0);
    p.page_retry = Instant::now();
    assert_eq!(plan(&mut p, s).unwrap().body, first_page.body);
    response(
        &mut p,
        s,
        replay.kind,
        protocol::Progress {
            next,
            sweep_pending: true,
            disposition: protocol::Disposition::Ack { accepted },
        },
        TaskOrders::default(),
    );
    assert_eq!(p.completed, 1);
    assert!(p.pending.is_none());
}

#[tokio::test]
async fn deferred_terminal_tails_survive_expiry_and_exact_replay_until_receipted() {
    let host = host();
    let s = &host.shared;
    let ids = [wire::task_id(1), wire::task_id(2)];
    {
        let mut table = lock(&s.table);
        insert(&mut table, 1, b"");
        insert(&mut table, 2, b"final tail");
        for id in &ids {
            let task = table.tasks.get_mut(id).unwrap();
            task.end = Some(TaskEnd {
                ended: Ended::exited_code(0),
                at: task.started_at,
                since: Instant::now() - wire::RETAIN_ENDED,
            });
        }
    }
    let mut p = Paging::new(&s.instance, 0);
    open(&mut p, s, protocol::Position::FIRST, false);
    control(&mut p, s, false, TaskOrders::default());
    let first = plan(&mut p, s).unwrap();
    let next = p.position.after(true).unwrap();
    response(
        &mut p,
        s,
        first.kind,
        protocol::Progress {
            next,
            sweep_pending: false,
            disposition: protocol::Disposition::Ack {
                accepted: protocol::Position::FIRST,
            },
        },
        TaskOrders::default(),
    );
    assert_eq!(p.completed, 1);
    s.expire();
    assert_eq!(lock(&s.table).tasks.len(), 2);
    assert_eq!(lock(&lock(&s.table).tasks[&ids[1]].out).buf.capacity(), 0);
    let second = plan(&mut p, s).unwrap();
    let page = protocol::Request::parse(&second.body)
        .unwrap()
        .request
        .page
        .unwrap();
    assert_eq!(page.tasks[0].tail.as_deref(), Some(""));
    assert_eq!(page.tasks[1].tail.as_deref(), Some("final tail"));
    let successor = page.position.after(true).unwrap();
    p.reconnect();
    open(&mut p, s, successor, true);
    control(&mut p, s, true, TaskOrders::default());
    let retry = plan(&mut p, s).unwrap();
    assert_eq!(retry.body, second.body);
    let receipt = |next| {
        serde_json::to_vec(&json!({
            "progress": {"next": next, "sweep_pending": false,
                "disposition": {"kind": "ack", "accepted": page.position, "terminal_ids": ids}},
            "orders": {},
        }))
        .unwrap()
    };
    assert!(p.reply(
        s,
        retry.kind.clone(),
        &receipt(page.position.after(false).unwrap())
    ));
    assert_eq!(p.completed, 1);
    assert_eq!(lock(&s.table).tasks.len(), 2);
    assert!(p.reply(s, retry.kind, &receipt(successor)));
    assert_eq!(p.completed, 2);
    assert!(lock(&s.table).tasks.is_empty());
}

#[tokio::test]
async fn replay_orders_cannot_target_a_reused_task_id() {
    let host = host();
    let s = &host.shared;
    let id = wire::task_id(1);
    {
        let mut table = lock(&s.table);
        insert(&mut table, 1, b"old output");
        let task = table.tasks.get_mut(&id).unwrap();
        task.end = Some(TaskEnd {
            ended: Ended::exited_code(0),
            at: task.started_at,
            since: Instant::now(),
        });
    }
    let mut p = Paging::new(&s.instance, 0);
    open(&mut p, s, protocol::Position::FIRST, false);
    control(&mut p, s, false, TaskOrders::default());
    let original = plan(&mut p, s).unwrap();
    p.retry(&original.kind);
    control(
        &mut p,
        s,
        false,
        TaskOrders {
            forget: vec![id.clone()],
            ..Default::default()
        },
    );
    let other_id = wire::task_id(2);
    let (replacement, other) = {
        let mut table = lock(&s.table);
        assert!(!table.tasks.contains_key(&id));
        (
            insert(&mut table, 1, b"replacement output"),
            insert(&mut table, 2, b"independent output"),
        )
    };
    p.page_retry = Instant::now();
    let replay = plan(&mut p, s).unwrap();
    assert_eq!(replay.body, original.body);
    response(
        &mut p,
        s,
        replay.kind,
        protocol::Progress {
            next: protocol::Position::FIRST.after(true).unwrap(),
            sweep_pending: false,
            disposition: protocol::Disposition::Ack {
                accepted: protocol::Position::FIRST,
            },
        },
        TaskOrders {
            stop: vec![id.clone(), other_id],
            forget: vec![id.clone()],
            reads: vec![ReadOrder {
                id: wire::read_id(1),
                task_id: id.clone(),
                offset: Some(0),
                max: 32,
            }],
        },
    );
    assert_eq!(p.completed, 1);
    assert_eq!(*replacement.borrow(), None);
    assert_eq!(*other.borrow(), Some(EndedReason::Requested));
    let table = lock(&s.table);
    assert!(!table.tasks[&id].forget_on_end);
    assert!(table.answers.is_empty());
}

#[tokio::test]
async fn bad_progress_keeps_exact_bytes_but_applies_orders_and_polling() {
    let host = host();
    let s = &host.shared;
    let stop = insert(&mut lock(&s.table), 7, b"");
    let mut p = Paging::new(&s.instance, 0);
    open(&mut p, s, protocol::Position::FIRST, false);
    control(&mut p, s, false, TaskOrders::default());
    let sent = plan(&mut p, s).unwrap();
    let body = format!(
        r#"{{"progress":{{"next":{{"snapshot":2,"snapshot":3,"page":0}},"sweep_pending":false,"disposition":{{"kind":"ack","accepted":{{"snapshot":1,"page":0}}}}}},"orders":{{"stop":[{}]}}}}"#,
        json!(wire::task_id(7))
    );
    assert!(p.reply(s, sent.kind.clone(), body.as_bytes()));
    assert_eq!(*stop.borrow(), Some(EndedReason::Requested));
    assert_eq!(p.pending.as_ref().unwrap().body, sent.body);
    response(
        &mut p,
        s,
        sent.kind,
        protocol::Progress {
            next: protocol::Position::FIRST,
            sweep_pending: false,
            disposition: protocol::Disposition::Conflict,
        },
        TaskOrders::default(),
    );
    assert!(p.issue.is_some());
    assert!(plan(&mut p, s).is_none());
    control(&mut p, s, false, TaskOrders::default());
    assert_eq!(p.pending.as_ref().unwrap().body, sent.body);
}

#[tokio::test]
async fn bad_control_progress_keeps_original_read_until_valid_control_during_sweep() {
    let host = host();
    let s = &host.shared;
    let (first_stop, second_stop) = {
        let mut t = lock(&s.table);
        insert(&mut t, 1, b"original output");
        (insert(&mut t, 2, b""), insert(&mut t, 3, b""))
    };
    let read = ReadOrder {
        id: wire::read_id(1),
        task_id: wire::task_id(1),
        offset: Some(0),
        max: 32,
    };
    let mut p = Paging::new(&s.instance, 0);
    open(&mut p, s, protocol::Position::FIRST, true);
    control(
        &mut p,
        s,
        true,
        TaskOrders {
            reads: vec![read.clone()],
            ..Default::default()
        },
    );
    let original = lock(&s.table).answers[0].clone();
    assert_eq!(original.text.as_deref(), Some("original output"));
    {
        let mut t = lock(&s.table);
        t.tasks.get_mut(&read.task_id).unwrap().end = Some(TaskEnd {
            ended: Ended::wait_failed(),
            at: now_ms(),
            since: Instant::now() - wire::RETAIN_ENDED,
        });
    }
    s.expire();
    // The ring no longer serves the original bytes. A repeated read order
    // must keep the buffered answer, not take a fresh reading.
    assert_ne!(
        lock(&lock(&s.table).tasks[&read.task_id].out)
            .answer(&read)
            .text,
        original.text,
    );

    let wrong = protocol::Progress {
        next: protocol::Position::FIRST,
        sweep_pending: false,
        disposition: protocol::Disposition::Conflict,
    };
    let malformed = json!({
        "next": {"snapshot": 1, "page": 0},
        "sweep_pending": false,
        "disposition": {"kind": ["control"]},
    });
    let next_control = |p: &mut Paging| {
        assert!(
            plan(p, s).is_none(),
            "sweep blocks pages and control waits for its cadence"
        );
        p.next_control = Instant::now();
        let req = plan(p, s).unwrap();
        let parsed = protocol::Request::parse(&req.body).unwrap().request;
        assert!(parsed.page.is_none());
        assert_eq!(parsed.reads.len(), 1);
        assert_eq!(
            serde_json::to_vec(&parsed.reads[0]).unwrap(),
            serde_json::to_vec(&original).unwrap()
        );
        req
    };
    let mut retry = next_control(&mut p);
    let first_body = retry.body.clone();
    for (progress, task, stop) in [(malformed, 2, first_stop), (json!(wrong), 3, second_stop)] {
        let reply = json!({"progress": progress, "orders": {"stop": [wire::task_id(task)], "reads": [read]}});
        assert!(p.reply(s, retry.kind, &serde_json::to_vec(&reply).unwrap()));
        assert_eq!(*stop.borrow(), Some(EndedReason::Requested));
        retry = next_control(&mut p);
        assert_eq!(retry.body, first_body);
    }

    response(
        &mut p,
        s,
        retry.kind,
        protocol::Progress {
            // Control acknowledgements do not depend on the page cursor.
            next: protocol::Position::FIRST.after(true).unwrap(),
            sweep_pending: true,
            disposition: protocol::Disposition::Control,
        },
        TaskOrders::default(),
    );
    assert!(lock(&s.table).answers.is_empty());
    assert!(plan(&mut p, s).is_none());
}

#[tokio::test]
async fn old_transport_cannot_stop_a_task_after_same_instance_rotation() {
    use axum::{Router, body::Bytes, routing::post};
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            protocol::OPEN_PATH,
            post({
                let requests = requests.clone();
                move |body: Bytes| async move {
                    let req = protocol::OpenRequest::parse(&body).unwrap();
                    lock(&requests).push(body);
                    protocol::OpenReply {
                        epoch: req.previous_epoch + 1,
                        next: protocol::Position::FIRST,
                        sweep_pending: false,
                    }
                    .encode()
                    .unwrap()
                }
            }),
        )
        .route(
            protocol::REPORT_PATH,
            post({
                let (entered, release) = (entered.clone(), release.clone());
                move || async move {
                    entered.notify_one();
                    release.notified().await;
                    protocol::Reply {
                        progress: protocol::Progress {
                            next: protocol::Position::FIRST,
                            sweep_pending: false,
                            disposition: protocol::Disposition::Control,
                        },
                        orders: TaskOrders {
                            stop: vec![wire::task_id(77)],
                            ..Default::default()
                        },
                    }
                    .encode()
                    .unwrap()
                }
            }),
        );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let old = Secret::new("old-fixture");
    let new = Secret::new("new-fixture");
    let host = TaskHost::new(
        "rn-1",
        "k",
        Hosted::new(&url).unwrap(),
        old.clone(),
        None,
        Vec::new(),
    );
    host.stop_channel().await;
    let initial_stamp = host.claim_stamp(&old);
    assert!(host.advertise_claim(initial_stamp));
    assert!(!host.observe_claim(initial_stamp, PagingOffer::Epoch(3)));
    assert!(!host.advertise_claim(host.claim_stamp(&old)));
    assert_eq!(host.shared.exchange_once(false, true).await, Step::Sent);
    let old_stamp = host.claim_stamp(&old);
    assert!(host.advertise_claim(old_stamp));
    assert!(host.observe_claim(old_stamp, PagingOffer::Epoch(4)));
    let stopped = insert(&mut lock(&host.shared.table), 77, b"still here");
    host.shared.apply_orders(TaskOrders {
        reads: vec![ReadOrder {
            id: wire::read_id(1),
            task_id: wire::task_id(77),
            offset: Some(0),
            max: 32,
        }],
        ..Default::default()
    });
    let old_control = tokio::spawn({
        let host = host.clone();
        async move { host.shared.exchange_once(false, true).await }
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    host.pause().await.unwrap();
    host.resume(new.clone()).await;
    assert!(!host.observe_claim(old_stamp, PagingOffer::Epoch(550)));
    assert!(!host.advertise_claim(host.claim_stamp(&new)));
    release.notify_one();
    assert_eq!(old_control.await.unwrap(), Step::Idle);
    assert_eq!(*stopped.borrow(), None);
    assert_eq!(lock(&host.shared.table).answers.len(), 1);
    assert_eq!(host.shared.exchange_once(false, true).await, Step::Sent);
    assert!(host.observe_claim(host.claim_stamp(&new), PagingOffer::Epoch(4)));
    let requests = lock(&requests);
    assert_eq!(requests[0], requests[1]);
}
