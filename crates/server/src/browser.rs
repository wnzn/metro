//! The agent browser: `browser_*` tools that drive a private browser tab in
//! the Metro desktop app of the person who started the run.
//!
//! - **Whose app.** Always the run's initiator's own desktop app, the one
//!   they signed in to most recently seen (a *browser host*): it claims jobs
//!   with the person's own session (`POST /v1/browser/claim`), shows the tab
//!   in its inspector's Web tab and answers each job. Never the server, a
//!   runner, another person's app or the web app (which never claims). Each
//!   new desktop needs a working bridge (`supported`), not a saved site.
//!   A legacy desktop can still report that it's not configured. If no
//!   ready app is online, the model is told why. Saved sites stay on the
//!   desktop: the server only relays exact origins as needed.
//! - **Permission.** A Space agent gets the tools only when its allowlist
//!   names `browser`. In personal Chat, only while the person's browser
//!   switch is on. Both default on; every call and claim rechecks them.
//! - **Policy (per person).** `off` / `approve` (default; legacy `allow`
//!   also asks) / `public_always` (explicit opt-in), a personal default
//!   plus per-Space overrides. **Local and Private Sites** (0.7.5, default
//!   on, per person with per-Space overrides) lets loopback, private-range,
//!   link-local, `.local`-style and `*.ts.net` hosts follow that policy
//!   exactly like public sites. With it off they need a site saved on the
//!   desktop (which then asks every time) and are otherwise refused with a
//!   reason naming the setting. Approvals are
//!   `browser_approval` / `browser_approval_resolved` run activity events
//!   in the run's conversation; the person decides in their app (the
//!   request reaches it as a job), within 10 minutes.
//! - **Open tabs (0.7.5).** `browser_tabs` lists the person's open tabs
//!   (id, title, origin, who opened it; never page text) and
//!   `browser_use_tab` binds one to the run, following the same policy:
//!   Off refuses, Ask every time shows one approval card per tab and run,
//!   Allow always takes it without asking. The binding is memory-only on
//!   the desktop and ends with the run; the tab stays open.
//! - **Visibility.** `tool_call` shows the address, element ref or the
//!   length of typed text (never the text); `tool_result` a short summary
//!   (title and address, never page text). Page content reaches the model
//!   only in a `<web-data>` block and never becomes history.
//! - **Not SSRF protection.** Private addresses are recognized by their
//!   literal host (IP ranges, `localhost`, local suffixes, one-label names);
//!   Metro doesn't resolve DNS. The app stops unapproved top-level
//!   navigations as it sees them. This isn't network isolation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{post, put};
use axum::{Json, Router};
use rig_core::tool::{DynamicTool, ToolExecutionError, ToolOutput};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, oneshot};

use metro_model_protocol::web_privacy;

use crate::AppState;
use crate::api::{ApiError, ApiResult, JsonBody, db, member_of};
use crate::auth::Human;
use crate::db::{Activity, Addressed, Author, Db, actor, kind, now_ms, short_id};
use crate::tools::truncate;
use crate::web_tools::{ToolNote, WebScope, clean, clean_chars};

/// The allowlist entry that turns every browser tool on for an agent.
pub const BROWSER: &str = "browser";
pub const OPEN: &str = "browser_open";
pub const SNAPSHOT: &str = "browser_snapshot";
pub const CLICK: &str = "browser_click";
pub const TYPE: &str = "browser_type";
pub const CONSOLE: &str = "browser_console";
pub const BACK: &str = "browser_back";
pub const FORWARD: &str = "browser_forward";
/// List the person's open tabs (0.7.5).
pub const TABS: &str = "browser_tabs";
/// Bind one open tab to the run (0.7.5).
pub const USE_TAB: &str = "browser_use_tab";
/// The model-facing tools, in the order they're offered.
pub const TOOLS: [&str; 9] = [
    OPEN, SNAPSHOT, CLICK, TYPE, CONSOLE, BACK, FORWARD, TABS, USE_TAB,
];

/// How long an approval waits for the person.
pub const APPROVAL_TTL: Duration = Duration::from_secs(600);
/// A host that hasn't polled for this long is offline.
pub const ONLINE_WINDOW: Duration = Duration::from_secs(45);
/// How long one claim request waits for a job.
pub const LONG_POLL: Duration = Duration::from_secs(20);
/// How long a queued job waits for its host to claim it.
const CLAIM_TIMEOUT: Duration = Duration::from_secs(15);
/// Jobs waiting for one person's hosts at once.
const MAX_PENDING: usize = 8;
const MAX_URL_BYTES: usize = 2048;
const MAX_TYPE_CHARS: usize = 2_000;
const MAX_TITLE_CHARS: usize = 300;
const MAX_ITEM_CHARS: usize = 160;
const MAX_VALUE_CHARS: usize = 200;
const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_LINKS: usize = 80;
const MAX_FIELDS: usize = 40;
const MAX_BUTTONS: usize = 60;
const MAX_HEADINGS: usize = 40;
const MAX_CONSOLE: usize = 100;
const MAX_CONSOLE_CHARS: usize = 500;
/// Largest answer a host may send (the route's body limit).
pub const MAX_RESULT_BYTES: usize = 256 * 1024;

// ---------------------------------------------------------------------------
// Policy.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Off,
    Approve,
    Allow,
    PublicAlways,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Approve => "approve",
            Mode::Allow => "allow",
            Mode::PublicAlways => "public_always",
        }
    }
    /// Unknown stored text reads as the default.
    fn parse(s: &str) -> Self {
        match s {
            "off" => Mode::Off,
            "allow" => Mode::Allow,
            "public_always" => Mode::PublicAlways,
            _ => Mode::Approve,
        }
    }
}

/// Create the tables. Called from `Db::init`; additive, so a 0.7.0
/// database gains them on first start.
pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS browser_prefs (
             user_id       TEXT PRIMARY KEY,
             personal_chat INTEGER NOT NULL DEFAULT 1,
             mode          TEXT NOT NULL DEFAULT 'approve',
             local_sites   INTEGER NOT NULL DEFAULT 1,
             updated_at    INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS browser_space_policy (
             space_id   TEXT NOT NULL REFERENCES spaces (id),
             user_id    TEXT NOT NULL,
             mode       TEXT NOT NULL,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (space_id, user_id)
         );
         -- 0.7.5: the person's own Local and Private Sites override per Space
         -- (no row inherits).
         CREATE TABLE IF NOT EXISTS browser_space_local (
             space_id    TEXT NOT NULL REFERENCES spaces (id),
             user_id     TEXT NOT NULL,
             local_sites INTEGER NOT NULL,
             updated_at  INTEGER NOT NULL,
             PRIMARY KEY (space_id, user_id)
         );",
    )
}

/// 0.7.5: **Local and Private Sites** is on for everyone once. A database
/// from 0.7.4 or earlier gains the column (default on); the guarded update
/// makes the starting state explicit, and every later choice persists.
pub(crate) fn migrate_local_sites(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let has_column = {
        let mut stmt = tx.prepare("PRAGMA table_info(browser_prefs)")?;
        let names = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        names.iter().any(|n| n == "local_sites")
    };
    if !has_column {
        tx.execute(
            "ALTER TABLE browser_prefs ADD COLUMN local_sites INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
    }
    if tx.execute(
        "INSERT INTO metro_meta (key, value) VALUES ('browser_local_sites_v075', '1')
         ON CONFLICT (key) DO NOTHING",
        [],
    )? == 1
    {
        tx.execute("UPDATE browser_prefs SET local_sites = 1", [])?;
    }
    tx.commit()
}

/// 0.7.2 stored the whole row even for mode-only saves, so a stored off
/// cannot be distinguished from the old default. Enable it once; every
/// subsequent choice persists. Neither account nor Space modes change.
pub(crate) fn migrate_chat_default(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    if tx.execute(
        "INSERT INTO metro_meta (key, value) VALUES ('browser_chat_default_v073', '1')
         ON CONFLICT (key) DO NOTHING",
        [],
    )? == 1
    {
        tx.execute(
            "UPDATE browser_prefs SET personal_chat = 1 WHERE personal_chat = 0",
            [],
        )?;
    }
    tx.commit()
}

/// The person left or was removed: their override there goes too.
pub(crate) fn member_removed(tx: &Connection, space_id: &str, user: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM browser_space_policy WHERE space_id = ?1 AND user_id = ?2",
        params![space_id, user],
    )?;
    tx.execute(
        "DELETE FROM browser_space_local WHERE space_id = ?1 AND user_id = ?2",
        params![space_id, user],
    )?;
    Ok(())
}

/// The Space is being deleted, in its transaction.
pub(crate) fn space_deleted(tx: &Connection, space_id: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM browser_space_policy WHERE space_id = ?1",
        [space_id],
    )?;
    tx.execute(
        "DELETE FROM browser_space_local WHERE space_id = ?1",
        [space_id],
    )?;
    Ok(())
}

/// Whether **Local and Private Sites** is on for `user`'s own default
/// (on unless they turned it off).
pub fn local_default_in(conn: &Connection, user: &str) -> rusqlite::Result<bool> {
    Ok(conn
        .query_row(
            "SELECT local_sites FROM browser_prefs WHERE user_id = ?1",
            [user],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .is_none_or(|v| v != 0))
}

/// What applies to `user`'s runs in `space` (`None`: their personal Chat):
/// their Space override, else their default.
pub fn local_in(conn: &Connection, user: &str, space: Option<&str>) -> rusqlite::Result<bool> {
    if let Some(space) = space
        && let Some(v) = conn
            .query_row(
                "SELECT local_sites FROM browser_space_local WHERE space_id = ?1 AND user_id = ?2",
                params![space, user],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
    {
        return Ok(v != 0);
    }
    local_default_in(conn, user)
}

fn set_local_default(conn: &Connection, user: &str, on: bool) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO browser_prefs (user_id, personal_chat, mode, local_sites, updated_at)
         VALUES (?1, 1, 'approve', ?2, ?3)
         ON CONFLICT (user_id) DO UPDATE SET local_sites = excluded.local_sites,
             updated_at = excluded.updated_at",
        params![user, on as i64, now_ms()],
    )?;
    Ok(())
}

/// `(personal_chat, default mode)` of `user`.
pub fn prefs_in(conn: &Connection, user: &str) -> rusqlite::Result<(bool, Mode)> {
    Ok(conn
        .query_row(
            "SELECT personal_chat, mode FROM browser_prefs WHERE user_id = ?1",
            [user],
            |r| {
                Ok((
                    r.get::<_, i64>(0)? != 0,
                    Mode::parse(&r.get::<_, String>(1)?),
                ))
            },
        )
        .optional()?
        .unwrap_or((true, Mode::Approve)))
}

/// `user`'s own override in `space`, if any.
fn override_in(conn: &Connection, user: &str, space: &str) -> rusqlite::Result<Option<Mode>> {
    conn.query_row(
        "SELECT mode FROM browser_space_policy WHERE space_id = ?1 AND user_id = ?2",
        params![space, user],
        |r| Ok(Mode::parse(&r.get::<_, String>(0)?)),
    )
    .optional()
}

/// What applies to `user`'s runs in `space` (`None`: their personal Chat).
pub fn mode_in(conn: &Connection, user: &str, space: Option<&str>) -> rusqlite::Result<Mode> {
    if let Some(space) = space
        && let Some(m) = override_in(conn, user, space)?
    {
        return Ok(m);
    }
    Ok(prefs_in(conn, user)?.1)
}

