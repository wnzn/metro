//! The one path that posts a person's message into a Space room or thread:
//! `POST /v1/spaces/{sid}/rooms/{rid}/messages`, and Metro posting from the
//! person's Chat (`via: "metro"`). Both get the same checks, the same
//! transactional append and the same agent dispatch.
//!
//! Every check acts as `who` and is made again inside the write
//! transaction: membership, the room, each concrete recipient, the files
//! and the `reply_to` target. Nothing is stored unless all pass, and
//! nothing ever falls back to another room, recipient or connection.

use serde::Serialize;

use crate::AppState;
use crate::api::{
    ApiError, ApiResult, agent_needs_text, check_choice, check_message, db, member_of,
    no_attachment, room_of,
};
use crate::attachments::{self, Append, Place};
use crate::auth::Human;
use crate::db::{Addressed, Author, Event, MessageMeta, Via, actor, kind};
use crate::mentions::{self, AddressedBy as StoredBy, Mention, MentionSpan, ValidatedSpans};
use crate::model_routing::{self as routing, Addressing, AddressingNote, RoutingSettings};
use crate::orchestration::RunInfo;
use crate::replies::{ReplyAgent, ReplyError};
use crate::space_agents::SpaceAgent;

/// A message to post, as `POST .../messages` takes it. Build it with
/// [`Outgoing::new`] and set what applies.
#[derive(Clone, Debug)]
pub struct Outgoing {
    pub text: String,
    /// Ask the Space's agent: the generic `@agent`, or `agent_id`.
    pub invoke_agent: bool,
    pub agent_id: Option<String>,
    /// Explicit recipients; spans index into this list.
    pub mentions: Vec<Mention>,
    /// `false` when the caller resolved addressing itself: `@` text in
    /// `text` then addresses nobody.
    pub infer_text_mentions: bool,
    pub spans: Vec<MentionSpan>,
    /// The model chosen for this turn; never falls back.
    pub provider_connection_id: Option<String>,
    pub model_id: Option<String>,
    pub reasoning_effort: Option<String>,
    /// The sender's own library files of this Space.
    pub asset_ids: Vec<String>,
    /// An event of this thread, or a reply thread's anchor.
    pub reply_to: Option<i64>,
    /// With `reply_to` an agent's reply: ask that agent (the default).
    pub reply_to_agent: bool,
    /// `Some(Via::Metro)` when the person's Chat posts for them.
    pub via: Option<Via>,
    /// Store the message first and make any System One decision (opt-in
    /// classification, the generic agent's pick, use-case routing) and the
    /// runs it starts afterwards, in the background. The sender collects
    /// the sender-only notes with [`crate::decisions`].
    pub defer_decisions: bool,
    /// Items of this Space tagged with `#` ([`crate::refs`]).
    pub refs: Vec<crate::refs::Ref>,
    /// A skill invoked with the message (`/name`, [`crate::project`]): a
    /// request to the generic agent unless the message names an agent.
    pub skill: Option<crate::project::SkillRef>,
}

impl Outgoing {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            invoke_agent: false,
            agent_id: None,
            mentions: Vec::new(),
            infer_text_mentions: true,
            spans: Vec::new(),
            provider_connection_id: None,
            model_id: None,
            reasoning_effort: None,
            asset_ids: Vec::new(),
            reply_to: None,
            reply_to_agent: true,
            via: None,
            defer_decisions: false,
            refs: Vec::new(),
            skill: None,
        }
    }
}

/// A sender-only note on the POST response; never stored, never an event.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum SenderNote {
    Addressing(AddressingNote),
    Reply(ReplyNote),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReplyNote {
    /// The agent whose reply this answers is no longer in the Space, so it
    /// wasn't asked.
    ReplyAgentUnavailable { message: String },
}

/// What [`post_room_message`] did.
#[derive(Debug)]
pub struct Posted {
    pub event: Event,
    pub addressing_note: Option<SenderNote>,
    /// Why use-case routing or the turn's model failed, for the sender.
    pub routing_note: Option<AddressingNote>,
    /// The agent runs the message started.
    pub runs: Vec<RunInfo>,
    /// The decisions and runs were deferred ([`Outgoing::defer_decisions`]):
    /// the notes and runs above are empty, and the sender collects the notes
    /// from `POST .../messages/{eid}/decisions`.
    pub decisions_pending: bool,
    /// The classifier chose an agent for this unaddressed message (it is
    /// never added to the stored recipients).
    pub classified: bool,
}

