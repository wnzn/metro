//! Organization settings. Read through the caller's SQLite transaction when
//! a setting limits a write, so the check and write use the same snapshot.
//!
//! `GET /v1/admin/settings` returns the effective values as a JSON object.
//! `PATCH /v1/admin/settings` takes a JSON object with either or both keys
//! and returns the whole updated object. Omitted keys are unchanged; nulls,
//! unknown keys and non-integers are rejected. Both endpoints require a
//! human bearer token (401 without one) whose stable id is listed in
//! `METRO_ORG_ADMINS` (403 otherwise).
//!
//! - `pages_per_space`: 1–500 (default 50)
//! - `versions_per_page`: 2–1000 newest versions (default 200), plus version 1
//!
//! - `ended_tasks_visible_hours`: 1–168 (default 24): how long ended
//!   background tasks are listed ([`crate::tasks`])
//! - `ended_tasks_kept_days`: 1–90 (default 7): when the sweeper deletes
//!   ended background tasks
//!
//! Updating a Page limit does not itself delete anything; a shorter
//! `ended_tasks_kept_days` is applied by the next background task sweep.
//!
//! The response also carries the editable base prompts, one per run kind
//! ([`crate::prompt`]): `prompts` (`room`, `chat`, `page`; empty means
//! Metro's default), `prompt_defaults` (Metro's text, for reference) and
//! `prompt_max_chars`. `PATCH {"prompts": {"room": "..."}}` replaces one;
//! `null` or empty text resets it to the default. Each is at most
//! [`PROMPT_MAX_CHARS`] characters. Metro's locked core rules, tool
//! guidance and agent instructions are never part of it. Runs read the
//! current value when they start.

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Deserializer, Serialize};

use crate::AppState;
use crate::api::{ApiError, ApiResult, JsonBody, db};
use crate::auth::Human;
use crate::prompt::RunKind;

const PAGES: (u32, u32, u32) = (1, 500, 50);
const VERSIONS: (u32, u32, u32) = (2, 1_000, 200);
const TASKS_VISIBLE_HOURS: (u32, u32, u32) = (1, 168, 24);
const TASKS_KEPT_DAYS: (u32, u32, u32) = (1, 90, 7);
/// Longest editable base prompt, in characters.
pub const PROMPT_MAX_CHARS: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Settings {
    pub pages_per_space: u32,
    pub versions_per_page: u32,
}

pub(crate) fn init(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS admin_settings (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            pages_per_space INTEGER NOT NULL,
            versions_per_page INTEGER NOT NULL
        ) STRICT;",
    )?;
    // Added in 0.7.4, with their defaults.
    for (column, default) in [
        ("ended_tasks_visible_hours", TASKS_VISIBLE_HOURS.2),
        ("ended_tasks_kept_days", TASKS_KEPT_DAYS.2),
    ] {
        let present: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('admin_settings') WHERE name = ?1)",
            [column],
            |r| r.get(0),
        )?;
        if !present {
            conn.execute_batch(&format!(
                "ALTER TABLE admin_settings ADD COLUMN {column} INTEGER NOT NULL DEFAULT {default}"
            ))?;
        }
    }
    // Added in 0.7.0: databases from before gain the columns, empty
    // (Metro's defaults). CREATE TABLE IF NOT EXISTS never adds them.
    for kind in RunKind::ALL {
        let column = column(kind);
        let present: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('admin_settings') WHERE name = ?1)",
            [column],
            |r| r.get(0),
        )?;
        if !present {
            conn.execute_batch(&format!(
                "ALTER TABLE admin_settings ADD COLUMN {column} TEXT NOT NULL DEFAULT ''"
            ))?;
        }
    }
    conn.execute(
        "INSERT OR IGNORE INTO admin_settings (singleton, pages_per_space, versions_per_page)
         VALUES (1, ?1, ?2)",
        params![PAGES.2, VERSIONS.2],
    )?;
    Ok(())
}