fn set_prefs(conn: &Connection, user: &str, chat: bool, mode: Mode) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO browser_prefs (user_id, personal_chat, mode, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (user_id) DO UPDATE SET personal_chat = excluded.personal_chat,
             mode = excluded.mode, updated_at = excluded.updated_at",
        params![user, chat as i64, mode.as_str(), now_ms()],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Who may use it, rechecked on every call and claim.

#[derive(Clone, Debug)]
pub(crate) struct Grant {
    pub(crate) user: String,
    pub(crate) space: Option<String>,
    pub(crate) agent_id: Option<String>,
}

impl Grant {
    fn check_job(
        &self,
        conn: &Connection,
        public_always: bool,
    ) -> anyhow::Result<Result<Mode, String>> {
        Ok(match self.check(conn)? {
            Ok(mode) if public_always && mode != Mode::PublicAlways => Err(format!(
                "the requester no longer allows public HTTPS browsing without asking in {SETTINGS}"
            )),
            result => result,
        })
    }

    /// The mode in force, or why the browser can't be used now.
    pub(crate) fn check(&self, conn: &Connection) -> anyhow::Result<Result<Mode, String>> {
        if self.user.is_empty() {
            return Ok(Err("this run has no person behind it".to_owned()));
        }
        match &self.space {
            Some(space) => {
                if !crate::providers::store::is_member(conn, space, &self.user)? {
                    return Ok(Err(
                        "the person who started this run is no longer a member of the Space"
                            .to_owned(),
                    ));
                }
                let allows = match &self.agent_id {
                    Some(agent) => crate::space_agents::get_in(conn, space, agent)?
                        .is_some_and(|a| a.allows(BROWSER)),
                    None => false,
                };
                if !allows {
                    return Ok(Err(format!(
                        "the Space owner no longer lets this agent use the browser. Ask the owner to enable Browse in Web in Space settings → Agents. Browser policy: {SETTINGS}"
                    )));
                }
            }
            None => {
                if !prefs_in(conn, &self.user)?.0 {
                    return Ok(Err(format!(
                        "the browser was turned off for this personal Chat. The requester can enable it in {SETTINGS}"
                    )));
                }
            }
        }
        Ok(match mode_in(conn, &self.user, self.space.as_deref())? {
            Mode::Off => Err(format!(
                "the requester turned their browser off. They can choose Ask every time or Allow always in {SETTINGS}, including any Space override"
            )),
            m => Ok(m),
        })
    }
}

// ---------------------------------------------------------------------------
// The relay to people's desktop apps (memory only).

/// Why a relayed browser job failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostError {
    /// No host of the person polled recently.
    Offline,
    /// The person's app is online but has no development sites set up.
    NoSites,
    /// The person's app is online but can't run the browser there.
    Unsupported,
    QueueFull,
    NotClaimed,
    TimedOut,
    /// The permission went away (fixed text).
    Revoked(String),
    /// The app answered with one of its codes (see [`host_error_text`]).
    App(String),
    BadResponse,
}

struct Job {
    seq: u64,
    user: String,
    host: String,
    op: &'static str,
    request: Option<Value>,
    claimed: bool,
    grant: Grant,
    public_always: bool,
    tx: Option<oneshot::Sender<Result<Value, HostError>>>,
}

#[derive(Default)]
struct Inner {
    seq: u64,
    runs: HashMap<String, std::collections::HashSet<String>>,
    /// user → host → (last poll, what its latest claim said).
    hosts: HashMap<String, HashMap<String, (Instant, HostSetup)>>,
    jobs: HashMap<String, Job>,
    wake: HashMap<String, Arc<Notify>>,
}

/// Browser hosts and their jobs.
#[derive(Clone, Default)]
pub struct Hosts {
    inner: Arc<Mutex<Inner>>,
}

/// What a claim says about its app. Older apps omit both fields; they
/// claimed only when configured and able, so each defaults to `true`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostSetup {
    /// It has at least one development site set up.
    pub configured: bool,
    /// It can show and drive web pages on that computer.
    pub supported: bool,
    /// Newer desktops can enforce automatic public-only grants.
    pub public_always: bool,
    /// 0.7.5 desktops follow the person's **Local and Private Sites**
    /// setting (no saved site needed, and Allow always covers them); older
    /// ones treat private origins as before.
    pub local_sites: bool,
}

impl HostSetup {
    pub const READY: Self = Self {
        configured: true,
        supported: true,
        public_always: false,
        local_sites: false,
    };
    fn ready(self) -> bool {
        self.configured && self.supported
    }
}

/// The person's apps that polled recently, best first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostStatus {
    /// The most recently seen app that can browse.
    Ready(String),
    /// An app that could browse is online but has no development sites.
    NoSites,
    /// Only apps that can't run the browser are online.
    Unsupported,
    /// No app online.
    None,
}

/// The job a host claimed.
#[derive(Debug, Serialize)]
pub struct Claimed {
    pub id: String,
    pub op: &'static str,
    pub request: Value,
}

