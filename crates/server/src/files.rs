//! Private workspace reads and one-file saves through the Space's runner
//! assignment. Every call is one list, read or write job on that runner, as
//! the person asking: membership and the assignment are rechecked when the
//! job is queued and again before its result is returned, and nothing falls
//! back to another runner or this server's disk. No model, no room post.

use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::AppState;
use crate::api::{ApiError, ApiResult, JsonBody, db, member_of};
use crate::auth::Human;
use crate::db::{Db, read_runner_queue_version};
use crate::jobs::JobError;
use crate::tools::RunnerTool;
use metro_runner_ext::files;

const WAIT: Duration = Duration::from_secs(12);
/// What a preview shows, and so the largest file the editor opens: the most
/// `workspace.write` takes.
const PREVIEW_BYTES: usize = 1024 * 1024;
const MAX_WRITE_BYTES: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 2000;
/// A save's body: the content (at most 1 MiB, JSON-escaped up to six bytes
/// per byte) and a little more.
const SAVE_BODY_LIMIT: usize = MAX_WRITE_BYTES * 6 + 8 * 1024;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/spaces/{sid}/files", get(list))
        .route(
            "/v1/spaces/{sid}/files/content",
            get(content)
                .put(save)
                .layer(DefaultBodyLimit::max(SAVE_BODY_LIMIT)),
        )
        .route("/v1/chat/files", get(chat_list))
        .route(
            "/v1/chat/files/content",
            get(chat_content)
                .put(chat_save)
                .layer(DefaultBodyLimit::max(SAVE_BODY_LIMIT)),
        )
}

/// Whose folder a call reads: a Space's (any current member) or the
/// caller's own Chat's (its owner alone; the Chat's runner and chosen folder).
#[derive(Clone)]
enum Target {
    Space(String),
    Chat,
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
    /// Seconds since the Unix epoch; a runner older than 0.7.5 sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    modified: Option<i64>,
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
    list_in(state, who, Target::Space(sid), q).await
}

/// `GET /v1/chat/files?path=`: the same listing for your own Chat's folder.
async fn chat_list(
    State(state): State<AppState>,
    who: Human,
    Query(q): Query<FilesQuery>,
) -> ApiResult<impl IntoResponse> {
    list_in(state, who, Target::Chat, q).await
}

async fn list_in(
    state: AppState,
    who: Human,
    sid: Target,
    q: FilesQuery,
) -> ApiResult<impl IntoResponse> {
    let path = q
        .path
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| ".".into());
    let args = RunnerTool::List.runner_arguments(&json!({"path": path}));
    let output = fetch(&state, who.id, sid, RunnerTool::List, args).await?;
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
    content_in(state, who, Target::Space(sid), q).await
}

/// `GET /v1/chat/files/content?path=`: a file of your own Chat's folder.
async fn chat_content(
    State(state): State<AppState>,
    who: Human,
    Query(q): Query<FilesQuery>,
) -> ApiResult<impl IntoResponse> {
    content_in(state, who, Target::Chat, q).await
}

async fn content_in(
    state: AppState,
    who: Human,
    sid: Target,
    q: FilesQuery,
) -> ApiResult<impl IntoResponse> {
    let path = q.path.unwrap_or_default();
    let args = RunnerTool::Read.runner_arguments(&json!({"path": path}));
    let mut text = fetch(&state, who.id, sid, RunnerTool::Read, args).await?;
    let cut = strip_truncation_note(&mut text);
    let truncated = limit_preview(&mut text) || cut;
    // The hash names exactly the bytes shown; only a whole file has one, and
    // only a whole file can be edited and saved.
    let sha256 = (!truncated).then(|| files::sha256_hex(text.as_bytes()));
    let editable = !truncated && text.len() <= MAX_WRITE_BYTES;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "path": path,
            "text": text,
            "truncated": truncated,
            "size": text.len(),
            "sha256": sha256,
            "editable": editable,
        })),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveBody {
    path: String,
    content: String,
    /// The SHA-256 the person's copy was opened with (the `sha256` of the
    /// content read). The runner writes only if the file still has it.
    /// Absent: overwrite, or create.
    #[serde(default)]
    expected_sha256: Option<String>,
}

/// `PUT /v1/spaces/{sid}/files/content`: one UTF-8 file, at most 1 MiB,
/// written by the Space's own runner (`workspace.write`: jailed, atomic).
/// Any current member may save (decision D5). With `expected_sha256` the
/// runner refuses a file that changed since it was read (409 `file_changed`).
async fn save(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    body: JsonBody<SaveBody>,
) -> ApiResult<impl IntoResponse> {
    // Outsiders get 404 before anything about their request is judged.
    member_of(&state, &sid, &who).await?;
    save_in(state, who, Target::Space(sid), body).await
}

/// `PUT /v1/chat/files/content`: one file of your own Chat's folder, written
/// by the Chat's runner, with the same conflict check as a Space's.
async fn chat_save(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<SaveBody>,
) -> ApiResult<impl IntoResponse> {
    save_in(state, who, Target::Chat, body).await
}

