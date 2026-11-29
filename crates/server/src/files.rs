//! Private, read-only workspace reads through the Space's runner assignment.

use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::AppState;
use crate::api::{ApiError, ApiResult, db};
use crate::auth::Human;
use crate::db::{Db, read_runner_queue_version};
use crate::jobs::JobError;
use crate::tools::RunnerTool;

const WAIT: Duration = Duration::from_secs(12);
const PREVIEW_BYTES: usize = 256 * 1024;
const MAX_ENTRIES: usize = 2000;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/spaces/{sid}/files", get(list))
        .route("/v1/spaces/{sid}/files/content", get(content))
}

#[derive(Deserialize)]
struct FilesQuery {
    path: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
}

#[derive(Deserialize, Serialize)]
struct Listing {
    path: String,
    entries: Vec<Entry>,
    truncated: bool,
}

async fn list(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<impl IntoResponse> {
    let path = q
        .path
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| ".".into());
    let output = fetch(&state, who.id, sid, RunnerTool::List, &path).await?;
    let mut listing: Listing = serde_json::from_str(&output).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "the runner returned an invalid or oversized directory listing",
        )
    })?;
    listing.path = path;
    listing.truncated |= listing.entries.len() > MAX_ENTRIES;
    listing.entries.truncate(MAX_ENTRIES);
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(listing)))
}

async fn content(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<impl IntoResponse> {
    let path = q.path.unwrap_or_default();
    let mut text = fetch(&state, who.id, sid, RunnerTool::Read, &path).await?;
    let cut = strip_truncation_note(&mut text);
    let truncated = limit_preview(&mut text) || cut;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"path": path, "text": text, "truncated": truncated})),
    ))
}

/// The runners end a cut file with a note line of their own; it isn't file
/// content. Removes it and says whether it was there.
fn strip_truncation_note(text: &mut String) -> bool {
    let start = text.rfind('\n').map_or(0, |i| i + 1);
    let last = &text[start..];
    let note = [
        "[metro-runner: file truncated, ",
        "[metro-desktop: file truncated, ",
    ]
    .iter()
    .any(|p| last.starts_with(p))
        && last.ends_with(" shown]");
    if note {
        text.truncate(start.saturating_sub(1));
    }
    note
}

fn limit_preview(text: &mut String) -> bool {
    if text.len() <= PREVIEW_BYTES {
        return false;
    }
    let mut end = PREVIEW_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

async fn fetch(
    state: &AppState,
    user: String,
    sid: String,
    tool: RunnerTool,
    path: &str,
) -> ApiResult<String> {
    let job = {
        let (user, sid, jobs) = (user.clone(), sid.clone(), state.jobs.clone());
        let args = tool.runner_arguments(&json!({"path": path}));
        db(state, move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let Some(space) = Db::membership_in(&tx, &sid, &user)? else {
                return Ok(Err(ApiError::not_found("no such Space")));
            };
            let args = match args {
                Ok(args) => args,
                Err(err) => return Ok(Err(ApiError::bad_request(err))),
            };
            let Some(version) =
                read_runner_queue_version(&tx, &sid)?.filter(|_| space.runner_paired)
            else {
                return Ok(Err(ApiError::conflict("this Space has no runner")
                    .with_code("runner_not_configured")));
            };
            Ok(jobs
                .enqueue_leased(&sid, version, tool.runner_name(), args, None)
                .map(|waiter| (version.generation, waiter))
                .map_err(|err| job_error(&err)))
        })
        .await??
    };
    let (generation, waiter) = job;
    let result = tokio::time::timeout(WAIT, waiter).await;
    // A user removed while waiting (or an assignment that changed after the
    // runner answered) must not get the result, even if the runner sent it.
    let check_sid = sid.clone();
    db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction()?;
        if Db::membership_in(&tx, &check_sid, &user)?.is_none() {
            return Ok(Err(ApiError::not_found("no such Space")));
        }
        if read_runner_queue_version(&tx, &check_sid)?.map(|v| v.generation) != Some(generation) {
            return Ok(Err(job_error(&JobError::CredentialChanged)));
        }
        Ok(Ok(()))
    })
    .await??;

    match result {
        Ok(Ok(outcome)) if outcome.ok => Ok(outcome.output),
        // Runner errors can contain private host paths. Don't relay them.
        Ok(Ok(_)) => Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "the runner could not open this path; it may be missing, not allowed, or not the requested file type",
        ).with_code("workspace_path_unavailable")),
        Ok(Err(JobError::NotClaimed)) | Err(_) => Err(ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            // This may be a runner that is online but busy.
            format!(
                "Workspace request timed out. {}",
                crate::runners::not_claimed_reason(state, &sid).await
            ),
        ).with_code("runner_timeout")),
        Ok(Err(err)) => Err(job_error(&err)),
    }
}

fn job_error(err: &JobError) -> ApiError {
    let (status, code) = match err {
        JobError::QueueFull => (StatusCode::TOO_MANY_REQUESTS, "runner_queue_full"),
        JobError::CredentialChanged => (StatusCode::CONFLICT, "runner_changed"),
        JobError::NotClaimed | JobError::TimedOut => {
            (StatusCode::GATEWAY_TIMEOUT, "runner_timeout")
        }
    };
    ApiError::new(status, err.to_string()).with_code(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runner_truncation_note_is_not_file_content() {
        for runner in ["metro-runner", "metro-desktop"] {
            let mut t = format!("a\nb\n[{runner}: file truncated, 9 bytes total, 4 shown]");
            assert!(strip_truncation_note(&mut t));
            assert_eq!(t, "a\nb");
        }
        let mut t = "plain [metro-runner: file truncated, x shown]".to_string();
        assert!(!strip_truncation_note(&mut t));
        let mut t = String::new();
        assert!(!strip_truncation_note(&mut t));
    }
}
