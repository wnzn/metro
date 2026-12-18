//! The folder a runner serves an assignment from.
//!
//! Every runner type serves a Space (and, since 0.7.5, a person's Chat) from
//! a folder the Space's owner (the Chat's owner) chose. The server stores the
//! choice with the assignment (`scope_folders`, see [`crate::scope`]); the
//! **runner** is the authority on whether a folder may be used, and checks it
//! again before every job.
//!
//! - `POST /v1/spaces/{sid}/runner/folder` `{folder, assignment_revision}`:
//!   asks the runner (a `folder.check` job) whether the folder is allowed and
//!   what its canonical path is, then stores it. Changing a folder moves the
//!   assignment's fence like replacing the runner does: jobs in flight fail
//!   and live background tasks end `runner_changed`.
//! - `POST /v1/spaces/{sid}/runner/folder/clear` `{assignment_revision}`:
//!   back to the default folder, guarded the same way.
//! - `POST /v1/spaces/{sid}/runner/folders/browse` `{path?}`: a `folder.list`
//!   job: the directories (never files) of the runner's host.
//! - `POST /v1/runner/folders/import` (the built-in runner's credential): its
//!   old `folders.json`, once.
//!
//! A runner that never said `folders_v1` is never handed a folder job, and
//! the owner is told to update it.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::{Json, Router};
use rusqlite::TransactionBehavior;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, JsonBody, db, no_store, owner_of};
use crate::auth::{Human, Runner, RunnerCredential};
use crate::db::Db;
use crate::jobs::{FOLDER_CHECK, FOLDER_LIST, JobError};
use crate::runner_caps::TasksSupport;
use metro_runner_ext::chosen::MAX_PATH_BYTES;

/// How long the owner waits for the runner to answer a folder job.
const WAIT: Duration = Duration::from_secs(20);

/// The refusal codes a runner may send (`metro_runner_ext::chosen`). Any
/// other code is shown as a plain refusal.
const CODES: [&str; 11] = [
    "folder_not_absolute",
    "folder_missing",
    "folder_is_link",
    "folder_not_directory",
    "folder_unsupported",
    "folder_is_root",
    "folder_is_home",
    "folder_in_app_data",
    "folder_overlaps",
    "folder_outside_roots",
    "folder_not_allowed",
];

pub const UPDATE_REQUIRED: &str = "Update this runner to choose a folder.";

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/spaces/{sid}/runner/folder", post(post_space_folder))
        .route(
            "/v1/spaces/{sid}/runner/folder/clear",
            post(post_space_folder_clear),
        )
        .route(
            "/v1/spaces/{sid}/runner/folders/browse",
            post(post_space_browse),
        )
        .route("/v1/runner/folders/import", post(post_import))
}

// ---- who may change a scope's folder ----

/// The scope's generation when `actor` may choose its folder now: the Space's
/// owner (for a Space).
fn guard_in(tx: &rusqlite::Connection, scope: &str, actor: &str) -> rusqlite::Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    if crate::scope::Scope::is_chat_id(scope) {
        // A Chat's folder is its owner's alone: no one else, no admin.
        return tx
            .query_row(
                "SELECT runner_generation FROM chat_scopes WHERE scope_id = ?1 AND user_id = ?2",
                rusqlite::params![scope, actor],
                |r| r.get(0),
            )
            .optional();
    }
    Ok(match Db::assignment_owner(tx, scope, actor)? {
        Some((true, generation)) => Some(generation),
        _ => None,
    })
}

/// Move the scope's generation and fence: who serves it, and from where,
/// changed. The new generation.
fn bump_in(tx: &rusqlite::Connection, scope: &str) -> rusqlite::Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    let table = if crate::scope::Scope::is_chat_id(scope) {
        "UPDATE chat_scopes SET runner_generation = runner_generation + 1,
             runner_drop_before = runner_generation + 1
         WHERE scope_id = ?1 RETURNING runner_generation"
    } else {
        "UPDATE spaces SET runner_generation = runner_generation + 1,
             runner_drop_before = runner_generation + 1
         WHERE id = ?1 RETURNING runner_generation"
    };
    tx.query_row(table, [scope], |r| r.get(0)).optional()
}

