//! Task ends are durable until a run starts or takes them. A process only
//! settles its own claims; a successor takes over unfinished claims at startup.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use rig_agent::agent::{DispatchAction, DispatchEvent};
use rig_agent::prelude::*;
use rig_core::effect::EffectKind;
use rig_core::message::Message;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use tokio::sync::Notify;

use crate::AppState;
use crate::db::{Activity, Addressed, Author, Db, Event, Room, actor, kind};
use crate::tasks::{Refusal, TaskEnded, Wake};

pub(crate) fn init(conn: &Connection, epoch: &str) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending_wakes (
             task_id       TEXT PRIMARY KEY NOT NULL REFERENCES runner_tasks(id) ON DELETE CASCADE,
             space_id      TEXT NOT NULL,
             room_id       TEXT NOT NULL,
             event_id      INTEGER NOT NULL REFERENCES space_events(id) ON DELETE CASCADE,
             user_id       TEXT NOT NULL,
             agent_id      TEXT NOT NULL,
             origin_run_id TEXT NOT NULL,
             claimed_by    TEXT,
             created_at    INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS pending_wakes_group ON pending_wakes
             (claimed_by, space_id, room_id, agent_id, user_id, event_id);
         CREATE INDEX IF NOT EXISTS pending_wakes_order ON pending_wakes
             (claimed_by, created_at, event_id);
         -- Unlike metro_meta, a preceding server opening the same database
         -- keeps its own epoch during socket handover.
         CREATE TEMP TABLE wake_epoch (epoch TEXT NOT NULL);",
    )?;
    conn.execute("INSERT INTO temp.wake_epoch VALUES (?1)", [epoch])?;
    Ok(())
}

/// A Chat task's wake ([`crate::chat_task_wakes`]).
pub(crate) fn insert_chat_in(conn: &Connection, end: &TaskEnded) -> anyhow::Result<()> {
    crate::chat_task_wakes::insert_in(conn, end)
}

pub(crate) fn insert_in(conn: &Connection, end: &TaskEnded) -> anyhow::Result<()> {
    let Some(event) = end.event_id else {
        return Ok(());
    };
    conn.execute(
        "INSERT INTO pending_wakes (task_id, space_id, room_id, event_id, user_id,
             agent_id, origin_run_id, claimed_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, (SELECT epoch FROM temp.wake_epoch), ?8)",
        params![
            end.task_id,
            end.space_id,
            end.room_id,
            event,
            end.started_by,
            end.agent_id,
            end.run_id,
            end.created_at
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Group {
    space: String,
    room: String,
    agent: String,
    user: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Pending {
    group: Group,
    task: String,
    event: i64,
    origin: String,
}

const FIELDS: &str = "space_id, room_id, agent_id, user_id, task_id, event_id, origin_run_id";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Pending> {
    Ok(Pending {
        group: Group {
            space: r.get(0)?,
            room: r.get(1)?,
            agent: r.get(2)?,
            user: r.get(3)?,
        },
        task: r.get(4)?,
        event: r.get(5)?,
        origin: r.get(6)?,
    })
}

fn owned(conn: &Connection, epoch: &str, p: &Pending) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pending_wakes WHERE task_id = ?1 AND claimed_by = ?2)",
        params![p.task, epoch],
        |r| r.get(0),
    )
}

fn consume(conn: &Connection, epoch: &str, task: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute(
        "DELETE FROM pending_wakes WHERE task_id = ?1 AND claimed_by = ?2",
        params![task, epoch],
    )? == 1)
}

fn task_event(
    conn: &Connection,
    space: &str,
    room: &str,
    id: i64,
) -> rusqlite::Result<Option<Event>> {
    Ok(crate::replies::event_in(conn, space, room, id)?.filter(|e| e.kind == kind::TASK_ENDED))
}

