//! Capture the paging origin at the queue claim, never at result receipt.
//! The queue only delivers the result of that claim to the task-start waiter.

use super::*;
use crate::db::read_runner_queue_version;
use crate::jobs::{ClaimedJob, CompleteError, JobOutcome, RunnerVersion};

fn versions(tx: &Connection, auth: &ReportAuth) -> rusqlite::Result<Vec<(String, RunnerVersion)>> {
    let mut verified = Vec::with_capacity(auth.spaces.len());
    for (sid, generation) in &auth.spaces {
        if let Some(version) = read_runner_queue_version(tx, sid)?
            && version.generation == *generation
        {
            verified.push((sid.clone(), version));
        }
    }
    Ok(verified)
}

pub(crate) async fn claim(
    state: &AppState,
    runner: Runner,
    headers: &axum::http::HeaderMap,
    body: &[u8],
) -> ApiResult<(Option<ClaimedJob>, Option<u64>)> {
    let auth = auth_of(&runner, headers)?;
    let key = key_of(&runner);
    let claimer = runner.claimer();
    let value: Value = serde_json::from_slice(body).unwrap_or_default();
    let advertisement = value.get("runner").and_then(Value::as_object);
    let v1 = advertisement
        .and_then(|a| a.get("features"))
        .is_some_and(|f| wire::Features::sanitize(f).tasks_v1);
    let folders = advertisement
        .and_then(|a| a.get("features"))
        .is_some_and(|f| wire::Features::sanitize(f).folders_v1);
    let instance = advertisement
        .and_then(protocol::advertised_instance)
        .map(str::to_owned);
    // What this claim says about the runner's host, for the organization-
    // runner rule on Chat jobs.
    let presence = crate::updates::parse_presence(body, 0);
    let jobs = state.jobs.clone();
    db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !live_report_credential(&tx, &auth)? {
            return Ok(Err(ApiError::unauthorized()));
        }
        let head = Head::get(&tx, &key)?.map(|head| head.session);
        let active = head.as_ref().and_then(|h| h.instance.as_deref());
        let paged = active.zip(instance.as_deref()).is_some_and(|(a, b)| a == b);
        let legacy = v1 && active.is_none() && instance.is_none();
        let mut spaces = versions(&tx, &auth)?;
        if !folders {
            // A runner without `folders_v1` never sees a scope that has a
            // chosen folder (or is a Chat), so it can't run one of its jobs
            // in its default folder. Those jobs wait; the owner is told to
            // update the runner.
            spaces.retain(|(sid, _)| {
                !crate::scope::Scope::is_chat_id(sid)
                    && !crate::scope::has_folder_in(&tx, sid).unwrap_or(true)
            });
        }
        let mut job = jobs.claim_filtered_at(&claimer, &spaces, paged || legacy, folders);
        if let Some(claimed) = &mut job
            && !attach_folder(&tx, claimed, folders)?
        {
            // The scope's folder row belongs to another runner: the job
            // fails, visibly, and nothing runs in the default folder.
            let _ = jobs.complete_at(
                &claimer,
                &spaces,
                &claimed.id,
                JobOutcome {
                    ok: false,
                    output: crate::scope::STALE_FOLDER.to_owned(),
                },
            );
            job = None;
        }
        // A Chat job on an organization runner runs only if what this claim
        // advertises allows it: fail it, visibly, otherwise.
        if let Some(claimed) = &job
            && let Some(why) = crate::chat_tools::claim_refusal(
                &tx,
                claimed.space_id.as_deref().unwrap_or_default(),
                &claimed.tool,
                presence.platform.clone(),
                presence.features,
            )?
        {
            let _ = jobs.complete_at(
                &claimer,
                &spaces,
                &claimed.id,
                JobOutcome {
                    ok: false,
                    output: format!("refused at claim: {why}"),
                },
            );
            job = None;
        }
        // Project files go only to a claim that says it reads them
        // (`project_v1`): a runner that restarted older never gets one.
        if let Some(claimed) = &job
            && crate::project::is_project_job(&claimed.tool, &claimed.arguments)
            && !presence.features.project_v1
        {
            let _ = jobs.complete_at(
                &claimer,
                &spaces,
                &claimed.id,
                JobOutcome {
                    ok: false,
                    output: "refused at claim: this runner can't read project files".to_owned(),
                },
            );
            job = None;
        }
        if let Some(job) = &job
            && job.tool == wire::START_JOB
        {
            let origin = if paged {
                Some((
                    head.as_ref().expect("matched paging head").epoch,
                    active.expect("matched instance"),
                ))
            } else {
                None
            };
            bind_claim(&tx, &key, job, origin)?;
        }
        let offer = instance.map(|_| head.map_or(0, |h| h.epoch));
        tx.commit()?;
        Ok(Ok((job, offer)))
    })
    .await?
}

