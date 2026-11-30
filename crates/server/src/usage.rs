//! Token accounting for completions within agent runs. No prompts, outputs,
//! vendor credentials, or price estimates are written to the ledger.

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use rig_agent::agent::{
    AgentHook, DispatchAction, DispatchEvent, HookContext, OutcomeAction, OutcomeEvent,
};
use rig_core::completion::Usage;
use rig_core::effect::{EffectId, EffectKind};
use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::api::{ApiError, ApiResult, db};
use crate::auth::Human;
use crate::db::{Db, Role, now_ms};

pub(crate) fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_usage (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             run_id TEXT NOT NULL,
             user_id TEXT NOT NULL,
             space_id TEXT REFERENCES spaces(id) ON DELETE CASCADE,
             scope TEXT NOT NULL CHECK (scope IN ('room','thread','chat','chat_thread','page')),
             scope_id TEXT,
             connection_id TEXT,
             model TEXT NOT NULL,
             input_tokens INTEGER,
             output_tokens INTEGER,
             total_tokens INTEGER,
             cached_input_tokens INTEGER,
             cache_creation_input_tokens INTEGER,
             reasoning_tokens INTEGER,
             created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS run_usage_user_time ON run_usage(user_id, created_at);
         CREATE INDEX IF NOT EXISTS run_usage_user_scope ON run_usage(user_id, scope, space_id, scope_id);
         CREATE INDEX IF NOT EXISTS run_usage_space ON run_usage(space_id, user_id);
         CREATE INDEX IF NOT EXISTS run_usage_run ON run_usage(run_id);",
    )
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    Room,
    Thread,
    Chat,
    ChatThread,
    Page,
}

impl Scope {
    fn key(self) -> &'static str {
        match self {
            Self::Room => "room",
            Self::Thread => "thread",
            Self::Chat => "chat",
            Self::ChatThread => "chat_thread",
            Self::Page => "page",
        }
    }
}

#[derive(Clone)]
pub(crate) struct Recorder {
    db: Db,
    run_id: String,
    user_id: String,
    space_id: Option<String>,
    scope: Scope,
    scope_id: Option<String>,
    connection_id: Option<String>,
    model: String,
}

impl Recorder {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        db: &Db,
        run_id: &str,
        user_id: &str,
        space_id: Option<&str>,
        scope: Scope,
        scope_id: Option<&str>,
        connection_id: Option<&str>,
        model: Option<&str>,
    ) -> Self {
        Self {
            db: db.clone(),
            run_id: run_id.into(),
            user_id: user_id.into(),
            space_id: space_id.map(str::to_owned),
            scope,
            scope_id: scope_id.map(str::to_owned),
            connection_id: connection_id.map(str::to_owned),
            model: model.unwrap_or_default().into(),
        }
    }

    fn insert(&self, conn: &Connection, ts: i64) -> rusqlite::Result<Option<i64>> {
        let inserted = conn.execute(
            "INSERT INTO run_usage (
                 run_id, user_id, space_id, scope, scope_id, connection_id, model, created_at
             )
             SELECT ?1,?2,?3,?4,?5,?6,?7,?8
             -- A run with no person behind it is never a member's usage.
             WHERE ?2 <> ''
               AND (?3 IS NULL OR EXISTS (SELECT 1 FROM spaces WHERE id=?3))
               AND (?4<>'chat_thread' OR EXISTS (
                   SELECT 1 FROM chat_threads WHERE id=?5 AND user_id=?2
               ))
               -- Nor for a Space room or thread deleted while its run ended.
               AND (?4 NOT IN ('room', 'thread') OR EXISTS (
                   SELECT 1 FROM space_rooms WHERE space_id=?3 AND id=?5
               ))",
            params![
                self.run_id,
                self.user_id,
                self.space_id,
                self.scope.key(),
                self.scope_id,
                self.connection_id,
                self.model,
                ts,
            ],
        )?;
        Ok((inserted == 1).then(|| conn.last_insert_rowid()))
    }
}

#[derive(Clone)]
struct Pending(EffectId, i64);

impl AgentHook for Recorder {
    async fn on_dispatch(&self, ctx: &HookContext, event: DispatchEvent<'_>) -> DispatchAction {
        if matches!(event.kind, EffectKind::Completion { .. }) {
            // Record even an interrupted attempt. No response leaves nulls.
            let recorder = self.clone();
            let at = now_ms();
            match self
                .db
                .call(move |db| Ok(recorder.insert(&db.lock(), at)?))
                .await
            {
                Ok(Some(id)) => {
                    ctx.scratchpad().insert(Pending(event.id, id));
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "recording completion attempt"),
            }
        }
        DispatchAction::Proceed
    }

