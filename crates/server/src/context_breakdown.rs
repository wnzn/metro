//! How full a conversation's model context is, for the desktop inspector.
//! Built with the same prompt builder and history window as a run that
//! the caller would start now ([`crate::prompt`], [`crate::compaction`]);
//! nothing calls a model.
//!
//! - `GET /v1/spaces/{sid}/rooms/{rid}/context?agent_id=`: any member who
//!   can read the room (404 otherwise). `agent_id` (default: the Space's
//!   default agent) must be an agent of this Space. Agent instructions are
//!   member-readable, so their size is too.
//! - `GET /v1/chat/context?thread=`: the caller's own Chat or Chat thread.
//!
//! The answer: the caller's resolved model (`connection_id`, `model_id`,
//! or `null` when use-case routing decides per message), its
//! `context_tokens` and `budget_tokens` (context less the default output
//! reserve; both `null` when unknown), `compaction` (the caller's auto
//! setting, its threshold and the budget it uses, which assumes
//! [`crate::compaction::DEFAULT_CONTEXT_TOKENS`] when the size is unknown),
//! `segments` (estimated tokens per label: core, base, agent,
//! space_context, tools (guidance and schemas), summary, history, turn),
//! and `total_tokens`. Estimates are UTF-8 bytes / 4, as compaction counts.

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, ApiResult, db, member_of, room_of};
use crate::auth::Human;
use crate::compaction::{self, Place};
use crate::db::Db;
use crate::prompt::{self, Label, Prompt, Web};
use crate::space_agents::SpaceAgent;
use crate::tools::RunnerTool;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomQuery {
    agent_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatQuery {
    thread: Option<String>,
}

#[derive(Serialize)]
struct Model {
    connection_id: Option<String>,
    model_id: Option<String>,
}

/// The connection and model a run the caller starts now would use, as far
/// as that is known without a model call.
enum Resolved {
    Connection {
        id: String,
        model: Option<String>,
    },
    /// The operator's `METRO_MODEL`.
    Environment(String),
    /// Use-case routing picks per message (a System One call).
    Routed,
    /// No usable model at all.
    None,
}

/// The caller's choice for `agent` in `space` (room runs) or for Chat.
fn resolve(
    state: &AppState,
    conn: &Connection,
    user: &str,
    space: Option<(&str, &str)>,
    settings: &crate::model_routing::RoutingSettings,
) -> anyhow::Result<Resolved> {
    let mut routing = settings.enabled;
    if let Some((sid, agent)) = space {
        let prefs = crate::space_prefs::load_in(conn, sid, user)?;
        if let Some(sel) = prefs
            .agent_models
            .get(agent)
            .or(prefs.default_model.as_ref())
        {
            return Ok(Resolved::Connection {
                id: sel.provider_connection_id.clone(),
                model: sel.model_id.clone(),
            });
        }
        routing &= prefs.routing;
    }
    let mut settings = settings.clone();
    settings.enabled = routing;
    if settings.wants_case_routing() {
        return Ok(Resolved::Routed);
    }
    if let Some(id) = settings.default_chat_id.clone().filter(|_| routing) {
        return Ok(Resolved::Connection { id, model: None });
    }
    let own = crate::providers::store::default_for(conn, user, crate::providers::Capability::Chat)?;
    Ok(match (own, &state.config.model) {
        (Some(row), _) => Resolved::Connection {
            id: row.id,
            model: None,
        },
        (None, Some(config)) => Resolved::Environment(config.model.clone()),
        (None, None) => Resolved::None,
    })
}

/// The model and its known context size.
fn model_and_size(
    conn: &Connection,
    resolved: Resolved,
) -> anyhow::Result<(Option<Model>, Option<u32>)> {
    Ok(match resolved {
        Resolved::Connection { id, model } => {
            let model = match model {
                Some(m) => Some(m),
                None => crate::providers::store::find(conn, &id)?
                    .map(|r| r.model)
                    .filter(|m| !m.is_empty()),
            };
            let size = match &model {
                Some(m) => crate::providers::models::context_tokens(conn, &id, m)?,
                None => None,
            };
            (
                Some(Model {
                    connection_id: Some(id),
                    model_id: model,
                }),
                size,
            )
        }
        Resolved::Environment(model) => (
            Some(Model {
                connection_id: None,
                model_id: Some(model),
            }),
            None,
        ),
        Resolved::Routed | Resolved::None => (None, None),
    })
}

/// Everything known before the web device check.
struct Loaded {
    prompt_input: PromptInput,
    model: Option<Model>,
    context_tokens: Option<u32>,
    prefs: compaction::Prefs,
    summary: Option<u64>,
    history: u64,
}

enum PromptInput {
    Room {
        base: String,
        agent: Box<SpaceAgent>,
        context: String,
        place: prompt::Place,
        paired: bool,
        space_id: String,
    },
    Chat {
        base: String,
        spaces: bool,
        web: bool,
        browser: bool,
        /// What the Chat's runner offers (as a run would see it).
        runner: crate::chat_tools::Access,
    },
}

async fn answer(state: &AppState, user: &str, loaded: Loaded) -> Value {
    let mut p: Prompt = match loaded.prompt_input {
        PromptInput::Room {
            base,
            agent,
            context,
            place,
            paired,
            space_id,
        } => {
            let (search, fetch) = (
                agent.allows(crate::web_tools::WEB_SEARCH),
                agent.allows(crate::web_tools::WEB_FETCH),
            );
            let web = if search || fetch {
                crate::prompt::web_state(
                    crate::web_devices::device_state(state, user).await,
                    search,
                    fetch,
                )
            } else {
                Web::Off
            };
            // As a run would see them: the skill list and MCP servers
            // count in the tools segment.
            let caps = crate::runner_caps::for_run(state, &space_id).await;
            let browser = if agent.allows(crate::browser::BROWSER) {
                crate::browser::state_at_start(state, user, Some(&space_id)).await
            } else {
                crate::browser::Availability::AgentOptOut
            };
            let allowed: Vec<RunnerTool> = RunnerTool::ALL
                .iter()
                .copied()
                .filter(|t| agent.allows(t.runner_name()) && caps.offers(*t))
                .collect();
            // Background tasks and the runner's host, as a run sees them:
            // the note, the host sentence and the four schemas count in the
            // tools segment.
            let (support, platform) = if paired {
                crate::runner_caps::tasks_support(state, &space_id).await
            } else {
                (crate::runner_caps::TasksSupport::NoRunner, None)
            };
            // Project instructions as last read: never a runner call here.
            let project = cached_project(state, &space_id).await;
            prompt::room(prompt::RoomInput {
                base: &base,
                agent: &agent,
                context: &context,
                place,
                runner: if paired {
                    prompt::Runner::Paired(allowed)
                } else {
                    prompt::Runner::Unpaired
                },
                caps: &caps,
                tasks: prompt::Tasks::of(agent.allows(crate::space_agents::TASKS_TOOL), support),
                platform: platform.as_ref(),
                threads: agent.allows(crate::space_agents::THREADS_TOOL),
                web,
                browser,
                pages: crate::pages::agent_tools::allowed(&agent),
                search: agent.allows(crate::agent_search::SPACE_SEARCH),
                reaction: true,
                project: prompt::ProjectPrompt::of(&project),
            })
        }
        PromptInput::Chat {
            base,
            spaces,
            web,
            browser,
            runner,
        } => {
            let browser = if browser {
                crate::browser::state_at_start(state, user, None).await
            } else {
                crate::browser::Availability::ChatOptOut
            };
            let web = if web {
                crate::prompt::web_state(
                    crate::web_devices::device_state(state, user).await,
                    true,
                    true,
                )
            } else {
                Web::Off
            };
            let project = match &runner {
                crate::chat_tools::Access::Ready(offer) => {
                    cached_project(state, &offer.scope).await
                }
                _ => crate::project::Project::default(),
            };
            prompt::chat(prompt::ChatInput {
                base: &base,
                project: prompt::ProjectPrompt::of(&project),
                spaces,
                web,
                browser,
                reaction: true,
                runner: runner.as_prompt(),
                woken_for: None,
            })
        }
    };
    p.finish(
        loaded.summary.is_some(),
        crate::db::now_ms(),
        "000000000000",
    );
    let tokens = |bytes: usize| compaction::tokens(bytes);
    let order = [
        Label::Core,
        Label::Base,
        Label::Agent,
        Label::SpaceContext,
        Label::ProjectInstructions,
        Label::Tools,
        Label::Summary,
    ];
    let mut segments: Vec<Value> = order
        .iter()
        .map(|label| {
            let bytes: usize = p
                .segments()
                .iter()
                .filter(|s| s.label == *label)
                .map(|s| s.text.len() + 2)
                .sum::<usize>()
                + if *label == Label::Tools {
                    p.tool_bytes()
                } else {
                    0
                };
            let mut n = tokens(bytes);
            if *label == Label::Summary {
                n += loaded.summary.unwrap_or(0);
            }
            json!({"label": label, "tokens": n})
        })
        .collect();
    segments.push(json!({"label": "history", "tokens": loaded.history}));
    let turn: usize = p
        .segments()
        .iter()
        .filter(|s| s.label == Label::Turn)
        .map(|s| s.text.len() + 2)
        .sum();
    segments.push(json!({"label": Label::Turn, "tokens": tokens(turn)}));
    let total: u64 = segments.iter().filter_map(|s| s["tokens"].as_u64()).sum();
    let budget = loaded
        .context_tokens
        .map(|c| compaction::budget(Some(c), None));
    json!({
        "model": loaded.model,
        "context_tokens": loaded.context_tokens,
        "budget_tokens": budget,
        "compaction": {
            "auto": loaded.prefs.auto,
            "at_percent": loaded.prefs.at_percent,
            "budget_tokens": compaction::budget(loaded.context_tokens, None),
        },
        "segments": segments,
        "total_tokens": total,
    })
}

/// `GET /v1/spaces/{sid}/rooms/{rid}/context`.
pub async fn room_context(
    State(state): State<AppState>,
    who: Human,
    Path((sid, rid)): Path<(String, String)>,
    query: Result<Query<RoomQuery>, axum::extract::rejection::QueryRejection>,
) -> ApiResult<Json<Value>> {
    let Query(query) = query.map_err(|e| ApiError::bad_request(e.body_text()))?;
    let space = member_of(&state, &sid, &who).await?;
    let room = room_of(&state, &space, &rid).await?;
    let settings = crate::model_routing::preferences(&state, &who.id)
        .await
        .map_err(ApiError::internal)?;
    let (st, user, cap) = (
        state.clone(),
        who.id.clone(),
        state.config.limits.agent_history,
    );
    let loaded = db(&state, move |db| {
        let conn = db.lock();
        let sid = space.id.as_str();
        let agent = match &query.agent_id {
            Some(id) => crate::space_agents::get_in(&conn, sid, id)?,
            None => crate::space_agents::list_in(&conn, sid)?
                .into_iter()
                .find(|a| a.is_default),
        };
        let Some(agent) = agent else {
            return Ok(None);
        };
        let parent = room
            .parent_room_id
            .as_deref()
            .map(|id| Db::room_in(&conn, sid, id))
            .transpose()?
            .flatten();
        let anchor = match (room.anchor_event_id, &parent) {
            (Some(id), Some(parent)) => crate::replies::event_in(&conn, sid, &parent.id, id)?
                .filter(|a| a.kind != crate::db::kind::DELETED),
            _ => None,
        };
        let context = crate::space_context::preamble(
            &conn,
            sid,
            &room,
            parent.as_ref(),
            anchor.as_ref(),
            &agent.id,
        )?;
        let place = if room.is_reply_thread() {
            prompt::Place::ReplyThread
        } else if room.parent_room_id.is_some() {
            prompt::Place::Thread
        } else {
            prompt::Place::Room
        };
        let resolved = resolve(&st, &conn, &user, Some((sid, &agent.id)), &settings)?;
        let (model, context_tokens) = model_and_size(&conn, resolved)?;
        let (summary, history) = compaction::history_estimate(
            &conn,
            &Place::Room {
                space_id: sid.to_owned(),
                room_id: room.id.clone(),
            },
            cap,
        )?;
        Ok(Some(Loaded {
            prompt_input: PromptInput::Room {
                base: crate::admin_settings::base_prompt(&conn, prompt::RunKind::Room)?,
                agent: Box::new(agent),
                context,
                place,
                paired: Db::runner_paired_in(&conn, sid)?,
                space_id: sid.to_owned(),
            },
            model,
            context_tokens,
            prefs: compaction::prefs(&conn, &user)?,
            summary,
            history,
        }))
    })
    .await?
    .ok_or_else(|| ApiError::not_found("no such agent"))?;
    Ok(Json(answer(&state, &who.id, loaded).await))
}

/// `GET /v1/chat/context?thread=`.
pub async fn chat_context(
    State(state): State<AppState>,
    who: Human,
    query: Result<Query<ChatQuery>, axum::extract::rejection::QueryRejection>,
) -> ApiResult<Json<Value>> {
    let Query(query) = query.map_err(|e| ApiError::bad_request(e.body_text()))?;
    let thread = crate::chat_threads::checked(&state, &who, query.thread).await?;
    let settings = crate::model_routing::preferences(&state, &who.id)
        .await
        .map_err(ApiError::internal)?;
    let (st, user, cap) = (
        state.clone(),
        who.id.clone(),
        state.config.limits.agent_history,
    );
    let loaded = db(&state, move |db| {
        let conn = db.lock();
        let resolved = resolve(&st, &conn, &user, None, &settings)?;
        let (model, context_tokens) = model_and_size(&conn, resolved)?;
        let (summary, history) = compaction::history_estimate(
            &conn,
            &Place::Chat {
                user_id: user.clone(),
                thread,
            },
            cap,
        )?;
        Ok(Loaded {
            prompt_input: PromptInput::Chat {
                base: crate::admin_settings::base_prompt(&conn, prompt::RunKind::Chat)?,
                spaces: crate::meta::active(&conn, &user)?,
                web: crate::web_devices::personal_chat_enabled(&conn, &user)?,
                browser: crate::browser::prefs_in(&conn, &user)?.0,
                runner: crate::chat_tools::resolve_in(&conn, &user)?,
            },
            model,
            context_tokens,
            prefs: compaction::prefs(&conn, &user)?,
            summary,
            history,
        })
    })
    .await?;
    Ok(Json(answer(&state, &who.id, loaded).await))
}

/// The scope's project context from the cache only, switches applied:
/// nothing when it isn't cached (the breakdown never asks a runner).
async fn cached_project(state: &AppState, scope: &str) -> crate::project::Project {
    let Some(fetched) = crate::project::cached(state, scope).await else {
        return crate::project::Project::default();
    };
    let s = scope.to_owned();
    match state
        .db
        .call(move |db| Ok(crate::project::toggles_in(&db.lock(), &s)?))
        .await
    {
        Ok(t) => crate::project::combine(&fetched, &t),
        Err(_) => crate::project::Project::default(),
    }
}