/// Post `msg` as `who` in room or thread `rid` of Space `sid` and start
/// the agent runs it addresses (see [`crate::agent_dispatch`]). 404 for a
/// Space or room `who` can't see; 400 for a refused message.
pub async fn post_room_message(
    state: &AppState,
    who: &Human,
    sid: &str,
    rid: &str,
    msg: Outgoing,
) -> ApiResult<Posted> {
    let space = member_of(state, sid, who).await?;
    let room = room_of(state, &space, rid).await?;
    // An invoked skill must be enabled here now; otherwise nothing is
    // stored and the sender keeps the draft.
    if let Some(skill) = &msg.skill {
        skill.check()?;
        if msg.via.is_some() {
            return Err(ApiError::bad_request(
                "skills are invoked from the composer",
            ));
        }
        if crate::project::enabled(state, &space.id, skill)
            .await
            .is_err()
        {
            return Err(crate::project::unavailable_error());
        }
    }
    let spans = ValidatedSpans::new(&msg.text, msg.mentions.len(), msg.spans)
        .map_err(ApiError::bad_request)?;
    let text = check_message(state, &who.id, Some(&space.id), &msg.text, &msg.asset_ids).await?;
    let (space_id, room_id, reply_to) = (space.id.clone(), room.id.clone(), msg.reply_to);
    let (member_ids, agents, target) = db(state, move |db| {
        let members: Vec<String> = db
            .list_members(&space_id)?
            .into_iter()
            .map(|m| m.user_id)
            .collect();
        let target = match reply_to {
            Some(id) => Some(crate::replies::reply_target_in(
                &db.lock(),
                &space_id,
                &room_id,
                id,
            )?),
            None => None,
        };
        Ok((members, db.space_agents(&space_id)?, target))
    })
    .await?;
    let target = match target.transpose() {
        Ok(target) => target,
        Err(ReplyError::TopLevel) => return Err(ApiError::bad_request("reply in a thread")),
        Err(ReplyError::NotFound) => {
            return Err(ApiError::bad_request(
                "reply_to must be a message in this thread or the message it replies to",
            ));
        }
    };
    let agent_handles: Vec<(String, String)> = agents
        .iter()
        .map(|a| (a.id.clone(), a.handle.clone()))
        .collect();
    let (mut resolved, spans) = mentions::resolve_with_spans(
        msg.infer_text_mentions.then_some(text.as_str()),
        &msg.mentions,
        msg.invoke_agent,
        msg.agent_id.as_deref(),
        &member_ids,
        &agent_handles,
        spans,
    )
    .map_err(ApiError::bad_request)?;
    let refs = crate::refs::checked(
        state,
        &who.id,
        crate::refs::Scope::Space(space.id.clone()),
        &msg.text,
        &text,
        &msg.refs,
    )
    .await?;
    if let Some(refs) = &refs
        && crate::refs::overlaps(refs, spans.iter().map(|s| (s.start, s.end)))
    {
        return Err(ApiError::bad_request("a tagged item overlaps a mention"));
    }
    // A reply to an agent's reply asks that agent, unless the sender opted
    // out. The agent doesn't read attachments, so a reply needs words.
    let mut reply_note = None;
    let reply_agent = match target.as_ref() {
        Some(t) if msg.reply_to_agent && !text.is_empty() => {
            match crate::replies::reply_agent(t, &agents) {
                ReplyAgent::Agent(a) => Some(a.clone()),
                ReplyAgent::Unavailable => {
                    reply_note = Some(SenderNote::Reply(ReplyNote::ReplyAgentUnavailable {
                        message: reply_unavailable_note(StandIn::Nobody).to_owned(),
                    }));
                    None
                }
                ReplyAgent::None => None,
            }
        }
        _ => None,
    };
    // A skill is a request to an agent: the one the message names (or
    // replies to), else the generic agent, as `@agent` would be. Never
    // people-only, never classified as unaddressed.
    if msg.skill.is_some()
        && reply_agent.is_none()
        && !resolved
            .iter()
            .any(|m| matches!(m, Mention::Agent | Mention::AgentId { .. }))
    {
        resolved.push(Mention::Agent);
    }
    let addressing = match Addressing::of(&resolved) {
        _ if reply_agent.is_some() => Addressing::Agent,
        // The reply was meant for an agent that's gone: nothing else is
        // asked to stand in for it.
        Addressing::Unaddressed if reply_note.is_some() => Addressing::PeopleOnly,
        a => a,
    };
    agent_needs_text(&text, addressing)?;
    // An explicit model for this turn, as a pending decision stores it.
    let choice = msg.provider_connection_id.as_ref().map(|id| {
        serde_json::json!({
            "provider_connection_id": id,
            "model_id": msg.model_id,
            "reasoning_effort": msg.reasoning_effort,
        })
    });
    let chosen = check_choice(
        state,
        who,
        Some(&space.id),
        msg.provider_connection_id,
        msg.model_id,
        msg.reasoning_effort,
        addressing,
    )
    .await?;
    // People-only messages never reach System One or the preferences.
    let (settings, prefs) = if addressing == Addressing::PeopleOnly {
        (
            RoutingSettings::default(),
            crate::space_prefs::SpacePrefs::default(),
        )
    } else {
        (
            routing::preferences(state, &who.id)
                .await
                .map_err(ApiError::internal)?,
            crate::space_prefs::load(state, &space.id, &who.id)
                .await
                .map_err(ApiError::internal)?,
        )
    };
    // The replied-to agent is gone: say truthfully who, if anyone, is
    // asked instead (agents the sender named, or the generic agent through
    // `@agent`, Ask Agent or a skill).
    if reply_note.is_some() {
        let stand_in = if resolved
            .iter()
            .any(|m| matches!(m, Mention::AgentId { .. }))
        {
            StandIn::Named
        } else if resolved.contains(&Mention::Agent) {
            if prefs.classify_unaddressed && settings.classifier_id.is_some() && agents.len() >= 2 {
                StandIn::Selection
            } else {
                StandIn::Default
            }
        } else {
            StandIn::Nobody
        };
        reply_note = Some(SenderNote::Reply(ReplyNote::ReplyAgentUnavailable {
            message: reply_unavailable_note(stand_in).to_owned(),
        }));
    }
    let deferred = msg.defer_decisions
        && needs_system_one(
            addressing, &text, &resolved, &settings, &prefs, &agents, &chosen,
        );
    let plan = if deferred {
        crate::agent_dispatch::Plan::default()
    } else {
        crate::agent_dispatch::plan(
            state,
            &who.id,
            &space.id,
            &room.id,
            &text,
            &resolved,
            addressing,
            &settings,
            &prefs,
            &agents,
            reply_agent.as_ref(),
            None,
        )
        .await
    };
    // The classifier's output is never stored in a message's recipients, in
    // any path: its pick is run activity only. Explicit spans keep their
    // canonical indices.
    let mut addressed = stored(&resolved, reply_agent.as_ref(), msg.via);
    if !msg.infer_text_mentions || !spans.is_empty() {
        addressed.spans = Some(spans);
    }
    let author = who.author();
    let place = Place::Space {
        space_id: space.id.clone(),
        room_id: room.id.clone(),
    };
    let meta = MessageMeta {
        reply_to: msg.reply_to,
        via: msg.via,
        refs,
        skill: msg.skill,
        ..MessageMeta::default()
    };
    let (writer, ids, stored_text) = (author.clone(), msg.asset_ids, text.clone());
    // Durable with the message: a restart makes the decision again.
    let pending = deferred.then(|| crate::decisions::NewPending {
        scope: crate::decisions::Scope::Space,
        user_id: who.id.clone(),
        place: Some((space.id.clone(), room.id.clone())),
        payload: serde_json::json!({
            "resolved": resolved,
            "reply_agent": reply_agent.as_ref().map(|a| a.id.clone()),
            "choice": choice,
        }),
        claimed_by: state.decisions.epoch().to_owned(),
        turn_id: None,
    });
    // Include targets derived from classification, @agent or a reply as
    // well as stored explicit recipients. A refusal reveals no classifier
    // result.
    let mut recipients = resolved.clone();
    recipients.extend(plan.targets.iter().map(|target| Mention::AgentId {
        agent_id: target.agent.id.clone(),
    }));
    // A target whose agent already runs for the sender here gets the
    // message in that run: durable with it, so a restart before delivery
    // starts it as usual, and only once.
    let steered: Vec<String> = plan
        .targets
        .iter()
        .filter(|t| {
            steer_place(&space.id, &room.id, &author, &t.agent.id, &chosen)
                .is_some_and(|p| state.steering.is_open(&p))
        })
        .map(|t| t.agent.id.clone())
        .collect();
    let planned = (!steered.is_empty()).then(|| crate::decisions::NewTargets {
        epoch: state.decisions.epoch().to_owned(),
        space: space.id.clone(),
        room: room.id.clone(),
        user: who.id.clone(),
        targets: plan
            .targets
            .iter()
            .filter(|t| steered.contains(&t.agent.id))
            .map(|t| crate::decisions::PlannedTarget {
                agent_id: t.agent.id.clone(),
                pick: t.pick.clone(),
                addressed_by: t.addressed_by,
            })
            .collect(),
        choice: None,
    });
    let event = match db(state, move |db| {
        attachments::append_message(
            db,
            &place,
            &writer,
            &stored_text,
            &addressed,
            &ids,
            &recipients,
            &meta,
            pending.as_ref(),
            planned.as_ref(),
        )
    })
    .await?
    {
        Append::Posted(event) => *event,
        Append::NoRoom => return Err(ApiError::not_found("no such room")),
        Append::NoRecipient => return Err(ApiError::bad_request("unknown recipient")),
        Append::NoAsset => return Err(no_attachment()),
        Append::StaleRef => return Err(crate::refs::Refused::Stale.error()),
        Append::NoReplyTarget => {
            return Err(ApiError::bad_request(
                "reply_to must be a message in this thread or the message it replies to",
            ));
        }
    };
    if deferred {
        let decided = crate::decisions::Key::new(&who.id, &space.id, &room.id, event.id);
        let finisher = state.decisions.register(decided, event.clone());
        let job = Deferred {
            state: state.clone(),
            user: who.id.clone(),
            space: space.id.clone(),
            room,
            author,
            event: event.clone(),
            resolved,
            addressing,
            settings,
            prefs,
            reply_agent: reply_agent.map(|a| a.id),
            chosen: chosen.map(Box::new),
            choice,
        };
        let watch = crate::decisions::Watch::space(state, &space.id, &job.room.id, event.id)
            .quiet(addressing == Addressing::Unaddressed);
        tokio::spawn(async move {
            let outcome = job.run(watch).await;
            // Nobody may be waiting; the registry keeps it briefly.
            finisher.finish(outcome.into());
        });
        return Ok(Posted {
            event,
            addressing_note: reply_note,
            routing_note: None,
            runs: Vec::new(),
            decisions_pending: true,
            classified: false,
        });
    }
    let started = finish(
        state, &space.id, &room, &author, &event, plan, &steered, chosen, &settings, &prefs,
    )
    .await;
    Ok(Posted {
        event,
        addressing_note: reply_note.or(started.addressing_note),
        routing_note: started.routing_note,
        runs: started.runs,
        decisions_pending: false,
        classified: started.classified,
    })
}