pub fn is_host_id(id: &str) -> bool {
    id.strip_prefix("bh_").is_some_and(|rest| {
        rest.len() == 32
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn is_job_id(id: &str) -> bool {
    id.strip_prefix("bj_").is_some_and(|rest| {
        rest.len() == 32
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Removes a job that is still pending when its caller goes away.
struct JobGuard {
    hosts: Hosts,
    id: String,
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        self.hosts.lock().jobs.remove(&self.id);
    }
}

impl Hosts {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn wake_of(&self, user: &str) -> Arc<Notify> {
        self.lock()
            .wake
            .entry(user.to_owned())
            .or_insert_with(|| Arc::new(Notify::new()))
            .clone()
    }

    /// `user`'s most recently seen online host with development sites set
    /// up.
    pub fn online_host(&self, user: &str) -> Option<String> {
        match self.status(user) {
            HostStatus::Ready(h) => Some(h),
            _ => None,
        }
    }

    /// The best of `user`'s online apps: ready, then able but without
    /// sites, then unable, then none.
    pub fn status(&self, user: &str) -> HostStatus {
        let inner = self.lock();
        let Some(hosts) = inner.hosts.get(user) else {
            return HostStatus::None;
        };
        let online = || {
            hosts
                .iter()
                .filter(|(_, (seen, _))| seen.elapsed() < ONLINE_WINDOW)
        };
        if let Some((h, _)) = online()
            .filter(|(_, (_, setup))| setup.ready())
            .max_by_key(|(_, (seen, _))| *seen)
        {
            return HostStatus::Ready(h.clone());
        }
        if online().any(|(_, (_, setup))| setup.supported) {
            HostStatus::NoSites
        } else if online().next().is_some() {
            HostStatus::Unsupported
        } else {
            HostStatus::None
        }
    }

    /// `Ok` when `host` is online with sites set up, else why not.
    fn ready(&self, user: &str, host: &str) -> Result<(), HostError> {
        Self::ready_in(&self.lock(), user, host)
    }

    fn ready_in(inner: &Inner, user: &str, host: &str) -> Result<(), HostError> {
        match inner.hosts.get(user).and_then(|h| h.get(host)) {
            None => Err(HostError::Offline),
            Some((seen, _)) if seen.elapsed() >= ONLINE_WINDOW => Err(HostError::Offline),
            Some((_, setup)) if !setup.supported => Err(HostError::Unsupported),
            Some((_, setup)) if !setup.configured => Err(HostError::NoSites),
            Some(_) => Ok(()),
        }
    }

    /// A claim arrived: record when and what it said about its app. Only a
    /// claim's entry sets `setup`; a change wakes the host's older polls so
    /// they end instead of acting on the old setup. A host that can't
    /// browse never claims, so its queued jobs fail now, in the same lock
    /// (a dispatch checks readiness under it too).
    fn seen(&self, user: &str, host: &str, setup: HostSetup) {
        let (changed, dropped) = {
            let mut inner = self.lock();
            let hosts = inner.hosts.entry(user.to_owned()).or_default();
            hosts.retain(|_, (seen, _)| seen.elapsed() < ONLINE_WINDOW * 4);
            let changed = hosts
                .insert(host.to_owned(), (Instant::now(), setup))
                .is_some_and(|(_, was)| was != setup);
            // Failed jobs leave the queue in this lock, so no later poll
            // (of this host, ready again) can claim one.
            let dropped: Vec<_> = if setup.ready() {
                Vec::new()
            } else {
                let ids: Vec<String> = inner
                    .jobs
                    .iter()
                    .filter(|(_, j)| !j.claimed && j.user == user && j.host == host)
                    .map(|(id, _)| id.clone())
                    .collect();
                ids.iter()
                    .filter_map(|id| inner.jobs.remove(id))
                    .filter_map(|mut j| j.tx.take())
                    .collect()
            };
            (changed, dropped)
        };
        let why = if setup.supported {
            HostError::NoSites
        } else {
            HostError::Unsupported
        };
        for tx in dropped {
            let _ = tx.send(Err(why.clone()));
        }
        if changed {
            self.wake_of(user).notify_waiters();
        }
    }

    /// What `host` said at its latest claim's entry.
    fn setup(&self, user: &str, host: &str) -> Option<HostSetup> {
        self.lock()
            .hosts
            .get(user)
            .and_then(|h| h.get(host))
            .map(|(_, c)| *c)
    }

    /// Take the oldest unclaimed job of `(user, host)`, marked claimed, for
    /// a poll that said `setup`: only if that is ready and still the host's
    /// latest setup, checked in the same lock.
    fn take(
        &self,
        user: &str,
        host: &str,
        setup: HostSetup,
    ) -> Option<(String, &'static str, Value, Grant, bool)> {
        let mut inner = self.lock();
        let current = inner
            .hosts
            .get(user)
            .and_then(|h| h.get(host))
            .map(|(_, s)| *s);
        if !setup.ready() || current != Some(setup) {
            return None;
        }
        let id = inner
            .jobs
            .iter()
            .filter(|(_, j)| !j.claimed && j.tx.is_some() && j.user == user && j.host == host)
            .min_by_key(|(_, j)| j.seq)
            .map(|(id, _)| id.clone())?;
        let job = inner.jobs.get_mut(&id)?;
        job.claimed = true;
        let request = job.request.take().unwrap_or(Value::Null);
        Some((id, job.op, request, job.grant.clone(), job.public_always))
    }

    fn finish(&self, id: &str, outcome: Result<Value, HostError>) -> bool {
        let tx = self.lock().jobs.get_mut(id).and_then(|j| j.tx.take());
        match tx {
            Some(tx) => {
                let _ = tx.send(outcome);
                true
            }
            None => false,
        }
    }

    /// One claim by `user`'s host `host`: a job whose permission still
    /// holds, or `None` after `wait`. A host without development sites set
    /// up or unable to browse counts as online but never gets a job.
    pub async fn claim(
        &self,
        db: &Db,
        user: &str,
        host: &str,
        setup: HostSetup,
        wait: Duration,
    ) -> Option<Claimed> {
        let wake = self.wake_of(user);
        let deadline = tokio::time::Instant::now() + wait;
        self.seen(user, host, setup);
        loop {
            let notified = wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            // A newer claim of this host changed the setting: this poll is
            // stale and ends without touching it.
            if self.setup(user, host) != Some(setup) {
                return None;
            }
            while let Some((id, op, request, grant, public_always)) = self.take(user, host, setup) {
                match db
                    .call(move |db| grant.check_job(&db.lock(), public_always))
                    .await
                {
                    // A newer claim said this app can't browse any more while
                    // the permission was checked: the job fails, undelivered.
                    Ok(Ok(_)) if self.setup(user, host) != Some(setup) => {
                        let why = match self.setup(user, host) {
                            Some(s) if !s.supported => HostError::Unsupported,
                            _ => HostError::NoSites,
                        };
                        self.finish(&id, Err(why));
                        return None;
                    }
                    Ok(Ok(_)) => return Some(Claimed { id, op, request }),
                    Ok(Err(why)) => {
                        self.finish(&id, Err(HostError::Revoked(why)));
                    }
                    Err(e) => {
                        tracing::error!(error = %format!("{e:#}"), "checking a browser job");
                        self.finish(&id, Err(HostError::Revoked("internal error".to_owned())));
                    }
                }
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                self.touch(user, host);
                return None;
            }
        }
    }

    /// The host's answer to job `id`. `Err` is the HTTP refusal.
    pub async fn complete(
        &self,
        db: &Db,
        user: &str,
        host: &str,
        id: &str,
        outcome: Result<Value, String>,
    ) -> Result<(), StatusCode> {
        let (grant, public_always) = {
            let inner = self.lock();
            match inner.jobs.get(id) {
                None => return Err(StatusCode::GONE),
                Some(j) if j.user != user || j.host != host => return Err(StatusCode::NOT_FOUND),
                Some(j) if !j.claimed => return Err(StatusCode::CONFLICT),
                Some(j) => (j.grant.clone(), j.public_always),
            }
        };
        self.touch(user, host);
        // The answer reaches the run only while the permission holds.
        let checked = db
            .call(move |db| grant.check_job(&db.lock(), public_always))
            .await;
        let outcome = match checked {
            Ok(Ok(_)) => outcome.map_err(|code| HostError::App(error_code(&code).to_owned())),
            Ok(Err(why)) => Err(HostError::Revoked(why)),
            Err(_) => Err(HostError::Revoked("internal error".to_owned())),
        };
        if self.finish(id, outcome) {
            Ok(())
        } else {
            Err(StatusCode::GONE)
        }
    }

    /// Refresh `host`'s last poll, keeping what it said about its sites.
    fn touch(&self, user: &str, host: &str) {
        if let Some((seen, _)) = self
            .lock()
            .hosts
            .get_mut(user)
            .and_then(|h| h.get_mut(host))
        {
            *seen = Instant::now();
        }
    }

    /// Queue `op` for `host` and wait for its answer.
    pub(crate) async fn dispatch(
        &self,
        grant: &Grant,
        host: &str,
        op: &'static str,
        request: Value,
        run_timeout: Duration,
    ) -> Result<Value, HostError> {
        let id = format!("bj_{}", uuid::Uuid::new_v4().simple());
        let public_always = request.get("public_always").is_some();
        let (tx, mut rx) = oneshot::channel();
        {
            let mut inner = self.lock();
            Self::ready_in(&inner, &grant.user, host)?;
            let pending = inner.jobs.values().filter(|j| j.user == grant.user).count();
            if pending >= MAX_PENDING {
                return Err(HostError::QueueFull);
            }
            inner.seq += 1;
            let seq = inner.seq;
            inner.jobs.insert(
                id.clone(),
                Job {
                    seq,
                    user: grant.user.clone(),
                    host: host.to_owned(),
                    op,
                    request: Some(request),
                    claimed: false,
                    grant: grant.clone(),
                    public_always,
                    tx: Some(tx),
                },
            );
        }
        let _guard = JobGuard {
            hosts: self.clone(),
            id: id.clone(),
        };
        self.wake_of(&grant.user).notify_waiters();
        let claimed = tokio::select! {
            r = &mut rx => return r.unwrap_or(Err(HostError::TimedOut)),
            () = tokio::time::sleep(CLAIM_TIMEOUT) => {
                // Decide and withdraw in one lock: an unclaimed job leaves
                // the queue here, so no poll can take it after the run was
                // told it wasn't claimed.
                let mut inner = self.lock();
                let claimed = inner.jobs.get(&id).is_some_and(|j| j.claimed);
                if !claimed {
                    inner.jobs.remove(&id);
                }
                claimed
            }
        };
        if !claimed {
            return Err(HostError::NotClaimed);
        }
        match tokio::time::timeout(run_timeout, rx).await {
            Ok(r) => r.unwrap_or(Err(HostError::TimedOut)),
            // The app took a click or type and never answered: it may have
            // happened, so the model is told so, not that it couldn't run.
            Err(_) if matches!(op, "click" | "type") => {
                Err(HostError::App("action_uncertain".into()))
            }
            Err(_) => Err(HostError::TimedOut),
        }
    }
}

/// The app's failure codes; anything else reads as `failed`.
pub const APP_ERRORS: [&str; 19] = [
    "taken_over",
    "closed",
    "no_page",
    "unknown_ref",
    "not_editable",
    "credential_field",
    "timeout",
    "script_failed",
    "unavailable",
    "navigation_failed",
    "hidden",
    // 0.7.5: an open tab that isn't there, is another agent's, or has no page.
    "no_tab",
    "tab_in_use",
    "lent_tab",
    "busy",
    // A click or type whose outcome the app couldn't confirm (not a timeout).
    "action_uncertain",
    "private_not_configured",
    "policy_changed",
    "policy_unverified",
];

fn error_code(code: &str) -> &'static str {
    APP_ERRORS
        .iter()
        .find(|c| **c == code.trim())
        .copied()
        .unwrap_or("failed")
}

// ---------------------------------------------------------------------------
// Addresses.

/// A checked address: normalized URL, origin and whether its host is
/// private (loopback, LAN, link-local, local names).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub url: String,
    pub origin: String,
    pub private: bool,
}

/// Check an address the model wants opened: https, or http on a private
/// address (a local dev server), at most 2048 bytes, no user name or
/// password.
pub fn check_address(raw: &str) -> Result<Address, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_URL_BYTES || raw.chars().any(char::is_control) {
        return Err(format!("a URL must be 1..={MAX_URL_BYTES} bytes"));
    }
    let url = url::Url::parse(raw).map_err(|_| "that is not a valid URL".to_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https pages can be opened".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URLs with a user name or password can't be opened".to_owned());
    }
    // Local and private: loopback, private ranges, local names and Tailscale
    // (`*.ts.net`, which resolve to private addresses). Plain http is fine
    // there; the person's Local and Private Sites setting decides the rest.
    let private = private_address_host(&url).ok_or_else(|| "that URL has no host".to_owned())?
        || url
            .domain()
            .is_some_and(|d| d.trim_end_matches('.').ends_with(".ts.net"));
    if url.scheme() == "http" && !private {
        return Err("only https pages, or http on a private address, can be opened".to_owned());
    }
    let out = url.to_string();
    if out.len() > MAX_URL_BYTES {
        return Err(format!("a URL must be 1..={MAX_URL_BYTES} bytes"));
    }
    Ok(Address {
        url: out,
        origin: url.origin().ascii_serialization(),
        private,
    })
}

fn private_address_host(url: &url::Url) -> Option<bool> {
    Some(match url.host()? {
        url::Host::Ipv4(ip) => web_privacy::private_ipv4(ip),
        url::Host::Ipv6(ip) => web_privacy::private_ipv6(ip),
        url::Host::Domain(d) => web_privacy::private_name(&d.to_ascii_lowercase()),
    })
}

/// Same typed-address normalization as the Web tab, with the server's
/// existing bounds and URL checks. Never applied to reported page URLs.
fn address_from_input(text: &str) -> Result<Address, String> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_URL_BYTES {
        return check_address(text);
    }
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("that is not a valid URL".to_owned());
    }
    let explicit = text.split_once("://").is_some_and(|(scheme, _)| {
        let mut bytes = scheme.bytes();
        bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
            && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    });
    if explicit {
        return check_address(text);
    }
    let https = format!("https://{text}");
    let url = url::Url::parse(&https).map_err(|_| "that is not a valid URL".to_owned())?;
    if private_address_host(&url) == Some(true) {
        check_address(&format!("http://{text}"))
    } else {
        check_address(&https)
    }
}

/// A URL a host reported: http(s) and bounded, else dropped.
fn reported_url(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    let u = url::Url::parse(s).ok()?;
    (matches!(u.scheme(), "http" | "https") && s.len() <= MAX_URL_BYTES).then(|| u.to_string())
}