async fn save_in(
    state: AppState,
    who: Human,
    sid: Target,
    body: JsonBody<SaveBody>,
) -> ApiResult<impl IntoResponse> {
    let axum::Json(body) = body?;
    if body.content.len() > MAX_WRITE_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("a file can be saved up to {MAX_WRITE_BYTES} bytes"),
        )
        .with_code("file_too_large"));
    }
    if let Some(h) = &body.expected_sha256
        && !files::valid_sha256(h)
    {
        return Err(ApiError::bad_request(
            "`expected_sha256` must be a lowercase hex SHA-256",
        ));
    }
    let args = RunnerTool::Write
        .runner_arguments(&json!({"path": body.path, "content": body.content}))
        .map(|mut args| {
            if let Some(h) = &body.expected_sha256 {
                args["expected_sha256"] = json!(h);
            }
            args
        });
    fetch(&state, who.id, sid, RunnerTool::Write, args).await?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "path": body.path,
            "bytes": body.content.len(),
            "sha256": files::sha256_hex(body.content.as_bytes()),
        })),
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
    target: Target,
    tool: RunnerTool,
    args: Result<serde_json::Value, String>,
) -> ApiResult<String> {
    let job = {
        let (user, target, jobs) = (user.clone(), target.clone(), state.jobs.clone());
        db(state, move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let (sid, paired) = match scope_of_in(&tx, &target, &user)? {
                Ok(found) => found,
                Err(err) => return Ok(Err(err)),
            };
            let args = match args {
                Ok(args) => args,
                Err(err) => return Ok(Err(ApiError::bad_request(err))),
            };
            let checked = args.get("expected_sha256").is_some();
            let Some(version) = read_runner_queue_version(&tx, &sid)?.filter(|_| paired) else {
                return Ok(Err(ApiError::conflict("this Space has no runner")
                    .with_code("runner_not_configured")));
            };
            // A runner that can't check never gets a job that depends on it
            // (it would refuse the unknown argument, or worse, ignore it).
            if checked && !crate::runner_caps::files_checked_write_in(&tx, &sid)? {
                return Ok(Err(ApiError::conflict(
                    "this runner can't check whether the file changed; \
                     update it, or save without the check",
                )
                .with_code("conflict_check_unsupported")));
            }
            Ok(jobs
                .enqueue_leased(&sid, version, tool.runner_name(), args, None)
                .map(|waiter| (sid, version.generation, waiter))
                .map_err(|err| job_error(&err)))
        })
        .await??
    };
    let (sid, generation, waiter) = job;
    let result = tokio::time::timeout(WAIT, waiter).await;
    // A user removed while waiting (or an assignment that changed after the
    // runner answered) must not get the result, even if the runner sent it.
    let (check_sid, check_target) = (sid.clone(), target.clone());
    db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction()?;
        match scope_of_in(&tx, &check_target, &user)? {
            Ok((now, _)) if now == check_sid => {}
            Ok(_) | Err(_) => return Ok(Err(ApiError::not_found("no such Space"))),
        }
        if read_runner_queue_version(&tx, &check_sid)?.map(|v| v.generation) != Some(generation) {
            return Ok(Err(job_error(&JobError::CredentialChanged)));
        }
        Ok(Ok(()))
    })
    .await??;

    match result {
        Ok(Ok(outcome)) if outcome.ok => Ok(outcome.output),
        // The one runner failure that has a meaning of its own: the file
        // changed since the writer opened it. Only the marker is looked at.
        Ok(Ok(outcome)) if outcome.output.contains(files::CONFLICT_MARKER) => {
            Err(ApiError::conflict(
                "the file changed (or was removed) since it was opened",
            )
            .with_code("file_changed"))
        }
        // Runner errors can contain private host paths. Don't relay them.
        Ok(Ok(_)) if tool == RunnerTool::Write => Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "the runner could not save this path; it may be a folder or a link, not allowed, or not writable",
        ).with_code("workspace_path_unavailable")),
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

/// The scope a call works on and whether a runner is paired with it: a Space
/// the caller is a member of (404 otherwise), or the caller's own Chat, which
/// must have a runner, a chosen folder that is still theirs, and a runner that
/// serves folders (409 with the reason's code otherwise).
fn scope_of_in(
    tx: &rusqlite::Connection,
    target: &Target,
    user: &str,
) -> rusqlite::Result<Result<(String, bool), ApiError>> {
    match target {
        Target::Space(sid) => Ok(match Db::membership_in(tx, sid, user)? {
            Some(space) => Ok((sid.clone(), space.runner_paired)),
            None => Err(ApiError::not_found("no such Space")),
        }),
        Target::Chat => Ok(match crate::chat_tools::resolve_in(tx, user) {
            Ok(crate::chat_tools::Access::Ready(offer)) => Ok((offer.scope.clone(), true)),
            Ok(crate::chat_tools::Access::NoRunner) => {
                Err(ApiError::conflict("your Chat has no runner")
                    .with_code("runner_not_configured"))
            }
            Ok(crate::chat_tools::Access::Unavailable(why, text)) => {
                Err(ApiError::conflict(text).with_code(why.code()))
            }
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "resolving the Chat's folder");
                Err(ApiError::internal(e))
            }
        }),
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