/// Who is asked when the agent a message replies to is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StandIn {
    /// Nobody: no agent was named or mentioned.
    Nobody,
    /// Only the agents the sender named (with or without `@agent`).
    Named,
    /// The generic agent: the Space's default agent.
    Default,
    /// The generic agent, picked by the sender's classification.
    Selection,
}

/// The sender's private notice when the agent they replied to is gone.
fn reply_unavailable_note(stand_in: StandIn) -> &'static str {
    match stand_in {
        StandIn::Nobody => {
            "The agent you replied to is no longer in this Space, so no agent was asked to reply."
        }
        StandIn::Named => {
            "The agent you replied to is no longer in this Space, so it wasn't asked to reply."
        }
        StandIn::Default => {
            "The agent you replied to is no longer in this Space, so the default agent was asked \
             to reply instead."
        }
        StandIn::Selection => {
            "The agent you replied to is no longer in this Space, so Metro's agent selection \
             chose an agent to reply instead."
        }
    }
}

/// Whether a message would wait on a System One call before its runs
/// start: opt-in classification of unaddressed text, the classifier's pick
/// for the generic `@agent`, or use-case routing. People-only messages never.
fn needs_system_one(
    addressing: Addressing,
    text: &str,
    resolved: &[Mention],
    settings: &RoutingSettings,
    prefs: &crate::space_prefs::SpacePrefs,
    agents: &[SpaceAgent],
    chosen: &Option<crate::model_routing::Route>,
) -> bool {
    match addressing {
        Addressing::PeopleOnly => false,
        Addressing::Unaddressed => !text.is_empty() && prefs.classify_unaddressed,
        Addressing::Agent => {
            let picks = resolved.contains(&Mention::Agent)
                && prefs.classify_unaddressed
                && settings.classifier_id.is_some()
                && agents.len() >= 2;
            let routes = chosen.is_none()
                && settings.enabled
                && prefs.routing
                && prefs.default_model.is_none();
            picks || routes
        }
    }
}