fn gone() -> ApiError {
    ApiError::not_found("no such Space")
}

fn stale() -> ApiError {
    ApiError::conflict("this runner assignment changed; nothing was changed")
        .with_code("assignment_changed")
}

fn update_required() -> ApiError {
    ApiError::conflict(UPDATE_REQUIRED).with_code("runner_update_required")
}

fn no_runner() -> ApiError {
    ApiError::conflict("there is no runner attached here").with_code("runner_not_configured")
}

// ---- the runner's answers ----

/// A refusal from the runner, as the owner sees it: a stable code and a
/// message that names no other assignment.
fn refusal(output: &str) -> ApiError {
    let Ok(v) = serde_json::from_str::<Value>(output) else {
        return ApiError::new(
            StatusCode::BAD_GATEWAY,
            "the runner could not check that folder",
        )
        .with_code("folder_check_failed");
    };
    let code = v["code"]
        .as_str()
        .and_then(|c| CODES.iter().copied().find(|k| *k == c))
        .unwrap_or("folder_not_allowed");
    let message = v["message"]
        .as_str()
        .map(|m| metro_runner_ext::clip(m, 300).to_owned())
        .filter(|m| !m.chars().any(char::is_control))
        .unwrap_or_else(|| "The runner can't use that folder.".to_owned());
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, message).with_code(code)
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

async fn timed_out(state: &AppState, scope: &str) -> ApiError {
    ApiError::new(
        StatusCode::GATEWAY_TIMEOUT,
        format!(
            "The runner didn't answer. {}",
            crate::runners::not_claimed_reason(state, scope).await
        ),
    )
    .with_code("runner_timeout")
}

/// What phase one learned, under the assignment fence it queued under.
struct Queued {
    generation: i64,
    waiter: std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<crate::jobs::JobOutcome, JobError>> + Send>,
    >,
}

/// Queue `tool` on `scope`'s runner in one snapshot: `actor` still chooses its
/// folder, the revision (when given) is still current, the runner can serve
/// folders. `others` are every other folder of this runner, for the check.
async fn queue(
    state: &AppState,
    scope: &str,
    actor: &str,
    revision: Option<i64>,
    tool: &'static str,
    make_args: impl FnOnce(Vec<(String, String)>) -> Value + Send + 'static,
) -> ApiResult<Queued> {
    let (scope, actor, jobs) = (scope.to_owned(), actor.to_owned(), state.jobs.clone());
    db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(generation) = guard_in(&tx, &scope, &actor)? else {
            return Ok(Err(gone()));
        };
        if revision.is_some_and(|r| r != generation) {
            return Ok(Err(stale()));
        }
        let Some((key, _)) = crate::scope::assignment_in(&tx, &scope)? else {
            return Ok(Err(no_runner()));
        };
        match crate::runner_caps::folders_support_in(&tx, &scope)? {
            TasksSupport::NoRunner => return Ok(Err(no_runner())),
            TasksSupport::Unsupported => return Ok(Err(update_required())),
            TasksSupport::Unknown | TasksSupport::Supported => {}
        }
        let Some(version) = crate::scope::queue_version_in(&tx, &scope)? else {
            return Ok(Err(no_runner()));
        };
        let others = crate::scope::others_in(&tx, &key, &scope)?;
        let args = make_args(others);
        Ok(jobs
            .enqueue_leased(&scope, version, tool, args, None)
            .map(|waiter| Queued {
                generation,
                waiter: Box::pin(waiter),
            })
            .map_err(|e| job_error(&e)))
    })
    .await?
}

// ---- set, clear ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetFolderBody {
    folder: String,
    /// Decimal string, as everywhere else.
    assignment_revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClearFolderBody {
    pub(crate) assignment_revision: String,
}

fn revision(raw: &str) -> ApiResult<i64> {
    raw.parse::<i64>()
        .ok()
        .filter(|r| *r >= 0 && r.to_string() == raw)
        .ok_or_else(|| ApiError::bad_request("invalid runner assignment revision"))
}