fn is_ref(s: &str) -> bool {
    s.len() <= 8
        && s.strip_prefix('e')
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

// ---------------------------------------------------------------------------
// Model-facing tools.

pub fn definitions() -> Vec<(&'static str, String, Value)> {
    let none = json!({"type": "object", "additionalProperties": false, "properties": {}});
    let element = |extra: Value| {
        let mut props = json!({"ref": {"type": "string", "description": "Ref from the latest browser_snapshot."}});
        if let (Some(p), Some(e)) = (props.as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        props
    };
    vec![
        (
            OPEN,
            "Open a page by URL in the agent's tab.".to_owned(),
            json!({"type": "object", "additionalProperties": false, "required": ["url"],
                   "properties": {"url": {"type": "string"}}}),
        ),
        (
            SNAPSHOT,
            "Read the current URL, title, visible text, headings, links, form fields and buttons. \
             Returns element refs (e.g. e12)."
                .to_owned(),
            none.clone(),
        ),
        (
            CLICK,
            "Click an element by ref.".to_owned(),
            json!({"type": "object", "additionalProperties": false, "required": ["ref"],
                   "properties": element(json!({}))}),
        ),
        (
            TYPE,
            "Type text into a form field by ref (replacing its value); submit: true presses Enter \
             after."
                .to_owned(),
            json!({"type": "object", "additionalProperties": false, "required": ["ref", "text"],
            "properties": element(json!({
                "text": {"type": "string", "description": "At most 2000 characters."},
                "submit": {"type": "boolean"}
            }))}),
        ),
        (
            CONSOLE,
            "The tab's console messages and uncaught errors since the page opened (newest 100)."
                .to_owned(),
            none.clone(),
        ),
        (
            BACK,
            "Go back in the tab's history.".to_owned(),
            none.clone(),
        ),
        (
            FORWARD,
            "Go forward in the tab's history.".to_owned(),
            none.clone(),
        ),
        (
            TABS,
            "List the requester's open browser tabs: id, title, address and who opened each. \
             Never page text."
                .to_owned(),
            none,
        ),
        (
            USE_TAB,
            "Use one of the requester's open tabs (from browser_tabs) for this run, so the other \
             browser tools act on it. It follows their browser policy and may ask them first. \
             The tab stays open when the run ends."
                .to_owned(),
            json!({"type": "object", "additionalProperties": false, "required": ["tab"],
                   "properties": {"tab": {"type": "string", "description": "Tab id from browser_tabs, like t3."}}}),
        ),
    ]
}

/// One accepted call: the host operation, its request and the `tool_call`
/// text, plus the address it opens (for approvals).
#[derive(Debug, PartialEq)]
pub struct Call {
    pub op: &'static str,
    pub request: Value,
    pub text: String,
    pub address: Option<Address>,
    /// `browser_use_tab`: the tab asked for (its address comes from the
    /// tab list, so `address` is `None` until then).
    pub tab: Option<String>,
}

fn is_tab_id(s: &str) -> bool {
    s.len() <= 10
        && s.strip_prefix('t')
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

fn object(args: &Value) -> Result<&Map<String, Value>, String> {
    args.as_object()
        .ok_or_else(|| "arguments must be a JSON object".to_owned())
}

fn only(obj: &Map<String, Value>, known: &[&str]) -> Result<(), String> {
    match obj.keys().find(|k| !known.contains(&k.as_str())) {
        Some(_) => Err("an unknown argument was given".to_owned()),
        None => Ok(()),
    }
}

fn element_ref(obj: &Map<String, Value>) -> Result<String, String> {
    obj.get("ref")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|r| is_ref(r))
        .map(str::to_owned)
        .ok_or_else(|| "`ref` must be an element ref from browser_snapshot, like e12".to_owned())
}

/// Check the model's arguments for `tool`.
pub fn parse_call(tool: &str, args: &Value) -> Result<Call, String> {
    let obj = object(args)?;
    let simple = |op: &'static str| -> Result<Call, String> {
        only(obj, &[])?;
        Ok(Call {
            op,
            request: json!({"v": 1}),
            text: tool.to_owned(),
            address: None,
            tab: None,
        })
    };
    match tool {
        OPEN => {
            only(obj, &["url"])?;
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| "`url` is required and must be a string".to_owned())?;
            let a = address_from_input(url)?;
            Ok(Call {
                op: "open",
                request: json!({"v": 1, "url": a.url}),
                text: format!("{OPEN} {}", a.url),
                address: Some(a),
                tab: None,
            })
        }
        SNAPSHOT => simple("snapshot"),
        TABS => simple("tabs"),
        USE_TAB => {
            only(obj, &["tab"])?;
            let tab = obj
                .get("tab")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| is_tab_id(t))
                .ok_or_else(|| "`tab` must be a tab id from browser_tabs, like t3".to_owned())?
                .to_owned();
            Ok(Call {
                op: "use_tab",
                request: json!({"v": 1, "tab": tab}),
                text: format!("{USE_TAB} {tab}"),
                address: None,
                tab: Some(tab),
            })
        }
        CONSOLE => simple("console"),
        BACK => simple("back"),
        FORWARD => simple("forward"),
        CLICK => {
            only(obj, &["ref"])?;
            let r = element_ref(obj)?;
            Ok(Call {
                op: "click",
                request: json!({"v": 1, "ref": r}),
                text: format!("{CLICK} {r}"),
                address: None,
                tab: None,
            })
        }
        TYPE => {
            only(obj, &["ref", "text", "submit"])?;
            let r = element_ref(obj)?;
            let text = obj
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "`text` is required and must be a string".to_owned())?;
            let n = text.chars().count();
            if n > MAX_TYPE_CHARS || text.chars().any(|c| c.is_control() && c != '\n') {
                return Err(format!(
                    "`text` must be at most {MAX_TYPE_CHARS} characters without control characters"
                ));
            }
            let submit = match obj.get("submit") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err("`submit` must be true or false".to_owned()),
            };
            // The typed text never goes into shared activity.
            Ok(Call {
                op: "type",
                request: json!({"v": 1, "ref": r, "text": text, "submit": submit}),
                text: format!(
                    "{TYPE} {r} ({n} character{}{})",
                    if n == 1 { "" } else { "s" },
                    if submit { ", then Enter" } else { "" }
                ),
                address: None,
                tab: None,
            })
        }
        _ => Err("not a browser tool".to_owned()),
    }
}

// ---------------------------------------------------------------------------
// Answers.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub r#ref: Option<String>,
    pub text: String,
    pub extra: Option<String>,
}

/// Who an open tab belongs to, as the desktop reports it for one run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabOwner {
    /// The person's own tab.
    Person,
    /// Already bound to (or opened by) this run.
    ThisRun,
    /// Driven by another agent's run.
    Agent,
}

/// One open tab: never page text, only what the tab strip shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabInfo {
    pub id: String,
    pub title: String,
    /// The tab's exact origin, empty for a blank tab.
    pub origin: String,
    pub owner: TabOwner,
    /// The other agent's name, for [`TabOwner::Agent`].
    pub agent: Option<String>,
    /// The tab the person is looking at.
    pub selected: bool,
    /// Withheld from the model: the title of a tab the person opened and
    /// hasn't approved for this run (unless Allow always).
    pub title_hidden: bool,
    /// Withheld from the model: a local or private address while Local and
    /// Private Sites is off (or couldn't be read).
    pub origin_hidden: bool,
}

/// A host's answer, checked and bounded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// `browser_tabs`.
    pub tabs: Vec<TabInfo>,
    pub url: Option<String>,
    pub title: Option<String>,
    /// A navigation the app stopped: `(url, reason)`, reason `private` or
    /// `scheme`.
    pub blocked: Option<(String, String)>,
    pub text: Option<String>,
    pub truncated: bool,
    pub headings: Vec<Item>,
    pub links: Vec<Item>,
    pub fields: Vec<Item>,
    pub buttons: Vec<Item>,
    /// `(level, text)`.
    pub console: Vec<(String, String)>,
    pub dropped: u64,
}

fn items(v: Option<&Value>, max: usize, extra: &str, url: bool) -> Result<Vec<Item>, String> {
    let list = match v {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err("a list must be an array".to_owned()),
    };
    if list.len() > max {
        return Err("too many items".to_owned());
    }
    let mut out = Vec::new();
    for i in list {
        let i = object(i)?;
        let r = i.get("ref").and_then(Value::as_str).filter(|r| is_ref(r));
        let text = clean_chars(
            i.get("text").and_then(Value::as_str).unwrap_or(""),
            MAX_ITEM_CHARS,
        );
        let extra = if url {
            reported_url(i.get(extra))
        } else {
            i.get(extra)
                .and_then(Value::as_str)
                .map(|s| clean_chars(s, MAX_VALUE_CHARS))
                .filter(|s| !s.is_empty())
        };
        out.push(Item {
            r#ref: r.map(str::to_owned),
            text,
            extra,
        });
    }
    Ok(out)
}

/// The tabs a host listed. No count limit: the answer's size bound applies.
fn tab_list(v: Option<&Value>) -> Result<Answer, String> {
    let empty = Vec::new();
    let list = match v {
        None | Some(Value::Null) => &empty,
        Some(Value::Array(a)) => a,
        Some(_) => return Err("`tabs` must be an array".to_owned()),
    };
    let mut seen = std::collections::HashSet::new();
    let mut tabs = Vec::new();
    for t in list {
        let t = object(t)?;
        let id = t
            .get("id")
            .and_then(Value::as_str)
            .filter(|i| is_tab_id(i))
            .ok_or_else(|| "a tab needs an id".to_owned())?;
        if !seen.insert(id.to_owned()) {
            return Err("a tab id repeated".to_owned());
        }
        let owner = match t.get("owner").and_then(Value::as_str) {
            Some("person") => TabOwner::Person,
            Some("this_run") => TabOwner::ThisRun,
            Some("agent") => TabOwner::Agent,
            _ => return Err("unknown tab owner".to_owned()),
        };
        // The origin only, never a path or query: derived from the URL the
        // host reported.
        let origin = t
            .get("origin")
            .and_then(Value::as_str)
            .filter(|o| !o.is_empty())
            .and_then(|o| url::Url::parse(o).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        tabs.push(TabInfo {
            id: id.to_owned(),
            title: clean_chars(
                t.get("title").and_then(Value::as_str).unwrap_or(""),
                MAX_ITEM_CHARS,
            ),
            origin,
            owner,
            agent: t
                .get("agent")
                .and_then(Value::as_str)
                .map(|a| clean_chars(a, 64))
                .filter(|a| !a.is_empty()),
            selected: t.get("selected") == Some(&Value::Bool(true)),
            title_hidden: false,
            origin_hidden: false,
        });
    }
    Ok(Answer {
        tabs,
        ..Answer::default()
    })
}

/// Check and bound a host's answer to `op`.
pub fn normalize(op: &str, v: &Value) -> Result<Answer, String> {
    if metro_model_protocol::json_len(v) > MAX_RESULT_BYTES {
        return Err("the answer is too large".to_owned());
    }
    let obj = object(v)?;
    if obj.get("v") != Some(&json!(1)) {
        return Err("unsupported answer version".to_owned());
    }
    if matches!(op, "click" | "type") {
        // An action acknowledges completion, not a read of its destination.
        return Ok(Answer::default());
    }
    if op == "tabs" {
        return tab_list(obj.get("tabs"));
    }
    let mut a = Answer {
        url: reported_url(obj.get("url")),
        title: obj
            .get("title")
            .and_then(Value::as_str)
            .map(|t| clean_chars(t, MAX_TITLE_CHARS))
            .filter(|t| !t.is_empty()),
        ..Answer::default()
    };
    if let Some(b) = obj.get("blocked").filter(|b| !b.is_null()) {
        let b = object(b)?;
        let reason = match b.get("reason").and_then(Value::as_str) {
            Some("private") => "private", // older hosts
            Some("origin") => "origin",
            Some("scheme") => "scheme",
            _ => return Err("unknown block reason".to_owned()),
        };
        let url = b
            .get("url")
            .and_then(Value::as_str)
            .map(|u| clean_chars(u, MAX_URL_BYTES))
            .unwrap_or_default();
        a.blocked = Some((url, reason.to_owned()));
    }
    match op {
        "snapshot" => {
            let (text, cut) = clean(
                obj.get("text").and_then(Value::as_str).unwrap_or(""),
                MAX_TEXT_BYTES,
            );
            a.text = Some(text);
            a.truncated = cut || obj.get("truncated") == Some(&Value::Bool(true));
            a.headings = items(obj.get("headings"), MAX_HEADINGS, "level", false)?;
            a.links = items(obj.get("links"), MAX_LINKS, "url", true)?;
            a.fields = items(obj.get("fields"), MAX_FIELDS, "value", false)?;
            a.buttons = items(obj.get("buttons"), MAX_BUTTONS, "", false)?;
        }
        "console" => {
            let list = match obj.get("entries") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(l)) => l.clone(),
                Some(_) => return Err("`entries` must be an array".to_owned()),
            };
            if list.len() > MAX_CONSOLE {
                return Err("too many console entries".to_owned());
            }
            for e in &list {
                let e = object(e)?;
                let level = e
                    .get("level")
                    .and_then(Value::as_str)
                    .filter(|l| ["log", "info", "warn", "error", "debug", "exception"].contains(l))
                    .unwrap_or("log");
                let (text, _) = clean(
                    e.get("text").and_then(Value::as_str).unwrap_or(""),
                    MAX_CONSOLE_CHARS,
                );
                a.console.push((level.to_owned(), text));
            }
            a.dropped = obj.get("dropped").and_then(Value::as_u64).unwrap_or(0);
        }
        _ => {}
    }
    Ok(a)
}

fn page_line(a: &Answer) -> String {
    match (&a.title, &a.url) {
        (Some(t), Some(u)) => format!("{t} — {u}"),
        (None, Some(u)) => u.clone(),
        (Some(t), None) => t.clone(),
        (None, None) => "no page".to_owned(),
    }
}