/// The sender-only outcome of a message's decisions and runs.
pub(crate) struct Finished {
    pub addressing_note: Option<SenderNote>,
    pub routing_note: Option<AddressingNote>,
    pub runs: Vec<RunInfo>,
    /// The classifier picked an agent for an unaddressed message.
    pub classified: bool,
}

/// Post the plan's room errors, then start its runs answering `event`.
/// The targets in `steered` were stored as planned runs with the message:
/// each goes to its agent's running turn, or starts as planned.
#[allow(clippy::too_many_arguments)]
async fn finish(
    state: &AppState,
    space: &str,
    room: &crate::db::Room,
    author: &Author,
    event: &Event,
    plan: crate::agent_dispatch::Plan,
    steered: &[String],
    chosen: Option<crate::model_routing::Route>,
    settings: &RoutingSettings,
    prefs: &crate::space_prefs::SpacePrefs,
) -> Finished {
    for reason in &plan.errors {
        state
            .append(
                space,
                &room.id,
                kind::ERROR,
                &Author::server(actor::SYSTEM),
                reason,
            )
            .await;
    }
    let classified = plan.classified.is_some()
        || plan
            .targets
            .iter()
            .any(|t| t.addressed_by == crate::model_routing::AddressedBy::Classifier);
    let (planned, targets): (Vec<_>, Vec<_>) = plan
        .targets
        .into_iter()
        .partition(|t| steered.contains(&t.agent.id));
    // Mentioning only people never starts agent work.
    let mut started = crate::agent_dispatch::start_runs(
        state,
        space,
        room,
        author,
        event,
        targets,
        chosen.clone(),
        settings,
        prefs,
    )
    .await;
    if !planned.is_empty() {
        let more = dispatch_planned(
            state, space, room, author, event.id, planned, chosen, settings, prefs,
        )
        .await;
        started.runs.extend(more.runs);
        started.note = started.note.or(more.note);
    }
    Finished {
        addressing_note: plan.addressing_note.map(SenderNote::Addressing),
        routing_note: started.note,
        runs: started.runs,
        classified,
    }
}