/// Select the batch at acceptance, not before routing. Rows already headed
/// to an open inbox take that path instead. The immediate transaction means
/// consumption of the whole batch either commits with `started` or rolls back.
pub(crate) fn take_batch_in(
    conn: &Connection,
    epoch: &str,
    seed: &Pending,
    notices: &Notices,
) -> anyhow::Result<Vec<(String, Event)>> {
    let mut out = Vec::new();
    for p in batch_in(conn, epoch, seed, notices)? {
        let event = task_event(conn, &p.group.space, &p.group.room, p.event)?
            .ok_or_else(|| anyhow::anyhow!("pending wake has no task end"))?;
        anyhow::ensure!(
            consume(conn, epoch, &p.task)?,
            "wake claim changed during acceptance"
        );
        out.push((p.task, event));
    }
    Ok(out)
}

fn batch_in(
    conn: &Connection,
    epoch: &str,
    seed: &Pending,
    notices: &Notices,
) -> rusqlite::Result<Vec<Pending>> {
    if !owned(conn, epoch, seed)? || notices.offer_wake(seed) {
        return Ok(Vec::new());
    }
    let g = &seed.group;
    let mut stmt = conn.prepare(&format!(
        "SELECT {FIELDS} FROM pending_wakes
         WHERE claimed_by = ?1 AND space_id = ?2 AND room_id = ?3 AND agent_id = ?4 AND user_id = ?5
         ORDER BY event_id"
    ))?;
    let entries = stmt
        .query_map(params![epoch, g.space, g.room, g.agent, g.user], row)?
        .collect::<Result<Vec<_>, _>>()?;
    let eligible = entries
        .into_iter()
        .filter(|p| !notices.offer_wake(p))
        .collect::<Vec<_>>();
    if eligible
        .first()
        .is_some_and(|first| first.task != seed.task)
    {
        // An earlier offer was handed back while the seed was routing.
        // Re-route with that earliest end instead of changing the trigger.
        notices.changed.notify_one();
        return Ok(Vec::new());
    }
    Ok(eligible)
}

fn note_in(conn: &Connection, p: &Pending, why: &Refusal) -> anyhow::Result<()> {
    let Some(task) = crate::tasks::get_in(conn, &p.task)? else {
        return Ok(());
    };
    let g = &p.group;
    // The ending event can still name the original agent after its deletion.
    let badge = task_event(conn, &g.space, &g.room, p.event)?
        .and_then(|e| serde_json::from_str::<serde_json::Value>(&e.text).ok());
    let handle = badge.as_ref().and_then(|v| v["agent"]["handle"].as_str());
    let note = crate::tasks::refusal_note(&task.title(), handle, why);
    Db::append_event_in(
        conn,
        &g.space,
        &g.room,
        kind::ERROR,
        &Author::server(actor::SYSTEM),
        &note,
        &Addressed::room(),
        None,
    )?;
    Ok(())
}