/// The `tool_result` text: never page text, console text or typed text.
pub fn summary(tool: &str, a: &Answer) -> String {
    let mut s = match tool {
        OPEN => format!("{tool}: {}", a.url.as_deref().unwrap_or("no page")),
        SNAPSHOT => format!(
            "{tool}: {} ({} link{}, {} field{}, {} button{})",
            page_line(a),
            a.links.len(),
            if a.links.len() == 1 { "" } else { "s" },
            a.fields.len(),
            if a.fields.len() == 1 { "" } else { "s" },
            a.buttons.len(),
            if a.buttons.len() == 1 { "" } else { "s" },
        ),
        CONSOLE => {
            let errors = a
                .console
                .iter()
                .filter(|(l, _)| l == "error" || l == "exception")
                .count();
            format!(
                "{tool}: {} entr{}, {errors} error{}",
                a.console.len(),
                if a.console.len() == 1 { "y" } else { "ies" },
                if errors == 1 { "" } else { "s" }
            )
        }
        CLICK | TYPE => format!("{tool}: action completed"),
        TABS => format!(
            "{tool}: {} open tab{}",
            a.tabs.len(),
            if a.tabs.len() == 1 { "" } else { "s" }
        ),
        _ => format!("{tool}: {}", page_line(a)),
    };
    if let Some((u, reason)) = &a.blocked {
        s.push_str(&format!(
            "\nStopped {}: {u}",
            if reason == "origin" {
                "a page outside the authorized origins"
            } else if reason == "private" {
                "a private address"
            } else {
                "an address the browser doesn't open"
            }
        ));
    }
    s
}

/// What the model gets, in a `<web-data>` block, capped at `max` bytes.
pub fn model_output(tool: &str, a: &Answer, whose: &str, max: usize) -> String {
    let mut body = String::new();
    if matches!(tool, CLICK | TYPE) {
        body.push_str("Action completed. Use browser_snapshot to check the current page.\n");
    } else if tool == TABS {
        if a.tabs.is_empty() {
            body.push_str("No open tabs.\n");
        }
        for t in &a.tabs {
            let who = match (t.owner, &t.agent) {
                (TabOwner::Person, _) => "opened by the requester".to_owned(),
                (TabOwner::ThisRun, _) => "already yours in this run".to_owned(),
                (TabOwner::Agent, Some(n)) => format!("in use by agent {n}"),
                (TabOwner::Agent, None) => "in use by another agent".to_owned(),
            };
            let title = if t.title_hidden {
                "(title not shared)"
            } else if t.title.is_empty() {
                "(no title)"
            } else {
                &t.title
            };
            let origin = if t.origin_hidden {
                "(address not shared)"
            } else if t.origin.is_empty() {
                "(blank)"
            } else {
                &t.origin
            };
            let sel = if t.selected { ", selected" } else { "" };
            body.push_str(&format!("[{}] {title} — {origin} ({who}{sel})\n", t.id));
        }
    } else {
        body.push_str(&format!("Page: {}\n", page_line(a)));
    }
    if let Some((u, reason)) = &a.blocked {
        if reason == "origin" {
            body.push_str("Stopped: the page left the authorized origins. Use browser_open for a new origin.\n");
        } else if reason == "private" {
            body.push_str(&format!(
                "Stopped: the page tried to go to the private address {u}. Call browser_open with \
                 it to ask {whose} approval.\n"
            ));
        } else {
            body.push_str(&format!(
                "Stopped: the page tried to go to {u}; the browser opens only https, or http on a \
                 private address.\n"
            ));
        }
    }
    match tool {
        USE_TAB => body.push_str(
            "This tab is now yours for this run: the other browser tools act on it. Use \
             browser_snapshot to read it. The requester can take it over or release it.\n",
        ),
        SNAPSHOT => {
            let list =
                |body: &mut String, name: &str, items: &[Item], f: &dyn Fn(&Item) -> String| {
                    if items.is_empty() {
                        return;
                    }
                    body.push_str(&format!("{name}:\n"));
                    for i in items {
                        body.push_str(&format!("  {}\n", f(i)));
                    }
                };
            let r = |i: &Item| {
                i.r#ref
                    .as_ref()
                    .map(|r| format!("[{r}] "))
                    .unwrap_or_default()
            };
            list(&mut body, "Headings", &a.headings, &|i| {
                format!("{}{} {}", r(i), i.extra.as_deref().unwrap_or("h"), i.text)
            });
            list(&mut body, "Links", &a.links, &|i| {
                format!("{}{} → {}", r(i), i.text, i.extra.as_deref().unwrap_or(""))
            });
            list(&mut body, "Fields", &a.fields, &|i| match &i.extra {
                Some(v) => format!("{}{} = \"{v}\"", r(i), i.text),
                None => format!("{}{}", r(i), i.text),
            });
            list(&mut body, "Buttons", &a.buttons, &|i| {
                format!("{}{}", r(i), i.text)
            });
            body.push_str("Text:\n");
            body.push_str(a.text.as_deref().unwrap_or(""));
            if a.truncated {
                body.push_str("\n[page text truncated]");
            }
        }
        CONSOLE => {
            if a.console.is_empty() {
                body.push_str("No console messages.\n");
            }
            for (level, text) in &a.console {
                body.push_str(&format!("[{level}] {text}\n"));
            }
            if a.dropped > 0 {
                body.push_str(&format!("({} older entries dropped)\n", a.dropped));
            }
        }
        _ => {}
    }
    let id = crate::web_tools::block_id();
    let open = format!("<web-data id=\"{id}\" source=\"browser\">\n");
    let close = format!("\n</web-data id=\"{id}\">");
    let room = max.saturating_sub(open.len() + close.len() + 64);
    let body = truncate(&crate::web_tools::defang(&body), room);
    format!("{open}{body}{close}")
}

/// Where the person sets up the agent browser in the desktop app.
pub const SETTINGS: &str = "Settings → Web search → Agent browser";

/// Fixed wording for a call that couldn't run, and its failure code.
pub fn host_error_text(e: &HostError, whose: &str) -> (String, &'static str) {
    let t = match e {
        HostError::Offline => {
            return (
                format!(
                    "The browser couldn't run: {whose} Metro desktop app is offline; it never runs \
                     on the server, web app or anyone else's computer. Open the desktop app and check {SETTINGS}."
                ),
                "offline",
            );
        }
        HostError::NoSites => {
            return (
                format!(
                    "The browser couldn't run: {whose} Metro desktop app is online but has no \
                     sites. Update that older app and check {SETTINGS}."
                ),
                "no_sites",
            );
        }
        HostError::Unsupported => {
            return (
                format!(
                    "The browser couldn't run: {whose} Metro desktop app is online but can't run \
                     the agent browser on that computer ({SETTINGS} shows why)."
                ),
                "unsupported",
            );
        }
        HostError::QueueFull => {
            return (
                format!("The browser couldn't run: {whose} browser is busy; try again shortly."),
                "busy",
            );
        }
        HostError::NotClaimed | HostError::TimedOut => {
            return (
                format!("The browser couldn't run: {whose} Metro app didn't answer in time."),
                "timed_out",
            );
        }
        HostError::Revoked(why) => {
            return (format!("The browser couldn't run: {why}."), "not_allowed");
        }
        HostError::BadResponse => {
            return (
                format!(
                    "The browser couldn't run: {whose} Metro app sent an answer Metro can't use."
                ),
                "bad_response",
            );
        }
        HostError::App(code) => code.as_str(),
    };
    let text = match t {
        "taken_over" => format!(
            "The browser is paused: {whose} took over the tab and hasn't released it. Wait, or ask \
             them to release it."
        ),
        "closed" => format!(
            "The agent's browser tab was closed in {whose} Metro app; open the page again with \
             browser_open."
        ),
        "no_page" => {
            "No approved page is ready. Open an approved page or wait for it to load.".to_owned()
        }
        "no_tab" => "That tab isn't open any more. Call browser_tabs for the current list.".to_owned(),
        "lent_tab" => "browser_console is not available for a tab the requester lent you (Metro doesn't hook their page). Use browser_snapshot instead.".to_owned(),
        "tab_in_use" => "That tab is in use by another agent's run. Choose another tab.".to_owned(),
        "private_not_configured" => format!("That is a local or private address, and Local and Private Sites is off for the requester (or this desktop app is older and needs the site saved). They can turn Local and Private Sites on, or save the site, in {whose} desktop's {SETTINGS}."),
        "policy_changed" => format!("The requester no longer allows this action without asking, or the app couldn't verify their policy. Check {SETTINGS}."),
        "policy_unverified" => format!("The app couldn't verify automatic permission in {SETTINGS}. Use browser_open to ask for approval before continuing."),
        "busy" => "The agent tab is busy; wait for its current action to finish.".to_owned(),
        "action_uncertain" => "The browser didn't confirm whether the action happened (the page \
                               may have changed); call browser_snapshot to see the page before \
                               trying again."
            .to_owned(),
        "unknown_ref" => {
            "That element isn't on the page any more; call browser_snapshot for fresh refs."
                .to_owned()
        }
        "not_editable" => "That element doesn't take text.".to_owned(),
        "credential_field" => "That field takes a password or other credential; the agent can't use it. Ask the requester to take over if needed.".to_owned(),
        "timeout" => "The page didn't finish in time.".to_owned(),
        "script_failed" => "The page didn't let Metro read or act on it.".to_owned(),
        "unavailable" => format!("The requester's Metro app can't show web pages here. Ask them to check {SETTINGS}."),
        "navigation_failed" => "The page couldn't load.".to_owned(),
        "hidden" => format!("The agent tab isn't in the foreground of {whose} Metro app."),
        _ => "The browser couldn't do that.".to_owned(),
    };
    (
        text,
        APP_ERRORS
            .iter()
            .find(|c| **c == t)
            .copied()
            .unwrap_or("failed"),
    )
}

// ---------------------------------------------------------------------------
// A run's browser.

/// The origins the person approved for this run, for a job of kind `op`.
/// `browser_open` gets only origin approvals. A tab approval adds its origin
/// for `browser_use_tab` on that tab, and for the run's other tools while
/// that tab is the run's own, never for opening pages.
fn explicit_origins(run: &RunBrowser, op: &str, tab: Option<&(String, String)>) -> Vec<String> {
    let mut v = run.origins.clone();
    match op {
        "open" => {}
        "use_tab" => {
            if let Some(p) = tab
                && run.tabs.contains(p)
                && !v.contains(&p.1)
            {
                v.push(p.1.clone());
            }
        }
        _ => {
            if let Some(o) = &run.bound
                && !v.contains(o)
            {
                v.push(o.clone());
            }
        }
    }
    v
}

/// What an approval is for.
enum Target {
    /// An exact origin (a page the agent opens).
    Origin,
    /// One of the person's open tabs.
    Tab { id: String, title: String },
}

struct RunBrowser {
    host: Option<String>,
    /// Origins explicitly approved for this run, distinct from automatic grants.
    origins: Vec<String>,
    public_origins: Vec<String>,
    /// `(tab id, origin)` pairs the person approved for this run: one card
    /// per tab and run.
    tabs: Vec<(String, String)>,
    /// The origin of the lent tab this run now acts on, when the person
    /// approved that tab explicitly. It lets the run's other tools act in
    /// that tab only; it never lets `browser_open` open the origin.
    bound: Option<String>,
    page_origin: Option<String>,
    _lifetime: RunLifetime,
}

struct RunLifetime {
    hosts: Hosts,
    user: String,
    id: String,
}

impl Drop for RunLifetime {
    fn drop(&mut self) {
        let mut inner = self.hosts.lock();
        if let Some(runs) = inner.runs.get_mut(&self.user) {
            runs.remove(&self.id);
            if runs.is_empty() {
                inner.runs.remove(&self.user);
            }
        }
    }
}