fn column(kind: RunKind) -> &'static str {
    match kind {
        RunKind::Room => "prompt_room",
        RunKind::Chat => "prompt_chat",
        RunKind::Page => "prompt_page",
    }
}

/// The admin's base prompt for `kind`: empty while Metro's default applies.
pub fn base_prompt(conn: &Connection, kind: RunKind) -> rusqlite::Result<String> {
    conn.query_row(
        &format!(
            "SELECT {} FROM admin_settings WHERE singleton = 1",
            column(kind)
        ),
        [],
        |r| r.get(0),
    )
}

/// One text per run kind.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Prompts {
    pub room: String,
    pub chat: String,
    pub page: String,
}

impl Prompts {
    fn read(conn: &Connection) -> rusqlite::Result<Self> {
        Ok(Self {
            room: base_prompt(conn, RunKind::Room)?,
            chat: base_prompt(conn, RunKind::Chat)?,
            page: base_prompt(conn, RunKind::Page)?,
        })
    }

    fn defaults() -> Self {
        Self {
            room: crate::prompt::default_base(RunKind::Room).to_owned(),
            chat: crate::prompt::default_base(RunKind::Chat).to_owned(),
            page: crate::prompt::default_base(RunKind::Page).to_owned(),
        }
    }
}

/// How long ended background tasks are listed and kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TaskRetention {
    pub ended_tasks_visible_hours: u32,
    pub ended_tasks_kept_days: u32,
}

/// The stored retention, each value clamped into its range (a value
/// outside it, written by a newer server, is used at the nearest bound).
pub fn task_retention(conn: &Connection) -> rusqlite::Result<TaskRetention> {
    conn.query_row(
        "SELECT ended_tasks_visible_hours, ended_tasks_kept_days FROM admin_settings
         WHERE singleton = 1",
        [],
        |r| {
            let clamp = |v: i64, (min, max, _): (u32, u32, u32)| {
                v.clamp(i64::from(min), i64::from(max)) as u32
            };
            Ok(TaskRetention {
                ended_tasks_visible_hours: clamp(r.get(0)?, TASKS_VISIBLE_HOURS),
                ended_tasks_kept_days: clamp(r.get(1)?, TASKS_KEPT_DAYS),
            })
        },
    )
}

/// What `GET` and `PATCH /v1/admin/settings` return.
#[derive(Serialize)]
struct View {
    #[serde(flatten)]
    limits: Settings,
    #[serde(flatten)]
    tasks: TaskRetention,
    prompts: Prompts,
    prompt_defaults: Prompts,
    prompt_max_chars: usize,
}

fn view(conn: &Connection) -> rusqlite::Result<View> {
    Ok(View {
        limits: read(conn)?,
        tasks: task_retention(conn)?,
        prompts: Prompts::read(conn)?,
        prompt_defaults: Prompts::defaults(),
        prompt_max_chars: PROMPT_MAX_CHARS,
    })
}

pub fn read(conn: &Connection) -> rusqlite::Result<Settings> {
    conn.query_row(
        "SELECT pages_per_space, versions_per_page FROM admin_settings WHERE singleton = 1",
        [],
        |r| {
            Ok(Settings {
                pages_per_space: r.get(0)?,
                versions_per_page: r.get(1)?,
            })
        },
    )
}

/// Enforce only settings this build accepts. Never fall back to defaults on
/// a bad read: doing so could admit extra pages or prune too much history.
pub(crate) fn page_limits(tx: &Transaction<'_>) -> anyhow::Result<Settings> {
    let settings = read(tx)?;
    check(Some(settings.pages_per_space), "pages_per_space", PAGES)?;
    check(
        Some(settings.versions_per_page),
        "versions_per_page",
        VERSIONS,
    )?;
    Ok(settings)
}