    async fn on_outcome(&self, ctx: &HookContext, event: OutcomeEvent<'_>) -> OutcomeAction {
        if matches!(event.kind, EffectKind::Completion { .. })
            && let Some(Pending(effect, row)) = ctx.scratchpad().remove()
            && effect == event.id
            && let Some(response) = event.completion()
        {
            // Device relay completions use the same Rig normalization as
            // direct providers, including the optional cached/reasoning counts.
            let usage = response.usage;
            if let Err(e) = self
                .db
                .call(move |db| Ok(store_counts(&db.lock(), row, usage)?))
                .await
            {
                tracing::warn!(error = %e, "recording completion usage");
            }
        }
        OutcomeAction::Proceed
    }
}

fn store_counts(conn: &Connection, row: i64, usage: Usage) -> rusqlite::Result<()> {
    // Ignore impossibly large provider counters instead of allowing a
    // single bad response to overflow integral sums for the whole Space.
    let counter = |n: Option<u64>| n.and_then(|n| u32::try_from(n).ok());
    conn.execute(
        "UPDATE run_usage SET
             input_tokens=?2, output_tokens=?3, total_tokens=?4, cached_input_tokens=?5,
             cache_creation_input_tokens=?6, reasoning_tokens=?7
         WHERE id=?1",
        params![
            row,
            counter(usage.input_tokens),
            counter(usage.output_tokens),
            counter(usage.total_tokens),
            counter(usage.cached_input_tokens),
            counter(usage.cache_creation_input_tokens),
            counter(usage.reasoning_tokens)
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Totals {
    pub model_calls: i64,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub cached_input_tokens: Option<i64>,
    pub cache_creation_input_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
}

impl Totals {
    fn read(r: &Row<'_>, offset: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            model_calls: r.get(offset)?,
            input_tokens: r.get(offset + 1)?,
            output_tokens: r.get(offset + 2)?,
            total_tokens: r.get(offset + 3)?,
            cached_input_tokens: r.get(offset + 4)?,
            cache_creation_input_tokens: r.get(offset + 5)?,
            reasoning_tokens: r.get(offset + 6)?,
        })
    }
}

const SUMS: &str = "COUNT(*), SUM(input_tokens), SUM(output_tokens), SUM(total_tokens),
                    SUM(cached_input_tokens), SUM(cache_creation_input_tokens), SUM(reasoning_tokens)";
// All principals and destinations come from the stored call, not from a
// provider. NULL Space means a personal destination, never a fallback.
const READABLE: &str = "(
    (space_id IS NOT NULL AND EXISTS (
        SELECT 1 FROM space_members m JOIN space_rooms r ON r.space_id=m.space_id
        WHERE m.user_id=?1 AND m.space_id=u.space_id AND r.id=u.scope_id
    )) OR
    (space_id IS NULL AND (
        scope='chat' OR
        (scope='chat_thread' AND EXISTS (
            SELECT 1 FROM chat_threads t WHERE t.id=u.scope_id AND t.user_id=?1
        )) OR
        (scope='page' AND EXISTS (
            SELECT 1 FROM pages p WHERE p.id=u.scope_id AND p.owner_id=?1 AND p.deleted_at IS NULL
        ))
    ))
)";

pub(crate) fn fill_run_usage(
    conn: &Connection,
    viewer: &str,
    runs: &mut [crate::orchestration::RunInfo],
) -> rusqlite::Result<()> {
    // One query per Space and chunk of runs, not one per run.
    let mut totals = std::collections::HashMap::new();
    let mut by_space: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for run in runs.iter() {
        by_space
            .entry(run.space_id.as_str())
            .or_default()
            .push(run.id.as_str());
    }
    for (space, ids) in by_space {
        for chunk in ids.chunks(500) {
            let marks = (3..3 + chunk.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(",");
            let mut stmt = conn.prepare(&format!(
                "SELECT u.run_id, {SUMS} FROM run_usage u
                 WHERE u.space_id=?1 AND u.run_id IN ({marks}) AND EXISTS (
                     SELECT 1 FROM space_members m WHERE m.space_id=u.space_id AND m.user_id=?2
                     AND (m.role='owner' OR u.user_id=?2)
                 )
                 GROUP BY u.run_id"
            ))?;
            let args = [space, viewer].into_iter().chain(chunk.iter().copied());
            let rows = stmt.query_map(rusqlite::params_from_iter(args), |r| {
                Ok((r.get::<_, String>(0)?, Totals::read(r, 1)?))
            })?;
            for row in rows {
                let (id, t) = row?;
                totals.insert((space.to_owned(), id), t);
            }
        }
    }
    for run in runs {
        run.usage = totals
            .remove(&(run.space_id.clone(), run.id.clone()))
            .filter(|t| t.model_calls > 0);
    }
    Ok(())
}

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/usage", get(personal))
        .route("/v1/spaces/{sid}/usage", get(space))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonalQuery {
    time_zone: Option<String>,
    scope: Option<Scope>,
    space_id: Option<String>,
    room_id: Option<String>,
    thread_id: Option<String>,
}

/// A conversation filter: its scope, Space id and room or Chat thread id.
type Conversation<'a> = (Scope, Option<&'a str>, Option<&'a str>);

impl PersonalQuery {
    fn conversation(&self) -> ApiResult<Option<Conversation<'_>>> {
        let (space, room, thread) = (
            self.space_id.as_deref(),
            self.room_id.as_deref(),
            self.thread_id.as_deref(),
        );
        match (self.scope, space, room, thread) {
            (None, None, None, None) => Ok(None),
            (Some(s @ (Scope::Room | Scope::Thread)), Some(sid), Some(rid), None) => {
                Ok(Some((s, Some(sid), Some(rid))))
            }
            (Some(Scope::Chat), None, None, None) => Ok(Some((Scope::Chat, None, None))),
            (Some(Scope::ChatThread), None, None, Some(tid)) => {
                Ok(Some((Scope::ChatThread, None, Some(tid))))
            }
            _ => Err(ApiError::bad_request(
                "invalid scope or conversation identifiers",
            )),
        }
    }
}

