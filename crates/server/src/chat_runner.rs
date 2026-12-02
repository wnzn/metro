//! A personal Chat's own runner.
//!
//! A person can attach **one** runner to their Chat: their own personal
//! runner (the desktop's built-in one or a registered one) or an
//! organization runner. It serves the main Chat and every Chat thread from a
//! folder the person chose, which the runner checks before every job
//! ([`crate::folders`]). Until a folder is chosen it works in its own default
//! folder, `spaces/<its scope id>/` under the runner's workspace (created
//! private, like a Space's), and **Use Default** goes back to it. A *stale*
//! choice is never "no choice": it fails, and nothing falls back.
//!
//! Everything here is the Chat owner's alone: the caller's own Chat is the
//! only one a route can name, there is no admin bypass, and nothing attaches
//! a Chat as a side effect (not creating a Space, not Set up of the built-in
//! runner, not Metro in Chat). A dedicated Space token never serves a Chat.
//!
//! The Chat is a *scope* ([`crate::scope`]): a random `c-…` id, a generation
//! that is its assignment revision, and a fence. Attaching, replacing and
//! detaching are guarded by that revision, like a Space's runner; replacing or
//! detaching ends the Chat's live background tasks and removes its folder.
//!
//! - `GET /v1/chat/runner`
//! - `POST /v1/chat/runner/attach` `{runner_id, assignment_revision}`:
//!   `null` attaches only while nothing is attached; a revision replaces
//!   exactly that assignment.
//! - `POST /v1/chat/runner/detach` `{assignment_revision}`
//! - `POST /v1/chat/runner/folder` `{folder, assignment_revision}`
//! - `POST /v1/chat/runner/folder/clear` `{assignment_revision}` (the default)
//! - `POST /v1/chat/runner/folders/browse` `{path?}`

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, JsonBody, db, no_store};
use crate::auth::Human;
use crate::db::now_ms;
use crate::runners::{NO_RUNNER, RegisteredRunner, row_runner};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/chat/runner", get(get_chat_runner))
        .route("/v1/chat/runner/attach", post(post_attach))
        .route("/v1/chat/runner/detach", post(post_detach))
        .route("/v1/chat/runner/folder", post(post_folder))
        .route("/v1/chat/runner/folder/clear", post(post_folder_clear))
        .route("/v1/chat/runner/folders/browse", post(post_browse))
}

fn revision(raw: &str) -> ApiResult<i64> {
    raw.parse::<i64>()
        .ok()
        .filter(|r| *r >= 0 && r.to_string() == raw)
        .ok_or_else(|| ApiError::bad_request("invalid runner assignment revision"))
}

fn changed() -> ApiError {
    ApiError::conflict("your Chat's runner assignment changed; nothing was changed")
        .with_code("assignment_changed")
}

/// What the Chat has now, for the person who owns it.
struct View {
    runner: Option<RegisteredRunner>,
    platform: Value,
    folder: crate::scope::FolderState,
    support: crate::runner_caps::TasksSupport,
    revision: i64,
    /// The runner can refuse a save of a file that changed (`files_v1`).
    files_check: bool,
    /// The tools and why some are off ([`crate::chat_tools::tools_view`]).
    workspace: Value,
}

fn read_view(conn: &Connection, user: &str) -> anyhow::Result<View> {
    let workspace = crate::chat_tools::tools_view(conn, user)?;
    let chat = crate::scope::chat_scope_of_user_in(conn, user)?;
    let Some(chat) = chat else {
        return Ok(View {
            runner: None,
            platform: Value::Null,
            folder: crate::scope::FolderState::None,
            support: crate::runner_caps::TasksSupport::NoRunner,
            revision: 0,
            files_check: false,
            workspace,
        });
    };
    let runner = chat
        .runner_id
        .as_deref()
        .map(|id| {
            conn.query_row(
                "SELECT id, name, visibility, owner_id, built_in FROM runners WHERE id = ?1",
                [id],
                row_runner,
            )
        })
        .transpose()?;
    let platform = match &runner {
        Some(r) => crate::runner_caps::platform_value(conn, &format!("runner:{}", r.id), None)?,
        None => Value::Null,
    };
    Ok(View {
        folder: crate::scope::folder_state_in(conn, &chat.scope_id)?,
        support: crate::runner_caps::folders_support_in(conn, &chat.scope_id)?,
        runner,
        platform,
        revision: chat.generation,
        files_check: crate::runner_caps::files_checked_write_in(conn, &chat.scope_id)?,
        workspace,
    })
}