/// A message's decisions, made after it was stored.
struct Deferred {
    state: AppState,
    user: String,
    space: String,
    room: crate::db::Room,
    author: Author,
    event: Event,
    resolved: Vec<Mention>,
    addressing: Addressing,
    settings: RoutingSettings,
    prefs: crate::space_prefs::SpacePrefs,
    /// The id of the agent whose reply this message answers.
    reply_agent: Option<String>,
    /// The model chosen for the turn, checked (`None` after a restart:
    /// rechecked from `choice`).
    chosen: Option<Box<crate::model_routing::Route>>,
    choice: Option<serde_json::Value>,
}

/// The live trigger: the message as stored now, `None` once deleted.
async fn live_message(state: &AppState, space: &str, room: &str, id: i64) -> Option<Event> {
    let (s, r) = (space.to_owned(), room.to_owned());
    match state
        .db
        .call(move |db| Ok(crate::replies::event_in(&db.lock(), &s, &r, id)?))
        .await
    {
        Ok(event) => event.filter(|e| e.kind == kind::MESSAGE),
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "reading a pending decision's message");
            None
        }
    }
}

/// The model chosen for a turn, checked again (after a restart).
async fn recheck_choice(
    state: &AppState,
    user: &str,
    name: &str,
    space: &str,
    choice: &serde_json::Value,
) -> Result<Option<crate::model_routing::Route>, String> {
    let who = Human {
        id: user.to_owned(),
        name: name.to_owned(),
    };
    let text = |k: &str| choice.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    check_choice(
        state,
        &who,
        Some(space),
        text("provider_connection_id"),
        text("model_id"),
        text("reasoning_effort"),
        Addressing::Agent,
    )
    .await
    .map_err(|e| e.message().to_owned())
}

impl Deferred {
    /// Make the decision and start its runs. `watch` notes and drops the
    /// work if this ends on an error (or panics) rather than settling it.
    async fn run(self, watch: crate::decisions::Watch) -> Finished {
        let nothing = || Finished {
            addressing_note: None,
            routing_note: None,
            runs: Vec::new(),
            classified: false,
        };
        // A System One call waits for a slot (none is dropped), held only
        // for the decision itself: never while runs are started.
        let slot = match plan_calls_system_one(
            self.addressing,
            &self.event.text,
            &self.resolved,
            &self.settings,
            &self.prefs,
        ) {
            true => Some(self.state.decisions.slot(&self.user).await),
            false => None,
        };
        // The message as it is now, after the wait: one deleted meanwhile
        // goes to no model. And the Space's agents as they are now.
        let Some(event) =
            live_message(&self.state, &self.space, &self.room.id, self.event.id).await
        else {
            crate::decisions::forget(&self.state, crate::decisions::Scope::Space, self.event.id)
                .await;
            watch.done();
            return nothing();
        };
        let space = self.space.clone();
        let agents = match self.state.db.call(move |db| db.space_agents(&space)).await {
            Ok(agents) => agents,
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "loading agents for a deferred decision");
                return nothing();
            }
        };
        let reply_agent = self
            .reply_agent
            .as_ref()
            .and_then(|r| agents.iter().find(|a| a.id == *r).cloned());
        let plan = crate::agent_dispatch::plan(
            &self.state,
            &self.user,
            &self.space,
            &self.room.id,
            &event.text,
            &self.resolved,
            self.addressing,
            &self.settings,
            &self.prefs,
            &agents,
            reply_agent.as_ref(),
            Some(event.id),
        )
        .await;
        let classified = plan.classified.is_some();
        let addressing_note = plan.addressing_note.clone().map(SenderNote::Addressing);
        // The decision is made: its planned runs replace it, durably, with
        // the room errors it posts. Lost claim or deleted message: stop.
        let planned: Vec<_> = plan
            .targets
            .iter()
            .map(|t| crate::decisions::PlannedTarget {
                agent_id: t.agent.id.clone(),
                pick: t.pick.clone(),
                addressed_by: t.addressed_by,
            })
            .collect();
        let (epoch, sid, rid, user, eid, choice, errors) = (
            self.state.decisions.epoch().to_owned(),
            self.space.clone(),
            self.room.id.clone(),
            self.user.clone(),
            event.id,
            self.choice.clone(),
            plan.errors.clone(),
        );
        let persisted = self
            .state
            .db
            .call(move |db| {
                crate::decisions::plan_in(
                    db,
                    &epoch,
                    &sid,
                    &rid,
                    &user,
                    eid,
                    &planned,
                    choice.as_ref(),
                    &errors,
                )
            })
            .await;
        drop(slot);
        match persisted {
            Ok(true) => {}
            // Another process holds it, or the message is gone.
            Ok(false) => {
                watch.done();
                return nothing();
            }
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "storing a decision's runs");
                return nothing();
            }
        }
        let chosen = self.chosen.map(|r| *r);
        let started = dispatch_planned(
            &self.state,
            &self.space,
            &self.room,
            &self.author,
            event.id,
            plan.targets,
            chosen,
            &self.settings,
            &self.prefs,
        )
        .await;
        watch.done();
        Finished {
            addressing_note,
            routing_note: started.note,
            runs: started.runs,
            classified,
        }
    }
}