fn valid_folder_text(folder: &str) -> ApiResult<()> {
    if folder.is_empty() || folder.len() > MAX_PATH_BYTES || folder.chars().any(char::is_control) {
        return Err(
            ApiError::bad_request("enter a full folder path").with_code("folder_not_absolute")
        );
    }
    Ok(())
}

/// Choose `folder` for `scope`, guarded by `revision`. Returns the canonical
/// folder and the new revision.
pub(crate) async fn set_folder(
    state: &AppState,
    scope: &str,
    actor: &str,
    folder: &str,
    revision: i64,
) -> ApiResult<(String, i64)> {
    valid_folder_text(folder)?;
    let (sid, raw) = (scope.to_owned(), folder.to_owned());
    let queued = queue(
        state,
        scope,
        actor,
        Some(revision),
        FOLDER_CHECK,
        move |others| {
            json!({
                "scope": sid,
                "folder": raw,
                "others": others
                    .into_iter()
                    .map(|(scope, folder)| json!({"scope": scope, "folder": folder}))
                    .collect::<Vec<_>>(),
            })
        },
    )
    .await?;
    let outcome = match tokio::time::timeout(WAIT, queued.waiter).await {
        Ok(Ok(o)) => o,
        Ok(Err(JobError::NotClaimed)) | Err(_) => return Err(timed_out(state, scope).await),
        Ok(Err(e)) => return Err(job_error(&e)),
    };
    if !outcome.ok {
        return Err(refusal(&outcome.output));
    }
    let canonical = serde_json::from_str::<Value>(&outcome.output)
        .ok()
        .and_then(|v| v["folder"].as_str().map(str::to_owned))
        .filter(|f| !f.is_empty() && f.len() <= MAX_PATH_BYTES && !f.chars().any(char::is_control))
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "the runner answered without a folder",
            )
            .with_code("folder_check_failed")
        })?;
    // Commit only while nothing about the assignment changed meanwhile.
    let (scope_id, actor_id, stored) = (scope.to_owned(), actor.to_owned(), canonical.clone());
    let generation = queued.generation;
    let (new_generation, ended) = db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match guard_in(&tx, &scope_id, &actor_id)? {
            None => return Ok(Err(gone())),
            Some(g) if g != generation => return Ok(Err(stale())),
            Some(_) => {}
        }
        let Some((key, _)) = crate::scope::assignment_in(&tx, &scope_id)? else {
            return Ok(Err(stale()));
        };
        crate::scope::set_folder_in(&tx, &scope_id, &key, &stored, &actor_id, false)?;
        let Some(new_generation) = bump_in(&tx, &scope_id)? else {
            return Ok(Err(gone()));
        };
        let ended = crate::tasks::assignment_changed_in(&tx, &scope_id)?;
        tx.commit()?;
        Ok(Ok((new_generation, ended)))
    })
    .await??;
    state.jobs.revoke(scope, new_generation as u64);
    state.tasks.announce(&ended);
    tracing::info!(scope, generation = new_generation, "runner folder chosen");
    Ok((canonical, new_generation))
}

/// Back to the default folder, guarded by `revision`.
pub(crate) async fn clear_folder(
    state: &AppState,
    scope: &str,
    actor: &str,
    revision: i64,
) -> ApiResult<i64> {
    let (scope_id, actor_id) = (scope.to_owned(), actor.to_owned());
    let (new_generation, ended) = db(state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match guard_in(&tx, &scope_id, &actor_id)? {
            None => return Ok(Err(gone())),
            Some(g) if g != revision => return Ok(Err(stale())),
            Some(_) => {}
        }
        if crate::scope::assignment_in(&tx, &scope_id)?.is_none() {
            return Ok(Err(no_runner()));
        }
        if !crate::scope::clear_folder_in(&tx, &scope_id)? {
            return Ok(Err(ApiError::conflict(
                if crate::scope::Scope::is_chat_id(&scope_id) {
                    "this Chat already uses the runner's default folder"
                } else {
                    "this Space already uses the runner's default folder"
                },
            )
            .with_code("folder_not_set")));
        }
        let Some(new_generation) = bump_in(&tx, &scope_id)? else {
            return Ok(Err(gone()));
        };
        let ended = crate::tasks::assignment_changed_in(&tx, &scope_id)?;
        tx.commit()?;
        Ok(Ok((new_generation, ended)))
    })
    .await??;
    state.jobs.revoke(scope, new_generation as u64);
    state.tasks.announce(&ended);
    tracing::info!(scope, generation = new_generation, "runner folder cleared");
    Ok(new_generation)
}