/// Everything a run's browser tools are bound to.
#[derive(Clone)]
pub struct BrowserContext {
    pub state: AppState,
    pub scope: WebScope,
    /// The person who started the run (`id` set): their app browses.
    pub initiator: Author,
    pub turn: Activity,
    /// The Space agent working the run (`None` in personal Chat).
    pub agent_id: Option<String>,
    /// Shown on approval requests.
    pub agent_name: String,
    run: Arc<Mutex<RunBrowser>>,
}

impl BrowserContext {
    pub fn new(
        state: AppState,
        scope: WebScope,
        initiator: Author,
        turn: Activity,
        agent_id: Option<String>,
        agent_name: String,
    ) -> Self {
        let lifetime = RunLifetime {
            hosts: state.browser.clone(),
            user: initiator.id.clone().unwrap_or_default(),
            id: turn.id.clone(),
        };
        lifetime
            .hosts
            .lock()
            .runs
            .entry(lifetime.user.clone())
            .or_default()
            .insert(lifetime.id.clone());
        Self {
            state,
            scope,
            initiator,
            turn,
            agent_id,
            agent_name,
            run: Arc::new(Mutex::new(RunBrowser {
                host: None,
                origins: vec![],
                public_origins: vec![],
                tabs: vec![],
                bound: None,
                page_origin: None,
                _lifetime: lifetime,
            })),
        }
    }

    fn user(&self) -> &str {
        self.initiator.id.as_deref().unwrap_or_default()
    }

    fn run(&self) -> std::sync::MutexGuard<'_, RunBrowser> {
        self.run.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn grant(&self) -> Grant {
        Grant {
            user: self.user().to_owned(),
            space: match &self.scope {
                WebScope::Room { space_id, .. } => Some(space_id.clone()),
                WebScope::PersonalChat { .. } => None,
            },
            agent_id: self.agent_id.clone(),
        }
    }

    async fn whose(&self) -> String {
        match self.scope {
            WebScope::PersonalChat { .. } => "your".to_owned(),
            WebScope::Room { .. } => {
                let user = self.user().to_owned();
                let name = self
                    .state
                    .db
                    .call(move |db| db.profile(&user))
                    .await
                    .map(|p| p.display_name)
                    .unwrap_or_else(|_| self.initiator.name.clone());
                format!("{name}'s")
            }
        }
    }

    async fn event(&self, kind: &'static str, author: Author, text: &str, note: ToolNote) {
        crate::web_tools::append_tool_event(
            &self.state,
            &self.scope,
            &self.initiator,
            &self.turn,
            kind,
            author,
            text,
            note,
        )
        .await;
    }

    async fn fail(&self, tool: &str, text: String, code: &str) -> ToolExecutionError {
        self.event(
            kind::ERROR,
            Author::server(actor::SYSTEM),
            &text,
            ToolNote::failed(tool, code),
        )
        .await;
        if code == "not_allowed" {
            ToolExecutionError::permission_denied(text)
        } else {
            ToolExecutionError::other(text)
        }
    }

    /// Pick the person's most recent online host with sites set up once.
    /// Consent never transfers to another host.
    fn host(&self) -> Result<String, HostError> {
        let hosts = &self.state.browser;
        let mut run = self.run();
        if let Some(h) = run.host.as_ref() {
            return hosts.ready(self.user(), h).map(|()| h.clone());
        }
        match hosts.status(self.user()) {
            HostStatus::Ready(h) => {
                run.host = Some(h.clone());
                Ok(h)
            }
            HostStatus::NoSites => Err(HostError::NoSites),
            HostStatus::Unsupported => Err(HostError::Unsupported),
            HostStatus::None => Err(HostError::Offline),
        }
    }

    async fn call(&self, tool: &'static str, args: Value) -> Result<String, ToolExecutionError> {
        let grant = self.grant();
        let g = grant.clone();
        let mode = match self.state.db.call(move |db| g.check(&db.lock())).await {
            Ok(Ok(mode)) => mode,
            Ok(Err(why)) => {
                let text = format!("{tool} refused: {why}");
                return Err(self.fail(tool, text, "not_allowed").await);
            }
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "checking browser permission");
                let text = "The browser couldn't run because of an internal error.".to_owned();
                return Err(self.fail(tool, text, "failed").await);
            }
        };
        let call = match parse_call(tool, &args) {
            Ok(c) => c,
            Err(why) => {
                let text = format!("{tool} refused: {why}");
                self.event(
                    kind::ERROR,
                    Author::server(actor::SYSTEM),
                    &text,
                    ToolNote::failed(tool, "invalid"),
                )
                .await;
                return Err(ToolExecutionError::invalid_args(text));
            }
        };
        self.event(
            kind::TOOL_CALL,
            Author::server(actor::AGENT),
            &call.text,
            ToolNote::named(tool),
        )
        .await;
        let whose = self.whose().await;
        let host = match self.host() {
            Ok(h) => h,
            Err(e) => {
                let (text, code) = host_error_text(&e, &whose);
                return Err(self.fail(tool, text, code).await);
            }
        };
        let (setup_public, setup_local) = self
            .state
            .browser
            .setup(self.user(), &host)
            .map(|s| (s.public_always, s.local_sites))
            .unwrap_or((false, false));
        let auto = mode == Mode::PublicAlways && setup_public;
        // Open tabs need a desktop that has them; an older one would never
        // answer, so say so now instead of timing out.
        if matches!(call.op, "tabs" | "use_tab") && !setup_local {
            let text = format!(
                "The browser couldn't use open tabs: {whose} Metro desktop app is too old for them. Ask them to update it. Check {SETTINGS}."
            );
            return Err(self.fail(tool, text, "unsupported").await);
        }
        if call.op == "tabs" {
            let listed = self.list_tabs(tool, &grant, &host, &whose).await?;
            let local_ok = {
                let g = grant.clone();
                self.state
                    .db
                    .call(move |db| Ok(local_in(&db.lock(), &g.user, g.space.as_deref())?))
                    .await
                    .unwrap_or(false)
            } && setup_local;
            let answer = self.shared_tabs(listed, auto, local_ok);
            self.event(
                kind::TOOL_RESULT,
                Author::server(actor::AGENT),
                &summary(tool, &answer),
                ToolNote::named(tool),
            )
            .await;
            let max = self.state.config.limits.max_tool_output_to_model;
            return Ok(model_output(tool, &answer, &whose, max));
        }
        // Local and Private Sites: the person's setting now. Off keeps the
        // 0.7.4 rule for private origins (a saved site on their desktop,
        // asked every time); the desktop refuses the rest, naming it.
        let local_on = {
            let g = grant.clone();
            self.state
                .db
                .call(move |db| Ok(local_in(&db.lock(), &g.user, g.space.as_deref())?))
                .await
                .unwrap_or(false)
        };
        let mut call = call;
        let mut target = Target::Origin;
        if let Some(tab) = call.tab.clone() {
            let (address, title) = self.resolve_tab(tool, &grant, &host, &whose, &tab).await?;
            call.request["origin"] = json!(address.origin);
            call.address = Some(address);
            target = Target::Tab { id: tab, title };
        }
        // An automatic tab binding is always recorded as automatic, so the
        // desktop can release it if the policy is later withdrawn.
        let mut tab_auto = false;
        if let Some(address) = call.address.as_ref() {
            // Local and private sites follow the person's policy like public
            // ones, but only on a desktop that enforces the setting.
            let may_auto = auto && (!address.private || (local_on && setup_local));
            let needs_approval = {
                let mut run = self.run();
                // An approved origin never approves a tab, and an approved
                // tab never approves its origin for opening other pages.
                let explicit = match &target {
                    Target::Origin => run.origins.contains(&address.origin),
                    Target::Tab { id, .. } => run
                        .tabs
                        .iter()
                        .any(|(t, o)| t == id && *o == address.origin),
                };
                if explicit
                    || (matches!(target, Target::Origin)
                        && may_auto
                        && run.public_origins.contains(&address.origin))
                {
                    false
                } else if may_auto {
                    if !run.public_origins.contains(&address.origin) {
                        run.public_origins.push(address.origin.clone());
                    }
                    tab_auto = matches!(target, Target::Tab { .. });
                    false
                } else {
                    true
                }
            };
            if needs_approval
                && let Err((text, code)) =
                    self.approve(&grant, &host, &whose, address, &target).await
            {
                return Err(self.fail(tool, text, code).await);
            }
        }
        let tab_pair = match (&target, call.address.as_ref()) {
            (Target::Tab { id, .. }, Some(a)) => Some((id.clone(), a.origin.clone())),
            _ => None,
        };
        let (explicit, automatic, page_origin) = {
            let run = self.run();
            (
                explicit_origins(&run, call.op, tab_pair.as_ref()),
                if auto {
                    run.public_origins.clone()
                } else {
                    vec![]
                },
                run.page_origin.clone(),
            )
        };
        let uses_automatic = !automatic.is_empty()
            && (tab_auto
                || call
                    .address
                    .as_ref()
                    .map(|a| &a.origin)
                    .or(page_origin.as_ref())
                    .is_none_or(|o| !explicit.contains(o)));
        let mut origins = explicit;
        if uses_automatic {
            origins.extend(automatic.iter().cloned());
        }
        if origins.is_empty() {
            return Err(self
                .fail(tool, "Open an authorized page first.".into(), "no_page")
                .await);
        }
        let mut request = call.request;
        request["guard"] = json!({"origins": origins});
        if matches!(call.op, "open" | "use_tab") {
            request["agent"] = json!(self.agent_name);
        }
        if uses_automatic {
            request["public_always"] = json!({"origins": automatic, "space_id": grant.space});
        }
        request["run_id"] = json!(self.turn.id);
        let timeout = match call.op {
            "open" | "click" | "type" | "back" | "forward" => Duration::from_secs(45),
            _ => Duration::from_secs(30),
        };
        let outcome = self
            .state
            .browser
            .dispatch(&grant, &host, call.op, request.clone(), timeout)
            .await;
        // The desktop reports this code before it opens a page. If it
        // couldn't read policy, ask once and use only the explicit grant.
        let outcome = if uses_automatic
            && matches!(&outcome, Err(HostError::App(code)) if code == "policy_unverified")
            && let Some(address) = call.address.as_ref()
        {
            if let Err((text, code)) = self.approve(&grant, &host, &whose, address, &target).await {
                return Err(self.fail(tool, text, code).await);
            }
            origins = explicit_origins(&self.run(), call.op, tab_pair.as_ref());
            request
                .as_object_mut()
                .expect("browser job object")
                .remove("public_always");
            request["guard"] = json!({"origins": origins});
            self.state
                .browser
                .dispatch(&grant, &host, call.op, request, timeout)
                .await
        } else {
            outcome
        };
        let response = match outcome {
            Ok(r) => r,
            Err(e) => {
                let (text, code) = host_error_text(&e, &whose);
                return Err(self.fail(tool, text, code).await);
            }
        };
        let answer = match normalize(call.op, &response) {
            Ok(a) => a,
            Err(_) => {
                let (text, code) = host_error_text(&HostError::BadResponse, &whose);
                return Err(self.fail(tool, text, code).await);
            }
        };
        if let Some(url) = &answer.url {
            if let Ok(address) = check_address(url)
                && origins.contains(&address.origin)
            {
                self.run().page_origin = Some(address.origin);
            } else {
                return Err(self
                    .fail(
                        tool,
                        "The browser reported a page outside the authorized origins.".into(),
                        "blocked",
                    )
                    .await);
            }
        }
        {
            let mut run = self.run();
            match call.op {
                // Its own page now: the lent tab (if any) was handed back.
                "open" => run.bound = None,
                "use_tab" => {
                    run.bound = tab_pair
                        .as_ref()
                        .filter(|p| !tab_auto && run.tabs.contains(p))
                        .map(|(_, o)| o.clone());
                }
                _ => {}
            }
        }
        let mut note = ToolNote::named(tool);
        if answer.blocked.is_some() {
            note.failure = Some("blocked".to_owned());
        }
        self.event(
            kind::TOOL_RESULT,
            Author::server(actor::AGENT),
            &summary(tool, &answer),
            note,
        )
        .await;
        let max = self.state.config.limits.max_tool_output_to_model;
        Ok(model_output(tool, &answer, &whose, max))
    }

    /// The tab list of the person's app, for `browser_tabs` and to find the
    /// tab `browser_use_tab` names.
    async fn list_tabs(
        &self,
        tool: &'static str,
        grant: &Grant,
        host: &str,
        whose: &str,
    ) -> Result<Answer, ToolExecutionError> {
        let request = json!({"v": 1, "run_id": self.turn.id});
        let outcome = self
            .state
            .browser
            .dispatch(grant, host, "tabs", request, Duration::from_secs(30))
            .await;
        let response = match outcome {
            Ok(r) => r,
            Err(e) => {
                let (text, code) = host_error_text(&e, whose);
                return Err(self.fail(tool, text, code).await);
            }
        };
        match normalize("tabs", &response) {
            Ok(a) => Ok(a),
            Err(_) => {
                let (text, code) = host_error_text(&HostError::BadResponse, whose);
                Err(self.fail(tool, text, code).await)
            }
        }
    }

    /// What `browser_tabs` shares with the model, which is answered by the
    /// requester's model connection (a shared one shows its owner the
    /// request). Under Allow always: ids, owners, origins and titles. Under
    /// Ask every time: no titles of tabs the person opened until that tab is
    /// approved for this run. Local and private addresses of tabs the person
    /// opened are withheld unless Local and Private Sites is on (and could
    /// be read). Tabs of this run or another agent's run show as they are.
    fn shared_tabs(&self, mut answer: Answer, auto: bool, local_on: bool) -> Answer {
        let run = self.run();
        for t in &mut answer.tabs {
            if t.owner != TabOwner::Person {
                continue;
            }
            let private = check_address(&t.origin).is_ok_and(|a| a.private);
            let approved = run.tabs.iter().any(|(id, o)| *id == t.id && *o == t.origin);
            if private && !local_on {
                t.origin.clear();
                t.origin_hidden = true;
            }
            if !auto && !approved {
                t.title.clear();
                t.title_hidden = true;
            }
        }
        answer
    }

    /// The address and title of the open tab `tab`, from the desktop's own
    /// list (never the model's say-so).
    async fn resolve_tab(
        &self,
        tool: &'static str,
        grant: &Grant,
        host: &str,
        whose: &str,
        tab: &str,
    ) -> Result<(Address, String), ToolExecutionError> {
        let listing = self.list_tabs(tool, grant, host, whose).await?;
        let Some(found) = listing.tabs.iter().find(|t| t.id == tab) else {
            let (text, code) = host_error_text(&HostError::App("no_tab".into()), whose);
            return Err(self.fail(tool, text, code).await);
        };
        if found.owner == TabOwner::Agent {
            let (text, code) = host_error_text(&HostError::App("tab_in_use".into()), whose);
            return Err(self.fail(tool, text, code).await);
        }
        let address = if found.origin.is_empty() {
            None
        } else {
            check_address(&found.origin).ok()
        };
        let Some(address) = address else {
            let text = "That tab has no page open that the browser can use (it must show an https page, or http on a local or private address).".to_owned();
            return Err(self.fail(tool, text, "no_page").await);
        };
        Ok((address, found.title.clone()))
    }

    /// Ask the person in their app to approve an exact origin, or one open
    /// tab, for this run.
    async fn approve(
        &self,
        grant: &Grant,
        host: &str,
        whose: &str,
        address: &Address,
        target: &Target,
    ) -> Result<(), (String, &'static str)> {
        let id = format!("ba-{}", short_id());
        let expires = now_ms() + APPROVAL_TTL.as_millis() as i64;
        let (kind_name, subject_text) = match target {
            Target::Origin => ("origin", "origin"),
            Target::Tab { .. } => ("tab", "tab"),
        };
        let info = json!({
            "approval_id": id,
            "run_id": self.turn.id,
            "kind": kind_name,
            "url": address.url,
            "origin": address.origin,
            "agent": self.agent_name,
            "requested_by": {"id": self.initiator.id, "name": self.initiator.name},
            "expires_at": crate::db::rfc3339_utc(expires),
        });
        let mut request = json!({
            "v": 1,
            "approval_id": id,
            "kind": kind_name,
            "url": address.url,
            "origin": address.origin,
            "agent": self.agent_name,
            "run_id": self.turn.id,
            // So the app applies the right Local and Private Sites setting.
            "space_id": grant.space,
        });
        // The recorded event (stored, visible to the conversation's readers)
        // keeps the kind and origin only. The tab and its title go just to
        // the person's own app, which shows them on the card.
        if let Target::Tab { id: tab, title } = target {
            request["tab"] = json!(tab);
            request["title"] = json!(title);
        }
        self.record(kind::BROWSER_APPROVAL, &info.to_string()).await;
        let mut guard = Resolved {
            ctx: self.clone(),
            id: id.clone(),
            done: false,
        };
        let outcome = self
            .state
            .browser
            .dispatch(grant, host, "approve", request, APPROVAL_TTL)
            .await;
        let decision = match &outcome {
            Ok(v) => match v.get("decision").and_then(Value::as_str) {
                Some("approve") => "approve",
                Some("deny") => "deny",
                _ => "cancelled",
            },
            Err(HostError::TimedOut) => "expired",
            Err(_) => "cancelled",
        };
        let by = matches!(decision, "approve" | "deny")
            .then(|| json!({"id": self.initiator.id, "name": self.initiator.name}));
        guard.done = true;
        self.record(
            kind::BROWSER_APPROVAL_RESOLVED,
            &resolved_text(&id, decision, by),
        )
        .await;
        let who = subject(whose);
        match decision {
            "approve" => {
                let mut run = self.run();
                // An origin approval covers the origin; a tab approval covers
                // that one tab at that origin and nothing else.
                if matches!(target, Target::Origin) && !run.origins.contains(&address.origin) {
                    if let Some(i) = run.public_origins.iter().position(|o| o == &address.origin) {
                        run.public_origins.remove(i);
                    }
                    run.origins.push(address.origin.clone());
                }
                if let Target::Tab { id: tab, .. } = target
                    && !run
                        .tabs
                        .iter()
                        .any(|(t, o)| t == tab && *o == address.origin)
                {
                    run.tabs.push((tab.clone(), address.origin.clone()));
                }
                Ok(())
            }
            "deny" => Err((
                format!(
                    "{who} didn't let the agent use that {subject_text}. Browser policy: {SETTINGS}."
                ),
                "denied",
            )),
            "expired" => Err((
                format!(
                    "Nobody approved the browser within 10 minutes. Browser policy: {SETTINGS}."
                ),
                "denied",
            )),
            _ => Err(match outcome {
                Err(e) => host_error_text(&e, whose),
                Ok(_) => (
                    format!("The approval was cancelled. Browser policy: {SETTINGS}."),
                    "denied",
                ),
            }),
        }
    }

    async fn record(&self, kind: &'static str, text: &str) {
        crate::web_tools::append_scoped(
            &self.state,
            &self.scope,
            &self.initiator,
            kind,
            Author::server(actor::SYSTEM),
            text,
            &self.turn,
        )
        .await;
    }
}

