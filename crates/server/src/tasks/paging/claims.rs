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
    let instance = advertisement
        .and_then(protocol::advertised_instance)
        .map(str::to_owned);
    let jobs = state.jobs.clone();
    db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Err(e) = verify_report_auth(&tx, &auth)? {
            return Ok(Err(e.error()));
        }
        let head = Head::get(&tx, &key)?.map(|head| head.session);
        let active = head.as_ref().and_then(|h| h.instance.as_deref());
        let paged = active.zip(instance.as_deref()).is_some_and(|(a, b)| a == b);
        let legacy = v1 && active.is_none() && instance.is_none();
        let spaces = versions(&tx, &auth)?;
        let job = jobs.claim_reporting_at(&claimer, &spaces, paged || legacy);
        if paged
            && let Some(job) = &job
            && job.tool == wire::START_JOB
        {
            let epoch = head.as_ref().expect("matched paging head").epoch;
            bind_claim(&tx, &key, job, epoch, active.expect("matched instance"))?;
        }
        let offer = instance.map(|_| head.map_or(0, |h| h.epoch));
        tx.commit()?;
        Ok(Ok((job, offer)))
    })
    .await?
}

fn bind_claim(
    tx: &Connection,
    key: &str,
    job: &ClaimedJob,
    epoch: u64,
    instance: &str,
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
        "UPDATE runner_tasks SET paging_epoch = ?5, paging_claim_instance = ?6
         WHERE id = ?1 AND runner_key = ?2 AND space_id = ?3 AND fence = ?4
             AND start_ack = 0 AND paging_epoch IS NULL AND state IN ('starting', 'stopping')",
        params![id, key, sid, fence, epoch as i64, instance],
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
        if let Err(e) = verify_report_auth(&tx, &auth)? {
            return Ok(Err(e.error()));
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
    anyhow::ensure!(
        row.instance.as_deref().is_none_or(|i| i == result.instance),
        "task start result changed runner instance"
    );
    let origin = origin(tx, &row.id)?;
    if let Some(epoch) = origin.epoch {
        anyhow::ensure!(
            origin.instance.as_deref() == Some(&result.instance),
            "task start result came from another runner instance"
        );
        anyhow::ensure!(
            Head::get(tx, &row.runner_key)?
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
    Ok(())
}