#[derive(Serialize)]
struct RunUsage {
    run_id: String,
    usage: Totals,
}

#[derive(Serialize)]
struct ConversationUsage {
    total: Totals,
    runs: Vec<RunUsage>,
}

#[derive(Serialize)]
struct PersonalUsage {
    time_zone: String,
    today: Totals,
    month: Totals,
    #[serde(skip_serializing_if = "Option::is_none")]
    conversation: Option<ConversationUsage>,
}

// Interpret a calendar boundary in the caller's zone. Some zones advance
// clocks at midnight or skip a date; use the first valid instant.
fn start_of_date(zone: Tz, date: NaiveDate) -> i64 {
    let midnight = date.and_hms_opt(0, 0, 0).expect("midnight");
    for minutes in 0..48 * 60 {
        let local = midnight + chrono::Duration::minutes(minutes);
        if let Some(at) = zone.from_local_datetime(&local).earliest() {
            return at.timestamp_millis();
        }
    }
    midnight.and_utc().timestamp_millis()
}

fn periods(zone: Tz, now: DateTime<Utc>) -> (i64, i64) {
    let date = now.with_timezone(&zone).date_naive();
    let month = date.with_day(1).expect("first of month");
    (start_of_date(zone, date), start_of_date(zone, month))
}

async fn personal(
    State(state): State<AppState>,
    who: Human,
    Query(query): Query<PersonalQuery>,
) -> ApiResult<impl IntoResponse> {
    let zone = query
        .time_zone
        .as_deref()
        .unwrap_or("UTC")
        .parse::<Tz>()
        .map_err(|_| ApiError::bad_request("time_zone must be an IANA time zone"))?;
    let (today, month) = periods(zone, Utc::now());
    query.conversation()?;
    let usage = db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction()?;
        let conversation = if let Ok(Some((scope, space, id))) = query.conversation() {
            if !scope_readable(&tx, &who.id, scope, space, id)? {
                return Ok(Err(ApiError::not_found("no such conversation")));
            }
            let filter = "FROM run_usage WHERE user_id=?1 AND scope=?2 AND space_id IS ?3 AND scope_id IS ?4";
            let args = params![who.id, scope.key(), space, id];
            let total = tx.query_row(&format!("SELECT {SUMS} {filter}"), args, |r| Totals::read(r, 0))?;
            let mut stmt = tx.prepare(&format!(
                "SELECT run_id,{SUMS} {filter} GROUP BY run_id
                 ORDER BY MAX(created_at) DESC, MAX(run_usage.id) DESC LIMIT 50"
            ))?;
            let runs = stmt.query_map(args, |r| Ok(RunUsage { run_id: r.get(0)?, usage: Totals::read(r, 1)? }))?
                .collect::<rusqlite::Result<_>>()?;
            Some(ConversationUsage { total, runs })
        } else {
            None
        };
        let mut stmt = tx.prepare_cached(&format!(
            "SELECT {SUMS} FROM run_usage u WHERE user_id=?1 AND created_at>=?2 AND {READABLE}"
        ))?;
        let mut window = |since| stmt.query_row(params![who.id, since], |r| Totals::read(r, 0));
        Ok(Ok(PersonalUsage {
            time_zone: zone.name().to_owned(),
            today: window(today)?,
            month: window(month)?,
            conversation,
        }))
    }).await??;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(usage)))
}