/// Start each planned run of message `event_id` in order. Before each one
/// (its use-case routing is a System One call) the message is read again:
/// once it's deleted, the rest are dropped. Each run is claimed, registered
/// and marked `started` in one transaction ([`crate::agent::start_room_run_claimed`]);
/// a run that can't start says why in the room and is dropped.
#[allow(clippy::too_many_arguments)]
async fn dispatch_planned(
    state: &AppState,
    space: &str,
    room: &crate::db::Room,
    author: &Author,
    event_id: i64,
    targets: Vec<crate::agent_dispatch::Target>,
    chosen: Option<crate::model_routing::Route>,
    settings: &RoutingSettings,
    prefs: &crate::space_prefs::SpacePrefs,
) -> crate::agent_dispatch::Started {
    let mut started = crate::agent_dispatch::Started::default();
    for t in targets {
        let Some(event) = live_message(state, space, &room.id, event_id).await else {
            crate::decisions::forget(state, crate::decisions::Scope::Space, event_id).await;
            break;
        };
        // As in `finish`; the planned run stays stored until it is taken
        // (claimed with the `steered` marker) or started.
        if let Some(taken) = steer(state, space, &room.id, author, event_id, &t, &chosen, true) {
            let (state, space, room, author, settings, prefs) = (
                state.clone(),
                space.to_owned(),
                room.clone(),
                author.clone(),
                settings.clone(),
                prefs.clone(),
            );
            tokio::spawn(async move {
                if taken.await.is_ok() {
                    return;
                }
                match live_message(&state, &space, &room.id, event_id).await {
                    Some(event) => {
                        let mut started = crate::agent_dispatch::Started::default();
                        start_planned(
                            &state,
                            &space,
                            &room,
                            &author,
                            &event,
                            t,
                            None,
                            &settings,
                            &prefs,
                            &mut started,
                        )
                        .await;
                    }
                    None => {
                        crate::decisions::forget(&state, crate::decisions::Scope::Space, event_id)
                            .await
                    }
                }
            });
            continue;
        }
        start_planned(
            state,
            space,
            room,
            author,
            &event,
            t,
            chosen.clone(),
            settings,
            prefs,
            &mut started,
        )
        .await;
    }
    started
}

/// Offer `event_id` to the run of `t`'s agent that `author` has running in
/// `room_id` ([`crate::steering`]). Never for a message with an explicit
/// model for the turn: that one starts its own run.
#[allow(clippy::too_many_arguments)]
fn steer(
    state: &AppState,
    space: &str,
    room_id: &str,
    author: &Author,
    event_id: i64,
    t: &crate::agent_dispatch::Target,
    chosen: &Option<crate::model_routing::Route>,
    planned: bool,
) -> Option<tokio::sync::oneshot::Receiver<()>> {
    let place = steer_place(space, room_id, author, &t.agent.id, chosen)?;
    state.steering.offer(&place, event_id, planned, None)
}

/// Where `author`'s message for `agent` would steer; `None` for a message
/// with an explicit model for the turn.
fn steer_place(
    space: &str,
    room_id: &str,
    author: &Author,
    agent: &str,
    chosen: &Option<crate::model_routing::Route>,
) -> Option<crate::steering::Place> {
    if chosen.is_some() {
        return None;
    }
    Some(crate::steering::Place::Room {
        space: space.to_owned(),
        room: room_id.to_owned(),
        agent: agent.to_owned(),
        user: author.id.clone()?,
    })
}