// Omission leaves the field unchanged. An explicit null is not a number.
fn integer<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    u32::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    #[serde(default, deserialize_with = "integer")]
    pages_per_space: Option<u32>,
    #[serde(default, deserialize_with = "integer")]
    versions_per_page: Option<u32>,
    #[serde(default, deserialize_with = "integer")]
    ended_tasks_visible_hours: Option<u32>,
    #[serde(default, deserialize_with = "integer")]
    ended_tasks_kept_days: Option<u32>,
    #[serde(default)]
    prompts: Option<PromptsPatch>,
}

// Omission leaves a prompt unchanged; null resets it.
fn nullable<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PromptsPatch {
    #[serde(default, deserialize_with = "nullable")]
    room: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    chat: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    page: Option<Option<String>>,
}

impl PromptsPatch {
    /// `(kind, new value)` for each named prompt; empty resets.
    fn changes(self) -> Vec<(RunKind, String)> {
        [
            (RunKind::Room, self.room),
            (RunKind::Chat, self.chat),
            (RunKind::Page, self.page),
        ]
        .into_iter()
        .filter_map(|(kind, v)| {
            v.map(|text| {
                let text = text.unwrap_or_default();
                // Whitespace only is no prompt: the default applies.
                let text = if text.trim().is_empty() {
                    String::new()
                } else {
                    text
                };
                (kind, text)
            })
        })
        .collect()
    }
}

fn check(value: Option<u32>, field: &str, (min, max, _): (u32, u32, u32)) -> anyhow::Result<()> {
    if value.is_some_and(|n| !(min..=max).contains(&n)) {
        anyhow::bail!("{field} must be {min}..={max}");
    }
    Ok(())
}

fn require_admin(state: &AppState, who: &Human) -> ApiResult<()> {
    if !state.config.is_org_admin(&who.id) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "only an organization admin can manage server settings",
        ));
    }
    Ok(())
}

async fn get_settings(State(state): State<AppState>, who: Human) -> ApiResult<Json<View>> {
    require_admin(&state, &who)?;
    db(&state, |db| Ok(view(&db.lock())?)).await.map(Json)
}

async fn patch_settings(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<Patch>,
) -> ApiResult<Json<View>> {
    require_admin(&state, &who)?;
    let Json(patch) = body?;
    check(patch.pages_per_space, "pages_per_space", PAGES)
        .and_then(|()| check(patch.versions_per_page, "versions_per_page", VERSIONS))
        .and_then(|()| {
            check(
                patch.ended_tasks_visible_hours,
                "ended_tasks_visible_hours",
                TASKS_VISIBLE_HOURS,
            )
        })
        .and_then(|()| {
            check(
                patch.ended_tasks_kept_days,
                "ended_tasks_kept_days",
                TASKS_KEPT_DAYS,
            )
        })
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    let prompts = patch.prompts.map(PromptsPatch::changes).unwrap_or_default();
    for (kind, text) in &prompts {
        if text.chars().count() > PROMPT_MAX_CHARS {
            return Err(ApiError::bad_request(format!(
                "prompts.{} must be at most {PROMPT_MAX_CHARS} characters",
                kind.as_str()
            )));
        }
    }
    db(&state, move |db| {
        let mut conn = db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE admin_settings
             SET pages_per_space = coalesce(?1, pages_per_space),
                 versions_per_page = coalesce(?2, versions_per_page),
                 ended_tasks_visible_hours = coalesce(?3, ended_tasks_visible_hours),
                 ended_tasks_kept_days = coalesce(?4, ended_tasks_kept_days)
             WHERE singleton = 1",
            params![
                patch.pages_per_space,
                patch.versions_per_page,
                patch.ended_tasks_visible_hours,
                patch.ended_tasks_kept_days
            ],
        )?;
        for (kind, text) in &prompts {
            tx.execute(
                &format!(
                    "UPDATE admin_settings SET {} = ?1 WHERE singleton = 1",
                    column(*kind)
                ),
                [text],
            )?;
        }
        let settings = view(&tx)?;
        tx.commit()?;
        Ok(settings)
    })
    .await
    .map(Json)
}