// ---- browse ----

/// The directories under `path` (or the runner's starting folder). The
/// runner answers `{path, parent, entries: [{name, usable}]}`; it is rebuilt
/// here so nothing else reaches the person.
pub(crate) async fn browse(
    state: &AppState,
    scope: &str,
    actor: &str,
    path: Option<String>,
) -> ApiResult<Value> {
    if let Some(p) = &path {
        valid_folder_text(p)?;
    }
    let sid = scope.to_owned();
    let queued = queue(state, scope, actor, None, FOLDER_LIST, move |others| {
        json!({
            "scope": sid,
            "path": path,
            "others": others
                .into_iter()
                .map(|(scope, folder)| json!({"scope": scope, "folder": folder}))
                .collect::<Vec<_>>(),
        })
    })
    .await?;
    let outcome = match tokio::time::timeout(WAIT, queued.waiter).await {
        Ok(Ok(o)) => o,
        Ok(Err(JobError::NotClaimed)) | Err(_) => return Err(timed_out(state, scope).await),
        Ok(Err(e)) => return Err(job_error(&e)),
    };
    if !outcome.ok {
        return Err(refusal(&outcome.output));
    }
    // Still the person who may choose, on the same assignment, when it
    // arrives: nothing of the runner's host reaches anyone who lost access.
    let (scope_id, actor_id, generation) = (scope.to_owned(), actor.to_owned(), queued.generation);
    db(state, move |db| {
        let conn = db.lock();
        Ok(guard_in(&conn, &scope_id, &actor_id)? == Some(generation))
    })
    .await?
    .then_some(())
    .ok_or_else(|| job_error(&JobError::CredentialChanged))?;
    shape_listing(&outcome.output).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "the runner returned an invalid folder listing",
        )
        .with_code("folder_list_failed")
    })
}