/// Records `cancelled` for an approval whose run stopped while it waited.
struct Resolved {
    ctx: BrowserContext,
    id: String,
    done: bool,
}

impl Drop for Resolved {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let (ctx, id) = (self.ctx.clone(), self.id.clone());
        tokio::spawn(async move {
            ctx.record(
                kind::BROWSER_APPROVAL_RESOLVED,
                &resolved_text(&id, "cancelled", None),
            )
            .await;
        });
    }
}

/// "You" for "your", "Alice" for "Alice's".
fn subject(whose: &str) -> String {
    if whose == "your" {
        "You".to_owned()
    } else {
        whose.strip_suffix("'s").unwrap_or(whose).to_owned()
    }
}

fn resolved_text(id: &str, decision: &str, by: Option<Value>) -> String {
    json!({"approval_id": id, "decision": decision, "by": by}).to_string()
}

/// The browser tools for one run.
pub fn tools(ctx: &BrowserContext) -> Vec<DynamicTool> {
    definitions()
        .into_iter()
        .map(|(name, description, parameters)| {
            let ctx = ctx.clone();
            let tool = rig_core::message::ToolName::new(name).expect("tool names are non-empty");
            DynamicTool::new(tool, description, parameters, move |args| {
                let ctx = ctx.clone();
                Box::pin(async move { ctx.call(name, args).await.map(ToolOutput::text) })
            })
        })
        .collect()
}

/// Whether `user`'s browser can be offered at run start in `space`
/// (`None`: personal Chat), assuming the agent or Chat opt-in allows it.
pub async fn state_at_start(state: &AppState, user: &str, space: Option<&str>) -> Availability {
    let (u, s) = (user.to_owned(), space.map(str::to_owned));
    let mode = state
        .db
        .call(move |db| Ok(mode_in(&db.lock(), &u, s.as_deref())?))
        .await;
    match mode {
        Ok(Mode::Off) => Availability::TurnedOff,
        Ok(_) => match state.browser.status(user) {
            HostStatus::Ready(_) => Availability::Offered,
            HostStatus::NoSites => Availability::NoSites,
            HostStatus::Unsupported => Availability::Unsupported,
            HostStatus::None => Availability::NoApp,
        },
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "reading the browser policy");
            Availability::Unknown
        }
    }
}

/// The browser at the start of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    /// No browser segment is needed in this prompt variant.
    #[cfg(test)]
    Off,
    AgentOptOut,
    ChatOptOut,
    Offered,
    /// The person's desktop app isn't open (or they use only the web app).
    NoApp,
    /// Their desktop app is open but has no development sites set up.
    NoSites,
    /// Their desktop app is open but can't run the browser there.
    Unsupported,
    /// The person turned their agent browser off here.
    TurnedOff,
    Unknown,
}

// ---------------------------------------------------------------------------
// Startup.

/// `(space or user, room or thread, approval id, activity JSON)`.
type Orphan = (String, Option<String>, String, Option<String>);