fn recover_in(conn: &mut Connection, epoch: &str, now: i64) -> anyhow::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // UPDATE … RETURNING materializes all claims before any can dispatch.
    let stale = {
        let mut stmt = tx.prepare(&format!(
            "UPDATE pending_wakes SET claimed_by = ?1 RETURNING {FIELDS}, created_at"
        ))?;
        let cutoff = now - crate::decisions::STALE_AFTER.as_millis() as i64;
        let mut stale = Vec::new();
        let mut rows = stmt.query([epoch])?;
        while let Some(r) = rows.next()? {
            if r.get::<_, i64>(7)? < cutoff {
                stale.push(row(r)?);
            }
        }
        stale
    };
    for p in stale {
        if consume(&tx, epoch, &p.task)? {
            note_in(&tx, &p, &Refusal::Restarted)?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Before accepting requests, take ownership of pending work and enqueue it
/// for the same dispatcher that handles subsequent ends and sweep retries.
pub async fn resume(state: AppState) -> anyhow::Result<()> {
    let epoch = state.decisions.epoch().to_owned();
    state
        .db
        .call(move |db| {
            let now = crate::db::now_ms();
            recover_in(&mut db.lock(), &epoch, now)?;
            crate::chat_task_wakes::recover_in(&mut db.lock(), &epoch, now)
        })
        .await?;
    state.tasks.ended().notify_one();
    tokio::spawn(async move {
        loop {
            state.tasks.ended().notified().await;
            if state.decisions.shutting_down() {
                break;
            }
            if let Err(error) = drain(&state).await {
                tracing::error!(%error, "draining background task wakes");
            }
            if let Err(error) = crate::chat_task_wakes::drain(&state).await {
                tracing::error!(%error, "draining Chat task wakes");
            }
        }
    });
    Ok(())
}

async fn drain(state: &AppState) -> anyhow::Result<()> {
    let epoch = state.decisions.epoch().to_owned();
    let entries = state
        .db
        .call(move |db| {
            let conn = db.lock();
            let mut stmt = conn.prepare(&format!(
            "SELECT {FIELDS} FROM pending_wakes WHERE claimed_by = ?1 ORDER BY created_at, event_id"
        ))?;
            Ok(stmt
                .query_map([epoch], row)?
                .collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    // Do all live offers first: don't make them wait for use-case routing.
    let mut groups: HashMap<Group, usize> = HashMap::new();
    let mut next: Vec<Pending> = Vec::new();
    for p in entries
        .into_iter()
        .filter(|p| !state.tasks.notices.offer_wake(p))
    {
        // Dispatch groups in creation-time order, but choose the earliest
        // event within each group even if the wall clock moved backwards.
        let at = *groups.entry(p.group.clone()).or_insert(next.len());
        if at == next.len() {
            next.push(p);
        } else if p.event < next[at].event {
            next[at] = p;
        }
    }
    for p in next {
        if state.decisions.shutting_down() {
            break;
        }
        // Ordered acceptance; isolate a panic so it doesn't stop the drain.
        let watch = Watch {
            state: state.clone(),
            pending: p.clone(),
            settled: false,
        };
        if let Err(error) = tokio::spawn(watch.dispatch()).await {
            tracing::error!(%error, "dispatching background task wake");
            // Don't let a second drain race a panicked worker's drop guard.
            // Either one can write the note, and only the claimant can commit.
            refuse(state, p, None).await?;
        }
    }
    Ok(())
}

struct Input {
    room: Room,
    author: Author,
    agent: crate::space_agents::SpaceAgent,
    event: Event,
}

struct RoutingInput {
    prefs: crate::space_prefs::SpacePrefs,
    settings: crate::model_routing::RoutingSettings,
}

impl RoutingInput {
    fn needs_slot(&self, agent: &str) -> bool {
        self.prefs.routing
            && self.prefs.default_model.is_none()
            && !self.prefs.agent_models.contains_key(agent)
            && self.settings.wants_case_routing()
    }
}

fn routing_in(
    conn: &Connection,
    epoch: &str,
    pending: &Pending,
) -> anyhow::Result<Option<Result<RoutingInput, Refusal>>> {
    if !owned(conn, epoch, pending)? {
        return Ok(None);
    }
    let g = &pending.group;
    let result = if !Db::room_member_in(conn, &g.space, &g.room, &g.user)? {
        Err(Refusal::NotMember(crate::tasks::display_name_in(
            conn, &g.user,
        )?))
    } else if crate::space_agents::get_in(conn, &g.space, &g.agent)?.is_none() {
        Err(Refusal::AgentDeleted)
    } else {
        Ok(RoutingInput {
            prefs: crate::space_prefs::load_in(conn, &g.space, &g.user)?,
            settings: crate::model_routing::load(conn, &g.user)?,
        })
    };
    Ok(Some(result))
}

async fn routing_input(
    state: &AppState,
    p: Pending,
) -> anyhow::Result<Option<Result<RoutingInput, Refusal>>> {
    let epoch = state.decisions.epoch().to_owned();
    state
        .db
        .call(move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction()?;
            routing_in(&tx, &epoch, &p)
        })
        .await
}

async fn route_wake(
    state: &AppState,
    p: &Pending,
    event: &Event,
    mut input: RoutingInput,
) -> anyhow::Result<Option<Result<crate::model_routing::Route, Refusal>>> {
    let g = &p.group;
    let _slot = if input.needs_slot(&g.agent) {
        let slot = state.decisions.slot(&g.user).await;
        // The queued decision was only a hint. Re-read access, the claim
        // and both preference levels together after acquiring the slot.
        match routing_input(state, p.clone()).await? {
            None => return Ok(None),
            Some(Err(why)) => return Ok(Some(Err(why))),
            Some(Ok(live)) => input = live,
        }
        Some(slot)
    } else {
        None
    };
    if state.decisions.shutting_down() {
        return Ok(None);
    }
    let text = crate::agent::wake_routing_text(event);
    let route = crate::space_prefs::route_for(
        state,
        &g.user,
        &g.space,
        &input.prefs,
        &input.settings,
        &g.agent,
        &text,
        crate::model_routing::AddressedBy::Wake,
    )
    .await;
    Ok(Some(Ok(route)))
}

struct Watch {
    state: AppState,
    pending: Pending,
    settled: bool,
}

impl Watch {
    async fn dispatch(mut self) {
        let why = match self.start().await {
            Ok(None) => {
                self.settled = true;
                return;
            }
            Ok(Some(why)) => Some(why),
            Err(error) => {
                tracing::error!(%error, "preparing a background task wake");
                None
            }
        };
        match refuse(&self.state, self.pending.clone(), why).await {
            Ok(()) => self.settled = true,
            Err(error) => tracing::error!(%error, "recording a refused background task wake"),
        }
    }

    async fn start(&self) -> anyhow::Result<Option<Refusal>> {
        let state = &self.state;
        let epoch = state.decisions.epoch().to_owned();
        let p = self.pending.clone();
        let loaded = state
            .db
            .call(move |db| {
                let mut conn = db.lock();
                let tx = conn.transaction()?;
                let g = &p.group;
                if !owned(&tx, &epoch, &p)? {
                    return Ok(None);
                }
                let name = crate::tasks::display_name_in(&tx, &g.user)?;
                if !Db::room_member_in(&tx, &g.space, &g.room, &g.user)? {
                    return Ok(Some(Err(Refusal::NotMember(name))));
                }
                let Some(agent) = crate::space_agents::get_in(&tx, &g.space, &g.agent)? else {
                    return Ok(Some(Err(Refusal::AgentDeleted)));
                };
                let Some(room) = Db::room_in(&tx, &g.space, &g.room)? else {
                    return Ok(None);
                };
                let event = task_event(&tx, &g.space, &g.room, p.event)?
                    .ok_or_else(|| anyhow::anyhow!("pending wake has no task end"))?;
                Ok(Some(Ok(Input {
                    room,
                    author: Author {
                        id: Some(g.user.clone()),
                        name,
                    },
                    agent,
                    event,
                })))
            })
            .await?;
        let input = match loaded {
            None => return Ok(None),
            Some(Err(why)) => return Ok(Some(why)),
            Some(Ok(input)) => input,
        };
        let g = &self.pending.group;
        let routing = match routing_input(state, self.pending.clone()).await? {
            None => return Ok(None),
            Some(Err(why)) => return Ok(Some(why)),
            Some(Ok(live)) => live,
        };
        let route = match route_wake(state, &self.pending, &input.event, routing).await? {
            None => return Ok(None),
            Some(Err(why)) => return Ok(Some(why)),
            Some(Ok(route)) => route,
        };
        crate::agent::start_wake_run(
            state,
            &g.space,
            &input.room,
            &input.author,
            &input.event,
            route,
            &input.agent,
            self.pending.clone(),
        )
        .await
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if !self.settled
            && !self.state.decisions.shutting_down()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let (state, p) = (self.state.clone(), self.pending.clone());
            rt.spawn(async move {
                if let Err(error) = refuse(&state, p, None).await {
                    tracing::error!(%error, "noting failed background task wake");
                }
            });
        }
    }
}

async fn refuse(state: &AppState, p: Pending, why: Option<Refusal>) -> anyhow::Result<()> {
    let (decisions, notices) = (state.decisions.clone(), state.tasks.notices.clone());
    state
        .db
        .call(move |db| {
            let mut conn = db.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if decisions.shutting_down() {
                return Ok(());
            }
            let batch = batch_in(&tx, decisions.epoch(), &p, &notices)?;
            if let Some(first) = batch.first() {
                let g = &first.group;
                let why = if !Db::room_member_in(&tx, &g.space, &g.room, &g.user)? {
                    Some(Refusal::NotMember(crate::tasks::display_name_in(
                        &tx, &g.user,
                    )?))
                } else if crate::space_agents::get_in(&tx, &g.space, &g.agent)?.is_none() {
                    Some(Refusal::AgentDeleted)
                } else {
                    why
                };
                for row in &batch {
                    consume(&tx, decisions.epoch(), &row.task)?;
                }
                if let Some(why) = why {
                    note_in(&tx, first, &why)?;
                } else {
                    Db::append_event_in(
                        &tx,
                        &g.space,
                        &g.room,
                        kind::ERROR,
                        &Author::server(actor::SYSTEM),
                        "A background task ended, but Metro couldn't tell its agent.",
                        &Addressed::room(),
                        None,
                    )?;
                }
            }
            tx.commit()?;
            Ok(())
        })
        .await
}

// ---- Live runs ----

#[derive(Clone)]
struct Offer {
    task: String,
    source_room: String,
    event: i64,
    durable: bool,
}

struct Mailbox {
    group: Group,
    waiting: Vec<Offer>,
    seen: HashSet<(String, bool)>,
}

pub(crate) struct Notices {
    open: Mutex<HashMap<String, Mailbox>>,
    changed: Arc<Notify>,
}

impl Notices {
    pub(crate) fn new(changed: Arc<Notify>) -> Self {
        Self {
            open: Mutex::default(),
            changed,
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Mailbox>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn offer_wake(&self, p: &Pending) -> bool {
        let mut open = self.lock();
        let Some(inbox) = open.get_mut(&p.origin).filter(|i| i.group == p.group) else {
            return false;
        };
        if inbox.seen.insert((p.task.clone(), true)) {
            inbox.waiting.push(Offer {
                task: p.task.clone(),
                source_room: p.group.room.clone(),
                event: p.event,
                durable: true,
            });
        }
        true
    }

    pub(crate) fn announce(&self, end: &TaskEnded) {
        let Some(event) = end.event_id else { return };
        if end.wake == Wake::Run {
            self.offer_wake(&Pending {
                group: Group {
                    space: end.space_id.clone(),
                    room: end.room_id.clone(),
                    agent: end.agent_id.clone(),
                    user: end.started_by.clone(),
                },
                task: end.task_id.clone(),
                event,
                origin: end.run_id.clone(),
            });
        } else if end.wake == Wake::None
            && let Some(run) = &end.stop_by_run
            && let Some(i) = self.lock().get_mut(run)
            && i.group.space == end.space_id
            && i.seen.insert((end.task_id.clone(), false))
        {
            // It may have been stopped from another room in the Space.
            i.waiting.push(Offer {
                task: end.task_id.clone(),
                source_room: end.room_id.clone(),
                event,
                durable: false,
            });
        }
    }

    /// The tool got the result before returning. Also suppress an announce
    /// that hasn't happened yet (the tool can read the just-committed row).
    pub(crate) fn stop_result(&self, run: &str, task: &str) {
        if let Some(i) = self.lock().get_mut(run) {
            i.seen.insert((task.to_owned(), false));
            i.waiting.retain(|p| p.durable || p.task != task);
        }
    }

    fn open(self: &Arc<Self>, id: &str, group: Group) -> Inbox {
        self.lock().insert(
            id.to_owned(),
            Mailbox {
                group: group.clone(),
                waiting: Vec::new(),
                seen: HashSet::new(),
            },
        );
        Inbox {
            registry: self.clone(),
            run: id.to_owned(),
            group,
        }
    }
}

pub(crate) struct Inbox {
    registry: Arc<Notices>,
    run: String,
    group: Group,
}

impl Inbox {
    fn take(&self) -> Vec<Offer> {
        self.registry
            .lock()
            .get_mut(&self.run)
            .map(|i| std::mem::take(&mut i.waiting))
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn has_waiting_stop(&self, task: &str) -> bool {
        self.registry.lock().get(&self.run).is_some_and(|i| {
            i.waiting
                .iter()
                .any(|offer| !offer.durable && offer.task == task)
        })
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        let inbox = self.registry.lock().remove(&self.run);
        if inbox.is_some_and(|i| !i.seen.is_empty()) {
            // Untaken durable offers still exist in SQLite.
            self.registry.changed.notify_one();
        }
    }
}

pub(crate) struct Deliver {
    state: AppState,
    inbox: Arc<Inbox>,
    turn: Activity,
    render: crate::steering::Render,
    delivered: History,
}

type History = Arc<Mutex<Vec<(usize, Arc<Message>)>>>;

/// Dropping the awaiting hook (e.g. on timeout) abandons an offer that
/// hasn't crossed the publication boundary. A detached DB worker must
/// not settle an abandoned offer.
#[derive(Default)]
struct Abandon(Arc<Mutex<bool>>);

impl Drop for Abandon {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    }
}

impl Deliver {
    pub(crate) fn new(
        state: &AppState,
        binding: &crate::tools::tasks::TaskBinding,
        render: impl Fn(&Event) -> Message + Send + Sync + 'static,
    ) -> (Arc<Inbox>, Self) {
        let inbox = Arc::new(state.tasks.notices.open(
            &binding.turn.id,
            Group {
                space: binding.space_id.clone(),
                room: binding.room_id.clone(),
                agent: binding.agent_id.clone(),
                user: binding.initiator.id.clone().unwrap_or_default(),
            },
        ));
        let hook = Self {
            state: state.clone(),
            inbox: inbox.clone(),
            turn: binding.turn.clone(),
            render: Arc::new(render),
            delivered: Default::default(),
        };
        (inbox, hook)
    }

    async fn accept(&self, offer: Offer, at: usize) -> anyhow::Result<()> {
        let g = self.inbox.group.clone();
        let decisions = self.state.decisions.clone();
        let runs = self.state.runs.clone();
        let (render, history) = (self.render.clone(), self.delivered.clone());
        let abandon = Abandon::default();
        let abandoned = abandon.0.clone();
        let mut marker = self.turn.clone();
        marker.steered = Some(offer.event);
        self.state
            .db
            .call(move |db| {
                let mut conn = db.lock();
                let Some((tx, event)) =
                    prepare_delivery(&mut conn, &g, &decisions, &offer, &marker)?
                else {
                    return Ok(());
                };
                let publication = event.as_ref().map(|event| (at, Arc::new(render(event))));
                publish(&runs, &marker.id, tx, &abandoned, &history, publication)
            })
            .await
    }
}

/// The delivery boundary is committing the marker/claim and publishing the
/// rendered event into this turn's history, under the same lifecycle lock.
/// Before this boundary, Stop or a dropped hook rolls back and the inbox
/// hands back a durable wake. Afterwards the handoff is complete even if
/// Stop prevents the next provider call or the hook never polls again.
fn publish(
    runs: &crate::orchestration::RunRegistry,
    run: &str,
    tx: Transaction<'_>,
    abandoned: &Mutex<bool>,
    history: &History,
    publication: Option<(usize, Arc<Message>)>,
) -> anyhow::Result<()> {
    runs.while_running(run, move || {
        let abandoned = abandoned.lock().unwrap_or_else(|e| e.into_inner());
        if *abandoned {
            return Ok(());
        }
        let mut history = history.lock().unwrap_or_else(|e| e.into_inner());
        if publication.is_some() {
            history.reserve(1);
        }
        tx.commit()?;
        if let Some(message) = publication {
            history.push(message);
        }
        Ok(())
    })
    .unwrap_or(Ok(()))
}

fn prepare_delivery<'a>(
    conn: &'a mut Connection,
    g: &Group,
    decisions: &crate::decisions::Pending,
    offer: &Offer,
    marker: &Activity,
) -> anyhow::Result<Option<(Transaction<'a>, Option<Event>)>> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if decisions.shutting_down() {
        return Ok(None);
    }
    let Some(event) = task_event(&tx, &g.space, &offer.source_room, offer.event)? else {
        return Ok(None);
    };
    let cross_room = g.room != offer.source_room;
    let member = Db::room_member_in(&tx, &g.space, &g.room, &g.user)?
        && (!cross_room || Db::room_member_in(&tx, &g.space, &offer.source_room, &g.user)?);
    if offer.durable && !consume(&tx, decisions.epoch(), &offer.task)? {
        return Ok(None);
    }
    if !member {
        if offer.durable {
            let p = Pending {
                group: g.clone(),
                event: offer.event,
                task: offer.task.clone(),
                origin: marker.id.clone(),
            };
            note_in(
                &tx,
                &p,
                &Refusal::NotMember(crate::tasks::display_name_in(&tx, &g.user)?),
            )?;
        }
        return Ok(Some((tx, None)));
    }
    // Keep the receiving run's activity and make its receipt visible next
    // to the task end. The origin needs the agent badge and event link, not
    // the receiving thread's display name or any other turn details.
    let origin_receipt = cross_room.then(|| {
        let name = marker
            .agent
            .as_ref()
            .map_or(Activity::AGENT_NAME, |a| a.name.as_str());
        let mut receipt = Activity::agent(&marker.id, name);
        receipt.agent.clone_from(&marker.agent);
        receipt.steered = Some(event.id);
        receipt
    });
    let receipts = std::iter::once((g.room.as_str(), marker)).chain(
        origin_receipt
            .as_ref()
            .map(|receipt| (offer.source_room.as_str(), receipt)),
    );
    for (room, receipt) in receipts {
        Db::append_event_in(
            &tx,
            &g.space,
            room,
            kind::STEERED,
            &Author::server(actor::AGENT),
            "",
            &Addressed::room(),
            Some(receipt),
        )?;
    }
    Ok(Some((tx, Some(event))))
}

impl AgentHook for Deliver {
    fn on_dispatch(
        &self,
        _ctx: &HookContext,
        event: DispatchEvent<'_>,
    ) -> impl std::future::Future<Output = DispatchAction> + Send {
        let request = match event.kind {
            EffectKind::Completion { request, stream } => Some((request.clone(), *stream)),
            _ => None,
        };
        async move {
            let Some((request, stream)) = request else {
                return DispatchAction::Proceed;
            };
            let at = request.chat_history.len();
            let mut offers = self.inbox.take();
            offers.sort_by_key(|offer| offer.event);
            for offer in offers {
                if let Err(error) = self.accept(offer, at).await {
                    tracing::error!(%error, "delivering background task end");
                }
            }
            let delivered = self.delivered.lock().unwrap_or_else(|e| e.into_inner());
            if delivered.is_empty() {
                return DispatchAction::Proceed;
            }
            let mut patched = (*request).clone();
            for (i, (at, message)) in delivered.iter().enumerate() {
                patched
                    .chat_history
                    .insert((at + i).min(patched.chat_history.len()), message.clone());
            }
            DispatchAction::Patch(EffectKind::Completion {
                request: Arc::new(patched),
                stream,
            })
        }
    }
}

#[cfg(test)]
mod tests;