/// Start one planned run of `event` ([`dispatch_planned`]).
#[allow(clippy::too_many_arguments)]
async fn start_planned(
    state: &AppState,
    space: &str,
    room: &crate::db::Room,
    author: &Author,
    event: &Event,
    t: crate::agent_dispatch::Target,
    chosen: Option<crate::model_routing::Route>,
    settings: &RoutingSettings,
    prefs: &crate::space_prefs::SpacePrefs,
    started: &mut crate::agent_dispatch::Started,
) {
    let (user, event_id) = (author.id.clone().unwrap_or_default(), event.id);
    {
        let route = match &chosen {
            Some(route) => route.clone(),
            None => {
                // Only use-case routing calls System One; only it waits.
                let _slot = match routing_calls_system_one(settings, prefs, &t.agent.id) {
                    true => Some(state.decisions.slot(&user).await),
                    false => None,
                };
                crate::space_prefs::route_for(
                    state,
                    &user,
                    space,
                    prefs,
                    settings,
                    &t.agent.id,
                    &event.text,
                    t.addressed_by,
                )
                .await
            }
        };
        match crate::agent::start_room_run_claimed(
            state, space, room, author, event, route, &t.agent, t.pick, true,
        )
        .await
        {
            Ok(run) => started.runs.push(run),
            Err(refusal) => {
                crate::decisions::forget_target(state, event_id, &t.agent.id).await;
                if refusal.shown.is_empty() {
                    return;
                }
                state
                    .append(
                        space,
                        &room.id,
                        kind::ERROR,
                        &Author::server(actor::SYSTEM),
                        &refusal.shown,
                    )
                    .await;
                started.failures.push(refusal.private().to_owned());
                if started.note.is_none() {
                    started.note = refusal.note;
                }
            }
        }
    }
}

/// Whether [`crate::agent_dispatch::plan`] asks System One for this message:
/// opt-in classification of unaddressed text, or the classifier's pick for
/// the generic `@agent`.
fn plan_calls_system_one(
    addressing: Addressing,
    text: &str,
    resolved: &[Mention],
    settings: &RoutingSettings,
    prefs: &crate::space_prefs::SpacePrefs,
) -> bool {
    let classifies = crate::agent_dispatch::classifies(prefs, settings);
    match addressing {
        Addressing::Unaddressed => !text.is_empty() && classifies,
        Addressing::Agent => classifies && resolved.contains(&Mention::Agent),
        Addressing::PeopleOnly => false,
    }
}

/// Whether [`crate::space_prefs::route_for`] asks System One for agent
/// `agent_id`: use-case routing on, with no model set for the agent or the
/// Space.
fn routing_calls_system_one(
    settings: &RoutingSettings,
    prefs: &crate::space_prefs::SpacePrefs,
    agent_id: &str,
) -> bool {
    !prefs.agent_models.contains_key(agent_id)
        && prefs.default_model.is_none()
        && prefs.routing
        && settings.wants_case_routing()
}

/// The sender's current settings for a Space, for work resumed at startup.
async fn current_settings(
    state: &AppState,
    user: &str,
    space: &str,
) -> Option<(RoutingSettings, crate::space_prefs::SpacePrefs)> {
    match (
        routing::preferences(state, user).await,
        crate::space_prefs::load(state, space, user).await,
    ) {
        (Ok(s), Ok(p)) => Some((s, p)),
        _ => {
            tracing::error!("loading settings for pending work");
            None
        }
    }
}

/// The room of a pending Space message and the message, if both remain.
async fn pending_place(
    state: &AppState,
    space: &str,
    room: &str,
    event_id: i64,
) -> Option<(crate::db::Room, Event)> {
    let (sid, rid) = (space.to_owned(), room.to_owned());
    let found = state
        .db
        .call(move |db| {
            let conn = db.lock();
            let room = crate::db::Db::room_in(&conn, &sid, &rid)?;
            let event = crate::replies::event_in(&conn, &sid, &rid, event_id)?;
            Ok(room.zip(event))
        })
        .await;
    match found {
        Ok(Some((room, event))) if event.kind == kind::MESSAGE => Some((room, event)),
        Ok(_) => None,
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "resuming pending work");
            None
        }
    }
}

/// The model chosen for resumed work, checked again.
async fn resumed_choice(
    state: &AppState,
    user: &str,
    space: &str,
    event: &Event,
    choice: Option<&serde_json::Value>,
) -> Result<Option<crate::model_routing::Route>, ()> {
    let Some(choice) = choice.filter(|c| !c.is_null()) else {
        return Ok(None);
    };
    // Why it can't be used is for its sender alone, and nothing private
    // reaches them after a restart: the room gets a generic note.
    recheck_choice(state, user, &event.actor, space, choice)
        .await
        .map_err(|why| tracing::info!(%why, "a resumed turn's chosen model can't be used"))
}