/// The folder of the claimed job's scope, and the other folders of the same
/// runner for its overlap check, read in the claim's own transaction: the
/// same one that read the scope's generation and fence for this claim, under
/// the write lock. A folder change moves the fence in its own transaction,
/// so a job queued before it is failed by that fence (`observe`, called by
/// the claim with the version read here) and never handed out with the new
/// folder; a job the queue still holds was queued under this very folder.
/// The folder jobs name what they check themselves. A runner that serves
/// folders also gets the other folders with a job in the default folder: it
/// needs them to keep its skills folder clear of all.
///
/// `false`: the scope's folder row is stale; the job must fail.
fn attach_folder(tx: &Connection, job: &mut ClaimedJob, folders: bool) -> rusqlite::Result<bool> {
    use crate::scope::FolderState;
    let Some(sid) = job.space_id.clone() else {
        return Ok(true);
    };
    if crate::jobs::is_folder_job(&job.tool) {
        return Ok(true);
    }
    if crate::scope::Scope::is_chat_id(&sid) {
        job.scope = Some("chat");
    }
    let folder = match crate::scope::folder_state_in(tx, &sid)? {
        FolderState::Stale => return Ok(false),
        FolderState::Chosen(f) => Some(f),
        FolderState::None => None,
    };
    if (folder.is_some() || folders)
        && let Some((key, _)) = crate::scope::assignment_in(tx, &sid)?
    {
        job.others = crate::scope::others_in(tx, &key, &sid)?
            .into_iter()
            .map(|(scope, folder)| crate::jobs::OtherFolder { scope, folder })
            .collect();
    }
    job.folder = folder;
    Ok(true)
}

fn bind_claim(
    tx: &Connection,
    key: &str,
    job: &ClaimedJob,
    origin: Option<(u64, &str)>,
) -> anyhow::Result<()> {
    let id = job
        .arguments
        .get("task_id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("task start claim lacks a task id"))?;
    let sid = job.space_id.as_deref().expect("queue claim has a Space");
    let Some((current, fence)) = assignment_in(tx, sid)? else {
        anyhow::bail!("task start claim has no runner assignment");
    };
    anyhow::ensure!(current == key, "task start claim changed assignment");
    let changed = tx.execute(
        "UPDATE runner_tasks SET paging_epoch = ?5, paging_claim_instance = ?6, paging_legacy_claim = ?7
         WHERE id = ?1 AND runner_key = ?2 AND space_id = ?3 AND fence = ?4
             AND start_ack = 0 AND paging_epoch IS NULL AND paging_legacy_claim = 0
             AND state IN ('starting', 'stopping')",
        params![id, key, sid, fence, origin.map(|(epoch, _)| epoch as i64),
            origin.map(|(_, instance)| instance), origin.is_none()],
    )?;
    anyhow::ensure!(
        changed == 1,
        "task start claim no longer has its starting row"
    );
    Ok(())
}

pub(crate) async fn complete(
    state: &AppState,
    runner: Runner,
    headers: &axum::http::HeaderMap,
    id: String,
    outcome: JobOutcome,
) -> ApiResult<Result<(), CompleteError>> {
    let auth = auth_of(&runner, headers)?;
    let claimer = runner.claimer();
    let jobs = state.jobs.clone();
    db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !live_report_credential(&tx, &auth)? {
            return Ok(Err(ApiError::unauthorized()));
        }
        Ok(Ok(jobs.complete_at(
            &claimer,
            &versions(&tx, &auth)?,
            &id,
            outcome,
        )))
    })
    .await?
}

