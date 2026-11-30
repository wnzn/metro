//! Metro in Chat: the personal Chat agent as the person's meta-agent over
//! their Spaces.
//!
//! - **As the person, never more.** Every tool acts as the Chat's owner and
//!   checks the live [`grant::Grant`] (switch on, notice shown, member now,
//!   not excluded) on the connection that does the read or write.
//! - **Data, not instructions.** Space content reaches the model only inside
//!   a `<space-data id=…>` block with a random id. Posting, delegating,
//!   cancelling, retrying, scheduling and proposing pages are the person's
//!   requests only; a post may go only to a Space the person named in their
//!   own words ([`send`]).
//! - **Visible.** Every call leaves `tool_call` / `tool_result` / `error`
//!   events in the person's Chat with a [`MetaNote`] (tool, Space names,
//!   count; never content). A post leaves a `space_post` event there with
//!   the exact text sent ([`SpacePost`]).
//! - **Bounded.** Per-turn [`budget`] limits, and each result fits
//!   `max_tool_output_to_model`.
//!
//! HTTP: `GET|PUT /v1/chat/spaces-access` ([`prefs`]),
//! `POST /v1/chat/turns/{id}/stop` (stop the person's own Chat turn).

pub mod budget;
pub mod grant;
pub mod prefs;
mod reads;
mod runs;
mod send;
#[cfg(test)]
mod tests;
mod tools;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::AppState;
use crate::api::{ApiError, ApiResult, empty_object};
use crate::auth::Human;
use crate::db::Activity;

pub(crate) use tools::definitions as tool_definitions;
pub use tools::tools;

/// What a meta tool's Chat events carry in `activity.meta`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetaNote {
    /// The tool's name, e.g. `space_read`.
    pub tool: String,
    /// Names of the Spaces it touched, as they were then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spaces: Vec<String>,
    /// How many items it returned, when it returns a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
}

/// Where Metro posted a person's message, on their Chat's `space_post`
/// event. Names are snapshots from when it was sent.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpacePost {
    pub space_id: String,
    pub space_name: String,
    pub room_id: String,
    pub room_name: String,
    /// Set when the destination is a thread: the thread's name for an
    /// agent's thread, `Thread` for a reply thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_name: Option<String>,
    /// The top-level room of a thread destination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_room_id: Option<String>,
    pub event_id: i64,
    pub agent: PostedAgent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PostedAgent {
    pub id: String,
    pub handle: String,
    pub name: String,
}

/// Everything one Chat turn's meta tools are bound to.
#[derive(Clone)]
pub struct Ctx {
    pub state: AppState,
    pub user: String,
    /// The Chat thread this turn answers in (`None`: the main Chat).
    pub thread: Option<String>,
    /// The person's display name as on their latest message: the author
    /// name of what Metro posts for them.
    pub name: String,
    pub turn: Activity,
    pub budget: budget::Budget,
    /// What the person wrote: this turn's message and their previous few
    /// Chat messages. The only text that may name a post's destination.
    pub own_text: Arc<OwnWords>,
    /// When the person's previous Chat message was stored (epoch ms).
    pub previous_message_at: Option<i64>,
    /// When this turn's own `agent_timeout` ends: a delegated wait leaves
    /// the turn time to answer.
    pub deadline: tokio::time::Instant,
}

/// How many of the person's earlier Chat messages count as their words.
pub const OWN_MESSAGES: usize = 5;

#[derive(Default)]
pub struct OwnWords {
    text: Vec<String>,
    spaces: HashSet<String>,
}

impl OwnWords {
    fn add(&mut self, event: &crate::db::Event) {
        let refs = event.meta.refs.as_deref().unwrap_or_default();
        let Ok(refs) = crate::refs::normalize(&event.text, refs.to_vec()) else {
            return;
        };
        let text = event.text.trim();
        let mut at = 0;
        for r in refs {
            // Separate fragments: matching must not span a chip.
            self.text.push(text[at..r.start].to_owned());
            if r.kind == crate::refs::Kind::Space {
                self.spaces.insert(r.id);
            }
            at = r.end;
        }
        self.text.push(text[at..].to_owned());
    }
}