/// Make a Space message's decision left pending at shutdown
/// ([`crate::decisions::resume`]) with the sender's current settings.
pub(crate) async fn resume_space(state: AppState, row: crate::decisions::Stored) {
    use crate::decisions::{Scope, forget};
    let (Some(space), Some(room)) = (row.space_id.clone(), row.room_id.clone()) else {
        return forget(&state, Scope::Space, row.event_id).await;
    };
    let Some((room, event)) = pending_place(&state, &space, &room, row.event_id).await else {
        return forget(&state, Scope::Space, row.event_id).await;
    };
    // From here every early return drops the work and says so in the room.
    let mut watch = crate::decisions::Watch::space(&state, &space, &room.id, row.event_id)
        .quiet(crate::decisions::unaddressed(&row.payload));
    let resolved: Vec<Mention> =
        serde_json::from_value(row.payload["resolved"].clone()).unwrap_or_default();
    let reply_agent = row.payload["reply_agent"].as_str().map(str::to_owned);
    let addressing = if reply_agent.is_some() {
        Addressing::Agent
    } else {
        Addressing::of(&resolved)
    };
    let Some((settings, prefs)) = current_settings(&state, &row.user_id, &space).await else {
        return;
    };
    let choice = row.payload.get("choice").filter(|c| !c.is_null()).cloned();
    let Ok(chosen) = resumed_choice(&state, &row.user_id, &space, &event, choice.as_ref()).await
    else {
        watch.note = crate::decisions::RESTART_NOTE;
        return;
    };
    let author = Author {
        id: Some(row.user_id.clone()),
        name: event.actor.clone(),
    };
    let job = Deferred {
        state: state.clone(),
        user: row.user_id,
        space,
        room,
        author,
        event,
        resolved,
        addressing,
        settings,
        prefs,
        reply_agent,
        chosen: chosen.map(Box::new),
        choice,
    };
    // Its sender's notes went with the old process: nobody collects them.
    let _ = job.run(watch).await;
}

/// Start the runs a decision planned before a restart, in their order.
pub(crate) async fn resume_targets(state: AppState, planned: crate::decisions::StoredTargets) {
    use crate::decisions::{Scope, forget};
    let eid = planned.event_id;
    let Some((room, event)) = pending_place(&state, &planned.space_id, &planned.room_id, eid).await
    else {
        return forget(&state, Scope::Space, eid).await;
    };
    // Runs only the classifier chose (an unaddressed message) drop quietly.
    let quiet = planned
        .targets
        .iter()
        .all(|t| t.addressed_by == crate::model_routing::AddressedBy::Classifier);
    let mut watch =
        crate::decisions::Watch::space(&state, &planned.space_id, &room.id, eid).quiet(quiet);
    let Some((settings, prefs)) =
        current_settings(&state, &planned.user_id, &planned.space_id).await
    else {
        return;
    };
    let Ok(chosen) = resumed_choice(
        &state,
        &planned.user_id,
        &planned.space_id,
        &event,
        planned.choice.as_ref(),
    )
    .await
    else {
        watch.note = crate::decisions::RESTART_NOTE;
        return;
    };
    let space = planned.space_id.clone();
    let agents = match state.db.call(move |db| db.space_agents(&space)).await {
        Ok(agents) => agents,
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "loading agents for planned runs");
            return;
        }
    };
    let mut targets = Vec::new();
    for t in planned.targets {
        match agents.iter().find(|a| a.id == t.agent_id) {
            Some(agent) => targets.push(crate::agent_dispatch::Target {
                agent: agent.clone(),
                pick: t.pick,
                addressed_by: t.addressed_by,
            }),
            // Deleted since: it isn't replaced.
            None => crate::decisions::forget_target(&state, eid, &t.agent_id).await,
        }
    }
    let author = Author {
        id: Some(planned.user_id.clone()),
        name: event.actor.clone(),
    };
    dispatch_planned(
        &state,
        &planned.space_id,
        &room,
        &author,
        eid,
        targets,
        chosen,
        &settings,
        &prefs,
    )
    .await;
    watch.done();
}

/// The stored recipients: `resolved`, then the replied agent unless it was
/// named too. Agents Metro addressed and the replied agent say so.
fn stored(resolved: &[Mention], reply: Option<&SpaceAgent>, via: Option<Via>) -> Addressed {
    let mut all = resolved.to_vec();
    let mut tagged: Vec<(&str, StoredBy)> = Vec::new();
    if via == Some(Via::Metro) {
        for m in resolved {
            if let Mention::AgentId { agent_id } = m {
                tagged.push((agent_id, StoredBy::Metro));
            }
        }
    }
    if let Some(agent) = reply {
        let named = resolved
            .iter()
            .any(|m| matches!(m, Mention::AgentId { agent_id } if *agent_id == agent.id));
        if !named {
            all.push(Mention::AgentId {
                agent_id: agent.id.clone(),
            });
            tagged.push((&agent.id, StoredBy::Reply));
        }
    }
    Addressed {
        mentions: mentions::stored(&all, &tagged),
        audience: mentions::audience(&all).to_owned(),
        spans: None,
    }
}

#[cfg(test)]
mod reply_unavailable_note_tests {
    use super::{StandIn, reply_unavailable_note};

    #[test]
    fn a_gone_reply_agent_note_says_who_was_asked_instead() {
        let gone = "The agent you replied to is no longer in this Space, so ";
        for (stand_in, rest) in [
            (StandIn::Nobody, "no agent was asked to reply."),
            (StandIn::Named, "it wasn't asked to reply."),
            (
                StandIn::Default,
                "the default agent was asked to reply instead.",
            ),
            (
                StandIn::Selection,
                "Metro's agent selection chose an agent to reply instead.",
            ),
        ] {
            assert_eq!(reply_unavailable_note(stand_in), format!("{gone}{rest}"));
        }
    }
}