fn scope_readable(
    conn: &Connection,
    user: &str,
    scope: Scope,
    space: Option<&str>,
    id: Option<&str>,
) -> rusqlite::Result<bool> {
    Ok(match scope {
        Scope::Room | Scope::Thread => {
            let (Some(space), Some(id)) = (space, id) else {
                return Ok(false);
            };
            Db::membership_in(conn, space, user)?.is_some()
                && Db::room_in(conn, space, id)?
                    .is_some_and(|r| r.parent_room_id.is_some() == matches!(scope, Scope::Thread))
        }
        Scope::Chat => true,
        Scope::ChatThread => conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM chat_threads WHERE id=?1 AND user_id=?2)",
            params![id, user],
            |r| r.get(0),
        )?,
        Scope::Page => false,
    })
}

#[derive(Serialize)]
struct MemberUsage {
    user_id: String,
    usage: Totals,
}

#[derive(Serialize)]
struct SpaceUsage {
    total: Totals,
    members: Vec<MemberUsage>,
}

async fn space(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let usage = db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction()?;
        match Db::membership_in(&tx, &sid, &who.id)?.map(|s| s.role) {
            None => return Ok(Err(ApiError::not_found("no such Space"))),
            Some(Role::Member) => return Ok(Err(ApiError::forbidden("only the Space owner can read Space usage"))),
            Some(Role::Owner) => {}
        }
        let total = tx.query_row(
            &format!("SELECT {SUMS} FROM run_usage WHERE space_id=?1"),
            [&sid],
            |r| Totals::read(r, 0),
        )?;
        let mut stmt = tx.prepare(&format!(
            "SELECT user_id,{SUMS} FROM run_usage WHERE space_id=?1 GROUP BY user_id ORDER BY user_id"
        ))?;
        let members = stmt.query_map([sid], |r| {
            Ok(MemberUsage { user_id: r.get(0)?, usage: Totals::read(r, 1)? })
        })?.collect::<rusqlite::Result<_>>()?;
        Ok(Ok(SpaceUsage { total, members }))
    }).await??;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(usage)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_data_usage_periods_respect_calendar_days_and_dst() {
        let now = "2026-03-09T04:30:00Z".parse::<DateTime<Utc>>().unwrap();
        let (day, month) = periods(chrono_tz::America::New_York, now);
        let utc = |text: &str| text.parse::<DateTime<Utc>>().unwrap().timestamp_millis();
        assert_eq!(day, utc("2026-03-09T04:00:00Z"));
        assert_eq!(month, utc("2026-03-01T05:00:00Z"));
        let skipped = NaiveDate::from_ymd_opt(2011, 12, 30).unwrap();
        assert_eq!(
            start_of_date(chrono_tz::Pacific::Apia, skipped),
            utc("2011-12-30T10:00:00Z")
        );
    }

    #[test]
    fn lane_data_upgrades_v065_layout_without_rewriting_existing_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("065.sqlite3");
        let (sid, rid) = {
            let db = Db::open(&path).unwrap();
            let sid = db.create_space("alice", "Original", 4).unwrap().id;
            let rid = db
                .create_room(&sid, "Thread", Some("lobby"), 4, 4)
                .unwrap()
                .id;
            // Restore the pre-feature layout and retain the existing data.
            db.lock()
                .execute_batch(
                    "DROP TABLE run_usage;
                 ALTER TABLE spaces DROP COLUMN icon;
                 ALTER TABLE space_rooms DROP COLUMN icon;",
                )
                .unwrap();
            (sid, rid)
        };
        let db = Db::open(&path).unwrap();
        let space = db.membership(&sid, "alice").unwrap().unwrap();
        assert_eq!(space.name, "Original");
        assert_eq!(space.icon, None);
        let conn = db.lock();
        let room = Db::room_in(&conn, &sid, &rid).unwrap().unwrap();
        assert_eq!(room.parent_room_id.as_deref(), Some("lobby"));
        assert_eq!(room.icon, None);
        conn.execute("UPDATE spaces SET icon='🚀' WHERE id=?1", [&sid])
            .unwrap();
        let recorder = Recorder::new(
            &db,
            "old-install-run",
            "alice",
            Some(&sid),
            Scope::Thread,
            Some(&rid),
            None,
            Some("m"),
        );
        let row = recorder.insert(&conn, now_ms()).unwrap().unwrap();
        store_counts(&conn, row, Usage::new().output_tokens(3)).unwrap();
        drop(conn);
        drop(db);

        let db = Db::open(&path).unwrap();
        assert_eq!(
            db.membership(&sid, "alice")
                .unwrap()
                .unwrap()
                .icon
                .as_deref(),
            Some("🚀")
        );
        let totals = db
            .lock()
            .query_row(&format!("SELECT {SUMS} FROM run_usage"), [], |r| {
                Totals::read(r, 0)
            })
            .unwrap();
        assert_eq!(totals.model_calls, 1);
        assert_eq!(totals.input_tokens, None);
        assert_eq!(totals.output_tokens, Some(3));
    }
}