impl Ctx {
    /// A context for `user`'s Chat turn answering `trigger`, with
    /// `earlier` the Chat history before it (oldest first).
    pub fn new(
        state: &AppState,
        user: &str,
        thread: Option<&str>,
        turn: &Activity,
        trigger: &crate::db::Event,
        earlier: &[crate::db::Event],
    ) -> Self {
        let mine = |e: &&crate::db::Event| {
            e.kind == crate::db::kind::MESSAGE && e.actor_id.as_deref() == Some(user)
        };
        let previous: Vec<&crate::db::Event> = earlier.iter().rev().filter(mine).collect();
        let mut own = OwnWords::default();
        if mine(&trigger) {
            own.add(trigger);
        }
        for event in previous.iter().take(OWN_MESSAGES) {
            own.add(event);
        }
        Self {
            state: state.clone(),
            user: user.to_owned(),
            thread: thread.map(str::to_owned),
            name: trigger.actor.clone(),
            turn: turn.clone(),
            budget: budget::Budget::default(),
            own_text: Arc::new(own),
            previous_message_at: previous.first().and_then(|e| e.created_at),
            deadline: tokio::time::Instant::now() + state.config.limits.agent_timeout,
        }
    }
}

/// Whether `user`'s Chat may offer the Space tools now.
pub fn active(conn: &rusqlite::Connection, user: &str) -> rusqlite::Result<bool> {
    Ok(prefs::switch_in(conn, user)?.active())
}

/// `body` (JSON) as delimited, untrusted Space data: angle brackets are
/// escaped so no delimiter can be forged inside it.
pub(crate) fn untrusted(body: &str) -> String {
    let id = uuid::Uuid::new_v4().simple();
    let body = body.replace('<', "\\u003c").replace('>', "\\u003e");
    format!("<space-data id=\"{id}\">\n{body}\n</space-data id=\"{id}\">")
}

// ---- Chat turns ----

/// Running personal Chat turns, so their owner can stop them. Stopping a
/// turn never stops a Space run it delegated to.
#[derive(Default)]
pub struct ChatTurns(Mutex<HashMap<String, Registered>>);

/// A registered turn: its owner, its thread (`None`: the main Chat) and
/// its Stop signal.
struct Registered {
    owner: String,
    thread: Option<String>,
    stop: watch::Sender<bool>,
}

/// Unregisters its turn when dropped.
pub struct TurnGuard(Arc<ChatTurns>, String);

impl Drop for TurnGuard {
    fn drop(&mut self) {
        self.0.lock().remove(&self.1);
    }
}

impl ChatTurns {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Registered>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Register `user`'s turn `turn` in `thread` of their Chat; the
    /// receiver turns `true` on stop.
    pub fn register(
        self: &Arc<Self>,
        turn: &str,
        user: &str,
        thread: Option<&str>,
    ) -> (watch::Receiver<bool>, TurnGuard) {
        let (tx, rx) = watch::channel(false);
        self.lock().insert(
            turn.to_owned(),
            Registered {
                owner: user.to_owned(),
                thread: thread.map(str::to_owned),
                stop: tx,
            },
        );
        (rx, TurnGuard(self.clone(), turn.to_owned()))
    }

    /// The ids of `user`'s registered Chat turns (running, or waiting to
    /// start), in no particular order.
    pub fn turns_of(&self, user: &str) -> Vec<String> {
        self.lock()
            .iter()
            .filter(|(_, r)| r.owner == user)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Whether `user` has a Chat turn running in `thread` (`None`: the
    /// main Chat).
    pub fn running_for(&self, user: &str, thread: Option<&str>) -> bool {
        self.lock()
            .values()
            .any(|r| r.owner == user && r.thread.as_deref() == thread)
    }

    /// Stop `user`'s running turn `turn`. `false` for anyone else's or one
    /// that isn't running.
    pub fn stop(&self, turn: &str, user: &str) -> bool {
        match self.lock().get(turn) {
            Some(r) if r.owner == user => {
                r.stop.send_replace(true);
                true
            }
            _ => false,
        }
    }

    /// Stop every turn of `user` in their Chat thread `thread`.
    pub fn stop_thread(&self, user: &str, thread: &str) {
        for r in self.lock().values() {
            if r.owner == user && r.thread.as_deref() == Some(thread) {
                r.stop.send_replace(true);
            }
        }
    }
}

async fn stop_turn(
    State(state): State<AppState>,
    who: Human,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    empty_object(&body)?;
    // A turn that hasn't started yet: the Stop is saved with its pending
    // decision before it's acknowledged, so a restart doesn't start it.
    let (user, turn) = (who.id.clone(), id.clone());
    let saved = crate::api::db(&state, move |db| {
        crate::decisions::cancel_turn(db, &user, &turn)
    })
    .await?;
    let live = state.chat_runs.stop(&id, &who.id);
    if saved || live {
        Ok(Json(json!({"turn_id": id, "status": "cancelled"})))
    } else {
        Err(ApiError::not_found("no such running Chat turn"))
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/chat/spaces-access",
            get(prefs::get_access).put(prefs::put_access),
        )
        .route("/v1/chat/turns/{id}/stop", post(stop_turn))
}