fn body_of(state: &AppState, who: &Human, v: &View) -> Value {
    use crate::scope::FolderState;
    let runner = v
        .runner
        .as_ref()
        .map(|r| crate::runners::view(r, who, state, v.platform.clone()));
    let folder = match &v.folder {
        FolderState::Chosen(path) => json!({"custom": true, "path": path}),
        FolderState::Stale => json!({
            "custom": true,
            "stale": true,
            "problem": crate::scope::STALE_FOLDER,
        }),
        FolderState::None => json!({"custom": false}),
    };
    json!({
        "runner": runner,
        "folder": folder,
        "folder_support": v.support.as_str(),
        "assignment_revision": v.revision.to_string(),
        "files_check": v.files_check,
        // What the agent can do with it, and why not, when it can't.
        "workspace": v.workspace,
    })
}

async fn current(state: &AppState, who: &Human) -> ApiResult<Value> {
    let uid = who.id.clone();
    let view = db(state, move |db| read_view(&db.lock(), &uid)).await?;
    Ok(body_of(state, who, &view))
}

pub async fn get_chat_runner(State(state): State<AppState>, who: Human) -> ApiResult<Response> {
    Ok(no_store(StatusCode::OK, current(&state, &who).await?))
}

// ---- attach, detach ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachBody {
    runner_id: String,
    /// Decimal string, or `null` to attach only while nothing is attached.
    assignment_revision: Option<String>,
}

enum Attached {
    NoSuchRunner,
    Present,
    Changed,
    Done {
        scope: String,
        generation: u64,
        ended: crate::tasks::EndedTasks,
    },
    Unchanged,
}

fn attach_in(
    tx: &Connection,
    user: &str,
    runner_id: &str,
    revision: Option<i64>,
) -> anyhow::Result<Attached> {
    let runner = tx
        .query_row(
            "SELECT id, name, visibility, owner_id, built_in FROM runners WHERE id = ?1",
            [runner_id],
            row_runner,
        )
        .optional()?;
    // Your own personal runner, or an organization one: nothing else exists
    // for you.
    let Some(runner) = runner.filter(|r| r.visible_to(user)) else {
        return Ok(Attached::NoSuchRunner);
    };
    let chat = crate::scope::ensure_chat_scope_in(tx, user)?;
    match revision {
        None if chat.runner_id.is_some() => return Ok(Attached::Present),
        Some(r) if r != chat.generation => return Ok(Attached::Changed),
        _ => {}
    }
    if chat.runner_id.as_deref() == Some(&runner.id) {
        return Ok(Attached::Unchanged);
    }
    let generation: i64 = tx.query_row(
        "UPDATE chat_scopes SET runner_id = ?2, attached_at = ?3,
             runner_generation = runner_generation + 1,
             runner_drop_before = runner_generation + 1
         WHERE scope_id = ?1 RETURNING runner_generation",
        params![chat.scope_id, runner.id, now_ms()],
        |r| r.get(0),
    )?;
    let ended = crate::tasks::assignment_changed_in(tx, &chat.scope_id)?;
    Ok(Attached::Done {
        scope: chat.scope_id,
        generation: generation as u64,
        ended,
    })
}