pub(crate) fn bind_start_result(
    tx: &Connection,
    row: &TaskRow,
    result: &StartResult,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        assigned(tx, row, &row.runner_key)?,
        "task start changed runner assignment"
    );
    let origin = origin(tx, &row.id)?;
    let head = Head::get(tx, &row.runner_key)?;
    if origin.observed_epoch().is_some()
        || head.as_ref().is_some_and(|h| h.session.instance.is_some())
    {
        anyhow::ensure!(
            row.instance.as_deref().is_none_or(|i| i == result.instance),
            "task start result changed runner instance"
        );
    }
    if let Some(epoch) = origin.epoch {
        anyhow::ensure!(
            origin.instance.as_deref() == Some(&result.instance),
            "task start result came from another runner instance"
        );
        anyhow::ensure!(
            head.as_ref()
                .is_some_and(|h| h.session.epoch == epoch && h.session.instance == origin.instance),
            "task start claim has been superseded"
        );
    }
    // A late start may become sweep-visible behind the cursor or have an
    // unknown registration at publication. Only a future publication may
    // infer its omission. A future-epoch row is also protected by its origin.
    tx.execute(
        "UPDATE runner_tasks SET
            paging_defer_epoch = p.epoch, paging_defer_snapshot = p.snapshot
         FROM runner_task_publications p
         WHERE runner_tasks.id = ?1 AND p.runner_key = ?2 AND runner_tasks.start_ack = 0",
        params![row.id, row.runner_key],
    )?;
    if !row.start_ack
        && let Some(head) = head.filter(|h| h.session.instance.is_some() && h.next.page > 0)
    {
        // The open scan may already have enumerated this task before
        // the exact registration was known (even for a bound claim).
        // Don't give that snapshot omission authority.
        tx.execute(
            "UPDATE runner_tasks SET paging_defer_epoch = ?2, paging_defer_snapshot = ?3
             WHERE id = ?1",
            params![row.id, head.session.epoch as i64, head.next.snapshot as i64],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{
        AuthFailure, AuthFuture, HumanAuth, new_registered_token, new_runner_token,
        runner_token_hash,
    };
    use crate::{Config, Limits};

    const A: &str = "ri-1111111111111111";
    const B: &str = "ri-2222222222222222";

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
    async fn paged_start_uses_the_claim_epoch_not_the_current_matching_instance() {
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
        let sid = state.db.create_space("alice", "Web", 10).unwrap().id;
        let token = new_runner_token().unwrap();
        let generation = state
            .db
            .set_runner_token(&sid, &runner_token_hash(&token))
            .unwrap()
            .unwrap();
        let runner = Runner {
            credential: RunnerCredential::Dedicated,
            spaces: vec![(sid.clone(), generation)],
            protocol: 2,
        };
        let key = key_of(&runner);
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        let open_head = |instance: &str, previous_epoch| {
            open_in(
                &state.db.lock(),
                &key,
                &OpenRequest {
                    instance: instance.into(),
                    previous_epoch,
                },
            )
            .unwrap()
            .unwrap()
            .epoch
        };
        let presence = |instance: &str| {
            let mut ad = json!({"features": ["tasks_v1"]});
            protocol::advertise(ad.as_object_mut().unwrap(), instance).unwrap();
            json!({"runner": ad}).to_string()
        };

        let Inserted::Task { id, .. } = insert_starting(
            &state,
            NewTask {
                space_id: sid.clone(),
                room_id: crate::db::LOBBY_ID.into(),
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
        let advert = presence(A);
        assert_eq!(
            claim(&state, runner.clone(), &headers, advert.as_bytes())
                .await
                .unwrap(),
            (None, Some(0))
        );
        let epoch = open_head(A, 0);
        assert_eq!(
            claim(
                &state,
                runner.clone(),
                &headers,
                br#"{"runner":{"features":["tasks_v1"]}}"#
            )
            .await
            .unwrap(),
            (None, None)
        );
        assert_eq!(
            claim(&state, runner.clone(), &headers, presence(B).as_bytes())
                .await
                .unwrap(),
            (None, Some(epoch))
        );
        let (job, offered) = claim(&state, runner.clone(), &headers, advert.as_bytes())
            .await
            .unwrap();
        assert_eq!(offered, Some(epoch));
        let job = job.unwrap();
        assert_eq!(job.tool, wire::START_JOB);
        assert_eq!(origin(&state.db.lock(), &id).unwrap().epoch, Some(epoch));

        let b = open_head(B, epoch);
        let publication = json!({"instance": B, "epoch": b, "page": {
            "position": {"snapshot": 1, "page": 0}, "gen": 4, "final": true, "tasks": []
        }});
        assert_eq!(
            post(
                State(state.clone()),
                runner.clone(),
                headers.clone(),
                publication.to_string().into()
            )
            .await
            .unwrap()
            .status(),
            StatusCode::OK
        );
        let replacement_epoch = open_head(A, b);
        assert!(replacement_epoch > epoch);
        let result = StartResult {
            task_id: id.clone(),
            instance: A.into(),
            generation: 1,
            state: StartState::Running,
            exit_code: None,
            signal: None,
            tail: "running".into(),
            output_bytes: 7,
        };
        let outcome = JobOutcome {
            ok: true,
            output: serde_json::to_string(&result).unwrap(),
        };
        complete(&state, runner.clone(), &headers, job.id, outcome)
            .await
            .unwrap()
            .unwrap();
        let accepted = wait.await.unwrap();
        let parsed = StartResult::parse(accepted.output.as_bytes()).unwrap();
        assert!(start_succeeded(&state, &id, &key, parsed).await.is_err());
        let row = get_in(&state.db.lock(), &id).unwrap().unwrap();
        assert!(!row.start_ack);
        assert_eq!(row.state, TaskState::Starting);
        assert_eq!(origin(&state.db.lock(), &id).unwrap().epoch, Some(epoch));

        let Inserted::Task { id, .. } = insert_starting(
            &state,
            NewTask {
                space_id: sid.clone(),
                room_id: crate::db::LOBBY_ID.into(),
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
        let (job, _) = claim(&state, runner.clone(), &headers, advert.as_bytes())
            .await
            .unwrap();
        let current_job = job.unwrap();
        let mut current = result;
        current.task_id.clone_from(&id);
        let outcome = JobOutcome {
            ok: true,
            output: serde_json::to_string(&current).unwrap(),
        };
        complete(&state, runner, &headers, current_job.id, outcome)
            .await
            .unwrap()
            .unwrap();
        let accepted = wait.await.unwrap();
        let parsed = StartResult::parse(accepted.output.as_bytes()).unwrap();
        assert!(matches!(
            start_succeeded(&state, &id, &key, parsed).await.unwrap(),
            Started::Running(_)
        ));
        assert_eq!(
            origin(&state.db.lock(), &id).unwrap().epoch,
            Some(replacement_epoch)
        );
        super::sweep_once(&state).await.unwrap();
        let row = get_in(&state.db.lock(), &id).unwrap().unwrap();
        assert_eq!(
            row.state,
            TaskState::Running,
            "the older publication cannot retire a replacement task"
        );
    }

    /// An organization runner's Chat: only this claim's own advertisement
    /// decides whether a command, a task start or an MCP call is handed out,
    /// however long ago it was queued or approved, and whatever the stored
    /// host report says.
    #[tokio::test]
    async fn an_org_runners_chat_jobs_need_this_claims_sandbox_or_waiver() {
        use crate::runners::Visibility;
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
        let org = state
            .db
            .create_runner(
                "carol",
                "Org",
                Visibility::Organization,
                &runner_token_hash(&token),
                5,
            )
            .unwrap();
        let personal_token = new_registered_token().unwrap();
        let mine = state
            .db
            .create_runner(
                "bob",
                "Mine",
                Visibility::Personal,
                &runner_token_hash(&personal_token),
                5,
            )
            .unwrap();
        let scope_of = |user: &str, runner: &str| {
            let conn = state.db.lock();
            let chat = crate::scope::ensure_chat_scope_in(&conn, user).unwrap();
            conn.execute(
                "UPDATE chat_scopes SET runner_id = ?2, runner_generation = 1, runner_drop_before = 1
                 WHERE scope_id = ?1",
                params![chat.scope_id, runner],
            )
            .unwrap();
            chat.scope_id
        };
        let alice = scope_of("alice", &org.id);
        let bob = scope_of("bob", &mine.id);
        let headers = |token: &str| {
            let mut h = axum::http::HeaderMap::new();
            h.insert(
                axum::http::header::AUTHORIZATION,
                format!("Bearer {token}").parse().unwrap(),
            );
            h
        };
        let runner = |id: &str, scope: &str| Runner {
            credential: RunnerCredential::Registered {
                runner_id: id.to_owned(),
            },
            spaces: vec![(scope.to_owned(), 1)],
            protocol: 2,
        };
        let advert = |sandbox: Option<&str>, waiver: bool| {
            let mut features = vec!["tasks_v1", "folders_v1"];
            if waiver {
                features.push("chat_unsandboxed_shell");
            }
            let mut r = json!({"features": features});
            if let Some(s) = sandbox {
                r["platform"] = json!({"os": "linux", "shell": "sh", "sandbox": s});
            }
            json!({"runner": r}).to_string()
        };
        // Queue a job, then let the runner claim it with `body`: the claim's
        // answer, and what the job's waiter was told.
        let tools = [
            ("workspace.shell", json!({"command": "ls"}), true),
            (
                wire::START_JOB,
                json!({"task_id": "tk-0000000000000001", "command": "x"}),
                true,
            ),
            (
                "workspace.mcp",
                json!({"server": "default", "tool": "t"}),
                false,
            ),
            ("workspace.mcp_list", json!({}), false),
            ("workspace.read", json!({"path": "a"}), true),
        ];
        let try_claim = |scope: String,
                         id: String,
                         token: String,
                         tool: &'static str,
                         args: Value,
                         body: String| {
            let state = state.clone();
            let h = headers(&token);
            let r = runner(&id, &scope);
            async move {
                let version = state.db.runner_queue_version(&scope).unwrap().unwrap();
                // A task start has its row, as the tool wrote it.
                let args = if tool == wire::START_JOB {
                    let Inserted::Task { id, .. } = insert_starting(
                        &state,
                        NewTask {
                            space_id: scope.clone(),
                            room_id: crate::tasks::CHAT_MAIN.into(),
                            started_by: "alice".into(),
                            agent_id: "chat".into(),
                            run_id: "run-1".into(),
                            label: None,
                            command: "x".into(),
                            expected_fence: None,
                        },
                    )
                    .await
                    .unwrap() else {
                        panic!("task insertion failed")
                    };
                    json!({"task_id": id, "command": "x"})
                } else {
                    args
                };
                let wait = state.jobs.enqueue_at(&scope, version, tool, args).unwrap();
                let (job, _) = claim(&state, r, &h, body.as_bytes()).await.unwrap();
                match job {
                    Some(job) => {
                        // Hand it back finished so the next one finds none.
                        let outcome = JobOutcome {
                            ok: true,
                            output: "{}".into(),
                        };
                        state
                            .jobs
                            .complete_at(
                                &format!("runner:{id}"),
                                &[(
                                    scope.clone(),
                                    state.db.runner_queue_version(&scope).unwrap().unwrap(),
                                )],
                                &job.id,
                                outcome,
                            )
                            .unwrap();
                        let _ = wait.await;
                        None
                    }
                    None => Some(wait.await.unwrap().output),
                }
            }
        };
        for (tool, args, command_like) in tools {
            let _ = command_like;
            let run = |sandbox: Option<&str>, waiver: bool| {
                try_claim(
                    alice.clone(),
                    org.id.clone(),
                    token.clone(),
                    tool,
                    args.clone(),
                    advert(sandbox, waiver),
                )
            };
            let shell_like = tool == "workspace.shell" || tool == wire::START_JOB;
            let mcp_like = tool.starts_with("workspace.mcp");
            // Queued under Docker, claimed by a runner restarted without it,
            // with a platform that doesn't say, or with none at all.
            for body in [(Some("none"), false), (None, false)] {
                let refused = run(body.0, body.1).await;
                match (shell_like || mcp_like, refused) {
                    (true, Some(out)) => {
                        assert!(out.starts_with("refused at claim:"), "{tool}: {out}")
                    }
                    (false, None) => {}
                    (needs, got) => panic!("{tool}: needs the gate {needs}, got {got:?}"),
                }
            }
            // The operator's waiver gives back commands and tasks, never MCP.
            let waived = run(Some("none"), true).await;
            assert_eq!(
                waived.is_some(),
                mcp_like,
                "{tool} with the waiver: {waived:?}"
            );
            // A Docker sandbox in this very claim is enough for all of them.
            assert_eq!(
                run(Some("docker"), false).await,
                None,
                "{tool} under Docker"
            );
        }
        // A personal runner's Chat and a Space's jobs are never refused here.
        for (tool, args) in [
            ("workspace.shell", json!({"command": "ls"})),
            ("workspace.mcp", json!({"server": "default", "tool": "t"})),
        ] {
            let got = try_claim(
                bob.clone(),
                mine.id.clone(),
                personal_token.clone(),
                tool,
                args,
                advert(None, false),
            )
            .await;
            assert_eq!(got, None, "{tool} on a personal runner");
        }
    }
}