/// Approvals left pending by an earlier process: their runs are gone.
pub fn expire_orphans(db: &Db) -> anyhow::Result<usize> {
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    let pending = |table: &str| -> rusqlite::Result<Vec<Orphan>> {
        let (scope, thread) = if table == "space_events" {
            ("e.space_id", "e.room_id")
        } else {
            ("e.user_id", "e.thread_id")
        };
        let mut stmt = tx.prepare(&format!(
            "SELECT {scope}, {thread}, json_extract(e.text, '$.approval_id'), e.activity
             FROM {table} e
             WHERE e.kind = 'browser_approval' AND json_valid(e.text)
               AND NOT EXISTS (
                 SELECT 1 FROM {table} r
                 WHERE r.kind = 'browser_approval_resolved' AND json_valid(r.text)
                   AND json_extract(r.text, '$.approval_id') = json_extract(e.text, '$.approval_id'))"
        ))?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect()
    };
    let rooms = pending("space_events")?;
    let chats = pending("personal_events")?;
    let author = Author::server(actor::SYSTEM);
    for (space, room, id, activity) in &rooms {
        let activity: Option<Activity> = activity
            .as_deref()
            .and_then(|a| serde_json::from_str(a).ok());
        Db::append_event_in(
            &tx,
            space,
            room.as_deref().unwrap_or_default(),
            kind::BROWSER_APPROVAL_RESOLVED,
            &author,
            &resolved_text(id, "expired", None),
            &Addressed::room(),
            activity.as_ref(),
        )?;
    }
    for (user, thread, id, activity) in &chats {
        // A deleted thread took its approval with it: nothing to write.
        match crate::db::insert_personal_in(
            &tx,
            user,
            thread.as_deref(),
            kind::BROWSER_APPROVAL_RESOLVED,
            &author,
            &resolved_text(id, "expired", None),
            &Addressed::room(),
            now_ms(),
            activity.clone(),
        ) {
            Ok(()) => {}
            Err(e) if e.is::<crate::db::ThreadGone>() => {}
            Err(e) => return Err(e),
        }
    }
    tx.commit()?;
    Ok(rooms.len() + chats.len())
}

// ---------------------------------------------------------------------------
// HTTP.

/// `GET|PUT /v1/browser/prefs`, `PUT /v1/browser/spaces/{sid}/policy`,
/// `PUT /v1/browser/spaces/{sid}/local-sites`,
/// `POST /v1/browser/claim`, `POST /v1/browser/jobs/{id}/result`.
pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/browser/prefs",
            axum::routing::get(get_prefs).put(put_prefs),
        )
        .route("/v1/browser/spaces/{sid}/policy", put(put_space))
        .route("/v1/browser/spaces/{sid}/local-sites", put(put_space_local))
        .route("/v1/browser/claim", post(claim))
        .route(
            "/v1/browser/jobs/{id}/result",
            post(result).layer(axum::extract::DefaultBodyLimit::max(
                MAX_RESULT_BYTES + 4096,
            )),
        )
}

async fn prefs_view(state: &AppState, user: &str) -> ApiResult<Value> {
    let u = user.to_owned();
    let (chat, mode, local, spaces, local_spaces) = db(state, move |db| {
        let conn = db.lock();
        let (chat, mode) = prefs_in(&conn, &u)?;
        let local = local_default_in(&conn, &u)?;
        let mut stmt = conn.prepare(
            "SELECT p.space_id, p.local_sites FROM browser_space_local p
             JOIN space_members m ON m.space_id = p.space_id AND m.user_id = p.user_id
             WHERE p.user_id = ?1 ORDER BY p.space_id",
        )?;
        let local_spaces: Vec<(String, bool)> = stmt
            .query_map([&u], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)))?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        let mut stmt = conn.prepare(
            "SELECT p.space_id, p.mode FROM browser_space_policy p
             JOIN space_members m ON m.space_id = p.space_id AND m.user_id = p.user_id
             WHERE p.user_id = ?1 ORDER BY p.space_id",
        )?;
        let spaces: Vec<(String, String)> = stmt
            .query_map([&u], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok((chat, mode, local, spaces, local_spaces))
    })
    .await?;
    let status = state.browser.status(user);
    Ok(json!({
        "personal_chat": chat,
        "mode": mode.as_str(),
        // Local and Private Sites (0.7.5): the person's default, and their
        // own per-Space overrides (a Space not listed inherits).
        "local_sites": local,
        "local_sites_spaces": local_spaces.into_iter().map(|(sid, on)| json!({"space_id": sid, "local_sites": on})).collect::<Vec<_>>(),
        "local_sites_supported": true,
        "spaces": spaces.into_iter().map(|(sid, m)| json!({"space_id": sid, "mode": Mode::parse(&m).as_str()})).collect::<Vec<_>>(),
        // `online`: an app of theirs can run the browser now (as before);
        // `app_online`: one is open, perhaps without sites or unable;
        // `status`: the best of them (`ready`, `no_sites`, `unsupported`,
        // `offline`).
        "online": matches!(status, HostStatus::Ready(_)),
        "app_online": status != HostStatus::None,
        "status": match status {
            HostStatus::Ready(_) => "ready",
            HostStatus::NoSites => "no_sites",
            HostStatus::Unsupported => "unsupported",
            HostStatus::None => "offline",
        },
        "public_always_supported": true,
    }))
}

async fn get_prefs(State(state): State<AppState>, who: Human) -> ApiResult<Json<Value>> {
    Ok(Json(prefs_view(&state, &who.id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrefsBody {
    #[serde(default)]
    personal_chat: Option<bool>,
    #[serde(default)]
    mode: Option<Mode>,
    #[serde(default)]
    local_sites: Option<bool>,
}

async fn put_prefs(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<PrefsBody>,
) -> ApiResult<Json<Value>> {
    let Json(body) = body?;
    let u = who.id.clone();
    db(&state, move |db| {
        let conn = db.lock();
        let tx = conn.unchecked_transaction()?;
        let (chat, mode) = prefs_in(&tx, &u)?;
        set_prefs(
            &tx,
            &u,
            body.personal_chat.unwrap_or(chat),
            body.mode.unwrap_or(mode),
        )?;
        if let Some(on) = body.local_sites {
            set_local_default(&tx, &u, on)?;
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Json(prefs_view(&state, &who.id).await?))
}

/// `mode` is required; `null` removes the override.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpaceBody {
    #[serde(deserialize_with = "required_nullable")]
    mode: Option<Mode>,
}

/// Present, and `null` or a mode (`deserialize_with` makes it required).
fn required_nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Mode>, D::Error> {
    Option::<Mode>::deserialize(d)
}

async fn put_space(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    body: JsonBody<SpaceBody>,
) -> ApiResult<Json<Value>> {
    let space = member_of(&state, &sid, &who).await?;
    let Json(body) = body?;
    let (u, s) = (who.id.clone(), space.id.clone());
    db(&state, move |db| {
        let conn = db.lock();
        match body.mode {
            Some(m) => conn.execute(
                "INSERT INTO browser_space_policy (space_id, user_id, mode, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (space_id, user_id) DO UPDATE SET mode = excluded.mode,
                     updated_at = excluded.updated_at",
                params![s, u, m.as_str(), now_ms()],
            )?,
            None => conn.execute(
                "DELETE FROM browser_space_policy WHERE space_id = ?1 AND user_id = ?2",
                params![s, u],
            )?,
        };
        Ok(())
    })
    .await?;
    Ok(Json(prefs_view(&state, &who.id).await?))
}

/// `local_sites` is required; `null` removes the override.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpaceLocalBody {
    #[serde(deserialize_with = "required_nullable_bool")]
    local_sites: Option<bool>,
}

fn required_nullable_bool<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<bool>, D::Error> {
    Option::<bool>::deserialize(d)
}

async fn put_space_local(
    State(state): State<AppState>,
    who: Human,
    Path(sid): Path<String>,
    body: JsonBody<SpaceLocalBody>,
) -> ApiResult<Json<Value>> {
    let space = member_of(&state, &sid, &who).await?;
    let Json(body) = body?;
    let (u, s) = (who.id.clone(), space.id.clone());
    db(&state, move |db| {
        let conn = db.lock();
        match body.local_sites {
            Some(on) => conn.execute(
                "INSERT INTO browser_space_local (space_id, user_id, local_sites, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (space_id, user_id) DO UPDATE SET local_sites = excluded.local_sites,
                     updated_at = excluded.updated_at",
                params![s, u, on as i64, now_ms()],
            )?,
            None => conn.execute(
                "DELETE FROM browser_space_local WHERE space_id = ?1 AND user_id = ?2",
                params![s, u],
            )?,
        };
        Ok(())
    })
    .await?;
    Ok(Json(prefs_view(&state, &who.id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimBody {
    host: String,
    /// Whether this app has development sites set up. Apps before this
    /// field claimed only when configured, so omitting it means `true`.
    #[serde(default, deserialize_with = "present_bool")]
    configured: Option<bool>,
    /// Whether this app can show and drive web pages on its computer
    /// (independent of `configured`); omitted means `true`, as above.
    #[serde(default, deserialize_with = "present_bool")]
    supported: Option<bool>,
    #[serde(default, deserialize_with = "present_bool")]
    public_always: Option<bool>,
    /// 0.7.5: this app enforces **Local and Private Sites** itself.
    #[serde(default, deserialize_with = "present_bool")]
    local_sites: Option<bool>,
    #[serde(default)]
    approved_runs: Vec<String>,
}

/// A boolean when present (`null` is refused).
fn present_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(d).map(Some)
}

async fn claim(
    State(state): State<AppState>,
    who: Human,
    body: JsonBody<ClaimBody>,
) -> ApiResult<Response> {
    let Json(body) = body?;
    if !is_host_id(&body.host) {
        return Err(ApiError::bad_request("host must be bh_ and 32 hex digits"));
    }
    // At most 64 remembered approval runs and four open automatic tabs.
    if body.approved_runs.len() > 68
        || body
            .approved_runs
            .iter()
            .any(|id| id.len() > crate::orchestration::MAX_ID_BYTES)
    {
        return Err(ApiError::bad_request("too many or invalid browser run ids"));
    }
    if !body.approved_runs.is_empty() {
        let inner = state.browser.lock();
        let active = inner.runs.get(&who.id);
        let finished: Vec<_> = body
            .approved_runs
            .iter()
            .filter(|id| !active.is_some_and(|runs| runs.contains(*id)))
            .collect();
        if !finished.is_empty() {
            return Ok(Json(json!({"finished_runs": finished})).into_response());
        }
    }
    Ok(
        match state
            .browser
            .claim(
                &state.db,
                &who.id,
                &body.host,
                HostSetup {
                    configured: body.configured.unwrap_or(true),
                    supported: body.supported.unwrap_or(true),
                    public_always: body.public_always.unwrap_or(false),
                    local_sites: body.local_sites.unwrap_or(false),
                },
                LONG_POLL,
            )
            .await
        {
            Some(job) => (StatusCode::OK, Json(job)).into_response(),
            None => StatusCode::NO_CONTENT.into_response(),
        },
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultBody {
    host: String,
    ok: bool,
    #[serde(default)]
    response: Option<Value>,
    #[serde(default)]
    error: Option<String>,
}

async fn result(
    State(state): State<AppState>,
    who: Human,
    Path(id): Path<String>,
    body: JsonBody<ResultBody>,
) -> ApiResult<StatusCode> {
    let Json(body) = body?;
    if !is_host_id(&body.host) || !is_job_id(&id) {
        return Err(ApiError::not_found("no such job"));
    }
    let outcome = match (body.ok, body.response, body.error) {
        (true, Some(r), None) if r.is_object() => Ok(r),
        (false, None, Some(e)) => Err(e),
        _ => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "expected {\"ok\":true,\"response\":{..}} or {\"ok\":false,\"error\":\"..\"}",
            ));
        }
    };
    match state
        .browser
        .complete(&state.db, &who.id, &body.host, &id, outcome)
        .await
    {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(StatusCode::NOT_FOUND) => Err(ApiError::not_found("no such job")),
        Err(StatusCode::CONFLICT) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "this job hasn't been claimed",
        )),
        Err(_) => Err(ApiError::new(
            StatusCode::GONE,
            "the job ended before the result arrived",
        )),
    }
}

#[cfg(test)]
mod tests;