pub(crate) fn router() -> Router<AppState> {
    Router::new().route(
        "/v1/admin/settings",
        get(get_settings).patch(patch_settings),
    )
}

#[cfg(test)]
#[test]
fn storage_checks_types_and_leaves_product_bounds_to_the_api() {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    for invalid in ["NULL", "'not a number'", "2.5"] {
        assert!(
            conn.execute(
                &format!("UPDATE admin_settings SET pages_per_space = {invalid}"),
                [],
            )
            .is_err()
        );
    }
    let future_pages = PAGES.1 + 1;
    let future_versions = VERSIONS.1 + 1;
    conn.execute(
        "UPDATE admin_settings SET pages_per_space = ?1, versions_per_page = ?2",
        params![future_pages, future_versions],
    )
    .unwrap();
    init(&conn).unwrap();
    assert_eq!(
        read(&conn).unwrap(),
        Settings {
            pages_per_space: future_pages,
            versions_per_page: future_versions
        }
    );
    // A server that doesn't understand those bounds must not use them to
    // make Page write and pruning decisions. The stored values stay intact.
    assert!(page_limits(&conn.unchecked_transaction().unwrap()).is_err());
}

#[cfg(test)]
#[test]
fn a_065_settings_table_gains_empty_prompts_and_keeps_its_limits() {
    let conn = Connection::open_in_memory().unwrap();
    // As 0.6.5 created it.
    conn.execute_batch(
        "CREATE TABLE admin_settings (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            pages_per_space INTEGER NOT NULL,
            versions_per_page INTEGER NOT NULL
        ) STRICT;
        INSERT INTO admin_settings VALUES (1, 7, 9);",
    )
    .unwrap();
    for _ in 0..2 {
        init(&conn).unwrap();
        assert_eq!(
            read(&conn).unwrap(),
            Settings {
                pages_per_space: 7,
                versions_per_page: 9
            }
        );
        for kind in RunKind::ALL {
            assert_eq!(base_prompt(&conn, kind).unwrap(), "");
        }
    }
    conn.execute("UPDATE admin_settings SET prompt_chat = 'Be brief.'", [])
        .unwrap();
    init(&conn).unwrap();
    assert_eq!(base_prompt(&conn, RunKind::Chat).unwrap(), "Be brief.");
}

#[cfg(test)]
#[test]
fn task_retention_defaults_bounds_and_upgrade() {
    let conn = Connection::open_in_memory().unwrap();
    // A 0.7.3 table gains the two columns with their defaults.
    conn.execute_batch(
        "CREATE TABLE admin_settings (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            pages_per_space INTEGER NOT NULL,
            versions_per_page INTEGER NOT NULL
        ) STRICT;
        INSERT INTO admin_settings VALUES (1, 7, 9);",
    )
    .unwrap();
    for _ in 0..2 {
        init(&conn).unwrap();
        assert_eq!(
            task_retention(&conn).unwrap(),
            TaskRetention {
                ended_tasks_visible_hours: 24,
                ended_tasks_kept_days: 7
            }
        );
    }
    conn.execute(
        "UPDATE admin_settings SET ended_tasks_visible_hours = 500, ended_tasks_kept_days = 0",
        [],
    )
    .unwrap();
    assert_eq!(
        task_retention(&conn).unwrap(),
        TaskRetention {
            ended_tasks_visible_hours: 168,
            ended_tasks_kept_days: 1
        }
    );
    assert!(check(Some(0), "x", TASKS_VISIBLE_HOURS).is_err());
    assert!(check(Some(169), "x", TASKS_VISIBLE_HOURS).is_err());
    assert!(check(Some(91), "x", TASKS_KEPT_DAYS).is_err());
    assert!(check(Some(90), "x", TASKS_KEPT_DAYS).is_ok());
}