pub async fn post_attach(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<AttachBody>,
) -> ApiResult<Response> {
    let Json(body) = body?;
    if crate::config::validate_id(&body.runner_id).is_err() {
        return Err(ApiError::not_found(NO_RUNNER));
    }
    let revision = body
        .assignment_revision
        .as_deref()
        .map(self::revision)
        .transpose()?;
    let (uid, rid) = (who.id.clone(), body.runner_id);
    let attached = db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = attach_in(&tx, &uid, &rid, revision)?;
        tx.commit()?;
        Ok(out)
    })
    .await?;
    match attached {
        Attached::NoSuchRunner => return Err(ApiError::not_found(NO_RUNNER)),
        Attached::Present => {
            return Err(
                ApiError::conflict("your Chat already has a runner; nothing was changed")
                    .with_code("runner_present"),
            );
        }
        Attached::Changed => return Err(changed()),
        Attached::Unchanged => {}
        Attached::Done {
            scope,
            generation,
            ended,
        } => {
            // Whatever was queued or claimed for the previous runner fails.
            state.jobs.revoke(&scope, generation);
            state.tasks.announce(&ended);
            tracing::info!(generation, "chat runner attached");
        }
    }
    Ok(no_store(StatusCode::OK, current(&state, &who).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachBody {
    assignment_revision: String,
}

pub async fn post_detach(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<DetachBody>,
) -> ApiResult<Response> {
    let Json(body) = body?;
    let revision = self::revision(&body.assignment_revision)?;
    let uid = who.id.clone();
    let out = db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(chat) = crate::scope::chat_scope_of_user_in(&tx, &uid)? else {
            return Ok(None);
        };
        if chat.runner_id.is_none() || chat.generation != revision {
            return Ok(None);
        }
        let generation: i64 = tx.query_row(
            "UPDATE chat_scopes SET runner_id = NULL, attached_at = NULL,
                 runner_generation = runner_generation + 1,
                 runner_drop_before = runner_generation + 1
             WHERE scope_id = ?1 RETURNING runner_generation",
            [&chat.scope_id],
            |r| r.get(0),
        )?;
        let ended = crate::tasks::assignment_changed_in(&tx, &chat.scope_id)?;
        tx.commit()?;
        Ok(Some((chat.scope_id, generation as u64, ended)))
    })
    .await?;
    let Some((scope, generation, ended)) = out else {
        return Err(changed());
    };
    state.jobs.revoke(&scope, generation);
    state.tasks.announce(&ended);
    tracing::info!(generation, "chat runner detached");
    Ok(no_store(StatusCode::OK, current(&state, &who).await?))
}

// ---- folder ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderBody {
    folder: String,
    assignment_revision: String,
}

/// The scope of the caller's Chat, if it has a runner to ask.
async fn scope_of(state: &AppState, who: &Human) -> ApiResult<String> {
    let uid = who.id.clone();
    let chat = db(state, move |db| {
        Ok(crate::scope::chat_scope_of_user_in(&db.lock(), &uid)?)
    })
    .await?;
    match chat {
        Some(c) if c.runner_id.is_some() => Ok(c.scope_id),
        _ => Err(ApiError::conflict("your Chat has no runner attached")
            .with_code("runner_not_configured")),
    }
}

pub async fn post_folder(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<FolderBody>,
) -> ApiResult<Response> {
    let Json(body) = body?;
    let rev = revision(&body.assignment_revision)?;
    let scope = scope_of(&state, &who).await?;
    let (folder, generation) =
        crate::folders::set_folder(&state, &scope, &who.id, &body.folder, rev).await?;
    Ok(no_store(
        StatusCode::OK,
        json!({"folder": folder, "assignment_revision": generation.to_string()}),
    ))
}

pub async fn post_folder_clear(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<crate::folders::ClearFolderBody>,
) -> ApiResult<Response> {
    let Json(body) = body?;
    let rev = revision(&body.assignment_revision)?;
    let scope = scope_of(&state, &who).await?;
    let generation = crate::folders::clear_folder(&state, &scope, &who.id, rev).await?;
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

pub async fn post_browse(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<BrowseBody>,
) -> ApiResult<Response> {
    let Json(body) = body?;
    let scope = scope_of(&state, &who).await?;
    let listing = crate::folders::browse(&state, &scope, &who.id, body.path).await?;
    Ok(no_store(StatusCode::OK, listing))
}