/// Rebuild a runner's folder listing with only the known fields.
fn shape_listing(output: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(output).ok()?;
    let text = |x: &Value| {
        x.as_str()
            .filter(|s| s.len() <= MAX_PATH_BYTES && !s.chars().any(char::is_control))
            .map(str::to_owned)
    };
    let path = text(&v["path"])?;
    let parent = match &v["parent"] {
        Value::Null => None,
        other => Some(text(other)?),
    };
    let entries = v["entries"]
        .as_array()?
        .iter()
        .map(|e| {
            let name = e["name"]
                .as_str()
                .filter(|n| !n.is_empty() && n.len() <= 255 && !n.contains(['/', '\\']))
                .filter(|n| !n.chars().any(char::is_control))?;
            Some(json!({"name": name, "usable": e["usable"].as_bool().unwrap_or(false)}))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(json!({
        "path": path,
        "parent": parent,
        "entries": entries,
        "truncated": v["truncated"].as_bool().unwrap_or(false),
    }))
}

// ---- Space routes ----

pub async fn post_space_folder(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    body: JsonBody<SetFolderBody>,
) -> ApiResult<Response> {
    let space = owner_of(&state, &sid, &who).await?;
    let Json(body) = body?;
    let rev = revision(&body.assignment_revision)?;
    let (folder, generation) = set_folder(&state, &space.id, &who.id, &body.folder, rev).await?;
    Ok(no_store(
        StatusCode::OK,
        json!({"folder": folder, "assignment_revision": generation.to_string()}),
    ))
}

pub async fn post_space_folder_clear(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    body: JsonBody<ClearFolderBody>,
) -> ApiResult<Response> {
    let space = owner_of(&state, &sid, &who).await?;
    let Json(body) = body?;
    let rev = revision(&body.assignment_revision)?;
    let generation = clear_folder(&state, &space.id, &who.id, rev).await?;
    Ok(no_store(
        StatusCode::OK,
        json!({"assignment_revision": generation.to_string()}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowseBody {
    #[serde(default)]
    path: Option<String>,
}

pub async fn post_space_browse(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    body: JsonBody<BrowseBody>,
) -> ApiResult<Response> {
    let space = owner_of(&state, &sid, &who).await?;
    let Json(body) = body?;
    let listing = browse(&state, &space.id, &who.id, body.path).await?;
    Ok(no_store(StatusCode::OK, listing))
}

// ---- import of the built-in runner's folders.json ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportBody {
    folders: std::collections::BTreeMap<String, String>,
}

/// `POST /v1/runner/folders/import`: the desktop's built-in runner reports
/// the folders it kept in `folders.json` before the server held them. An
/// entry is applied only for a Space this runner serves now and that has no
/// folder yet; it is not treated as verified (the runner checks it before
/// every job) and moves no fence. That the runner still serves the Space is
/// checked again inside the write.
async fn post_import(
    State(state): State<AppState>,
    runner: Runner,
    body: JsonBody<ImportBody>,
) -> ApiResult<Response> {
    let RunnerCredential::Registered { runner_id } = runner.credential.clone() else {
        return Err(ApiError::forbidden(
            "only a registered runner can import folders",
        ));
    };
    let Json(body) = body?;
    let served: std::collections::HashSet<String> =
        runner.spaces.iter().map(|(s, _)| s.clone()).collect();
    let (applied, skipped) = db(&state, move |db| {
        Ok(import_in(
            &mut db.lock(),
            &runner_id,
            &served,
            &body.folders,
        )?)
    })
    .await?;
    Ok(no_store(
        StatusCode::OK,
        json!({
            "applied": applied,
            "skipped": skipped
                .into_iter()
                .map(|(space_id, reason)| json!({"space_id": space_id, "reason": reason}))
                .collect::<Vec<_>>(),
        }),
    ))
}

type Imported = (Vec<String>, Vec<(String, &'static str)>);

/// [`post_import`]'s write: one transaction, applied and skipped entries.
fn import_in(
    conn: &mut rusqlite::Connection,
    runner_id: &str,
    served: &std::collections::HashSet<String>,
    folders: &std::collections::BTreeMap<String, String>,
) -> rusqlite::Result<Imported> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(registered) = db_runner(&tx, runner_id)? else {
        return Ok((Vec::new(), Vec::new()));
    };
    if !registered.built_in {
        return Ok((
            Vec::new(),
            folders
                .keys()
                .map(|k| (k.clone(), "not_built_in"))
                .collect(),
        ));
    }
    let key = format!("runner:{runner_id}");
    let (mut applied, mut skipped) = (Vec::new(), Vec::new());
    for (sid, folder) in folders {
        // Served at sign-in, and still attached now, in this transaction:
        // a runner detached or replaced meanwhile writes nothing.
        let reason = if !matches!(
            crate::scope::Scope::parse(sid),
            Some(crate::scope::Scope::Space(_))
        ) || !served.contains(sid)
            || crate::scope::assignment_in(&tx, sid)?.is_none_or(|(k, _)| k != key)
        {
            Some("not_served")
        } else if folder.is_empty()
            || folder.len() > MAX_PATH_BYTES
            || folder.chars().any(char::is_control)
        {
            Some("invalid")
        } else {
            // A row for another runner is neither "unset" nor "set":
            // the entry stays with the runner, and the owner chooses.
            match crate::scope::folder_state_in(&tx, sid)? {
                crate::scope::FolderState::Chosen(_) => Some("already_set"),
                crate::scope::FolderState::Stale => Some("stale"),
                crate::scope::FolderState::None => None,
            }
        };
        match reason {
            Some(r) => skipped.push((sid.clone(), r)),
            None => {
                crate::scope::set_folder_in(&tx, sid, &key, folder, &registered.owner_id, true)?;
                applied.push(sid.clone());
            }
        }
    }
    tx.commit()?;
    Ok((applied, skipped))
}

fn db_runner(
    conn: &rusqlite::Connection,
    id: &str,
) -> rusqlite::Result<Option<crate::runners::RegisteredRunner>> {
    use rusqlite::OptionalExtension;
    conn.query_row(
        "SELECT id, name, visibility, owner_id, built_in FROM runners WHERE id = ?1",
        [id],
        crate::runners::row_runner,
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_keeps_a_known_code_and_a_short_clean_message() {
        let e = refusal(r#"{"code":"folder_overlaps","message":"That folder overlaps."}"#);
        assert_eq!(e.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(e.message(), "That folder overlaps.");
        let e = refusal(r#"{"code":"made_up","message":"x\u0007y"}"#);
        assert_eq!(e.message(), "The runner can't use that folder.");
        let e = refusal("boom");
        assert_eq!(e.status(), StatusCode::BAD_GATEWAY);
    }

    #[test]
    fn an_import_writes_nothing_for_a_space_the_runner_no_longer_serves() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let sid = db.create_space("alice", "Web", 10).unwrap().id;
        let mut conn = db.lock();
        for id in ["rn-old", "rn-new"] {
            conn.execute(
                "INSERT INTO runners (id, name, visibility, owner_id, token_hash, created_at,
                     built_in)
                 VALUES (?1, ?1, 'personal', 'alice', ?1, 0, 1)",
                [id],
            )
            .unwrap();
        }
        let attach = |conn: &rusqlite::Connection, runner: &str| {
            conn.execute(
                "INSERT INTO space_runners (space_id, runner_id, attached_by, attached_at)
                 VALUES (?1, ?2, 'alice', 0)
                 ON CONFLICT (space_id) DO UPDATE SET runner_id = excluded.runner_id",
                [sid.as_str(), runner],
            )
            .unwrap();
        };
        // `rn-old` served the Space when it signed in, then was replaced.
        attach(&conn, "rn-new");
        let served: std::collections::HashSet<String> = [sid.clone()].into();
        let folders: std::collections::BTreeMap<String, String> =
            [(sid.clone(), "/home/alice/p".to_owned())].into();
        let (applied, skipped) = import_in(&mut conn, "rn-old", &served, &folders).unwrap();
        assert!(applied.is_empty());
        assert_eq!(skipped, vec![(sid.clone(), "not_served")]);
        assert!(matches!(
            crate::scope::folder_state_in(&conn, &sid).unwrap(),
            crate::scope::FolderState::None
        ));
        // Detached altogether: the same.
        conn.execute("DELETE FROM space_runners WHERE space_id = ?1", [&sid])
            .unwrap();
        let (applied, _) = import_in(&mut conn, "rn-old", &served, &folders).unwrap();
        assert!(applied.is_empty());
        // Still attached: applied.
        attach(&conn, "rn-old");
        let (applied, _) = import_in(&mut conn, "rn-old", &served, &folders).unwrap();
        assert_eq!(applied, vec![sid.clone()]);
        assert!(matches!(
            crate::scope::folder_state_in(&conn, &sid).unwrap(),
            crate::scope::FolderState::Chosen(_)
        ));
    }

    #[test]
    fn a_listing_is_rebuilt_with_known_fields_only() {
        let out = r#"{"path":"/a","parent":"/","truncated":false,"secret":1,
            "entries":[{"name":"x","usable":true,"extra":"y"},{"name":"z"}]}"#;
        let v = shape_listing(out).unwrap();
        assert_eq!(
            v,
            json!({"path":"/a","parent":"/","truncated":false,
                   "entries":[{"name":"x","usable":true},{"name":"z","usable":false}]})
        );
        assert!(shape_listing(r#"{"path":"/a","entries":[{"name":"a/b"}]}"#).is_none());
        assert!(shape_listing(r#"{"path":"/a","entries":[{"name":""}]}"#).is_none());
        assert!(shape_listing("[]").is_none());
    }
}
