//! This computer's personal registered runner, built into the desktop app:
//! no separate runner install, no terminal and no extra process.
//!
//! This is a real registered runner (`POST /v1/runners`, `visibility:
//! personal`), owned by the signed-in account and shown in its runner list
//! like any other. It is **not** the per-Space dedicated local tools of the
//! parent module and never stands in for them, or they for it.
//!
//! - **Set up explicitly.** Nothing is created until the person presses Set
//!   up in Settings › Runners (`POST /v1/local-tools/runner/setup`), for the
//!   server and account they're signed in to. One exception keeps the older
//!   installer choice working: an installer-made marker file ([`MARKER`],
//!   zero length, a regular file, not a link; see [`installer_marker`])
//!   sets it up without a press, and only on this app's own hosted server.
//! - **Any signed-in server.** It runs with the bridge's bound session
//!   ([`BoundSession`]): the desktop's own local server or a remote one the
//!   person signed in to (whose URL, and consent for plain HTTP, the bridge
//!   already checked). Each (server, account) has its own record and
//!   folders.
//! - **One runner, created once.** Setup creates it and keeps its token in
//!   one private file (mode 600, written atomically) tied to that server
//!   and account. Later starts resume it; nothing is created on each start.
//!   If the runner is deleted or its token rotated or revoked elsewhere, it
//!   is **not** recreated automatically: the state says so, and only an
//!   explicit reconnect (`POST /v1/local-tools/runner/reconnect`) issues a
//!   new token or runner. After the person deletes it in Settings, `forget`
//!   turns it off here (the record becomes `off`, the Space folders stay).
//!   An app update changes nothing here: the record lives in the desktop
//!   root, not in the install folder, and the runner updates with the app.
//! - **Runners are identified by id only.** A display name never identifies
//!   a runner: names can repeat, and anyone with the runner can rename or
//!   reuse one. Nothing is ever rotated, adopted or reported as attached
//!   because of its name.
//! - **Uncertain creation stops.** A `creating` record is written before the
//!   create call. If its answer is lost (or the app stops in between), the
//!   runner may or may not exist and its id is unknown, so the record
//!   becomes `interrupted`, keeping any id it did learn, and nothing is
//!   rotated or created on its own. The person recovers explicitly: reconnect
//!   with the id of a runner they choose from their own list, or without one
//!   to rotate the recorded id (if known and still theirs) or create a new
//!   runner.
//! - **No Space is attached by Metro.** The Space owner attaches it in the
//!   existing Space runner settings. Metro never attaches, detaches or
//!   replaces any Space's runner.
//! - **Confined to the Space's folder.** Claims with protocol 2, requires
//!   every job to name a valid Space, and serves [`TOOLS`] in that Space's
//!   folder: its own private `spaces/<sid>/`, or a folder the person chose
//!   for that Space ([`super::chosen`], kept in `folders.json`, checked
//!   again before every job). Files are opened handle-relative without
//!   following links ([`super::folder`]); `workspace.shell` runs one command
//!   there ([`super::shell`]). The server decides whether a command may run
//!   before it queues the job. Check and MCP are refused; no Docker, no
//!   inbound port.
//! - **Starts and stops with the app**: resumed when a session of that
//!   server and account is bound, stopped on sign-out, server or account
//!   switch, and app exit.
//! - **Background tasks** ([`super::tasks`]): `workspace.task_start` starts
//!   a shell command that outlives its job. The task table belongs to the
//!   runner record: a restart of the claim loop or a Reconnect of the same
//!   runner id keeps it (the new token takes over its reports); a new
//!   registration, Delete, sign-out, a server or account switch and app exit
//!   stop every task (`runner_shutdown`) and send the last report. The claim
//!   presence says what this computer is (`platform`) and that it runs tasks
//!   (`features: ["tasks_v1"]`).
//!
//! ```text
//! <local-tools root>/runner/<sha256(server, account)[..16]>/
//!   runner.json        600: state, runner id + name, the runner token
//!   folders.json       600: the folder chosen per Space, if any
//!   task-journal-v3/  600 files: process identities for crash recovery
//!   spaces/<sid>/      the default folder of a job for <sid>
//! ```

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rand::RngCore;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use zeroize::Zeroize;

use super::chosen::{self, Limits};
use super::folder::{self, Folder};
use super::hosted::{CallError, Claim, CreateError, FolderHome, Hosted, Job, RunnerInfo};
use super::runner_ext::{self, Live};
use super::shell;
use super::store::{read_capped, subdir, valid_space_id, write_atomic};
use super::tasks::{self, StateFile, TaskHost};
use super::{BoundSession, ToolsError, from_call};
use crate::Secret;

/// The installer's request (on the own hosted server only), a zero-length
/// regular file.
pub const MARKER: &str = "enable-local-runner";
const RUNNER_DIR: &str = "runner";
const SPACES: &str = "spaces";
const RECORD: &str = "runner.json";
const RECORD_TMP: &str = "runner.json.tmp";
const FOLDERS: &str = "folders.json";
const FOLDERS_TMP: &str = "folders.json.tmp";
const MAX_RECORD_BYTES: u64 = 16 * 1024;
const MAX_FOLDERS_BYTES: u64 = 512 * 1024;
const MAX_FOLDERS: usize = 1000;
const IDLE_POLL: Duration = Duration::from_millis(750);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const RESULT_ATTEMPTS: u32 = 6;
const HEARTBEAT: Duration = Duration::from_secs(2);
pub const TOOLS: [&str; 5] = [
    "workspace.list",
    "workspace.read",
    "workspace.write",
    "workspace.shell",
    "workspace.task_start",
];

pub const NOT_OFFERED: &str = "is not available here: this Space is served by the Metro desktop \
     app's personal runner, which lists, reads and writes files, runs shell commands, background \
     tasks and its configured MCP servers in the Space's folder on this computer, reads its \
     skills, and never runs checks";
/// How often the worker reads its config and skills again for the report.
const REPORT_EVERY: Duration = Duration::from_secs(15);
/// An unchanged report is sent again this often.
const RESEND_EVERY: Duration = Duration::from_secs(600);

// ---------------------------------------------------------------------------
// Installer marker
// ---------------------------------------------------------------------------

/// What the installer asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Marker {
    /// No marker: set up only by an explicit press.
    Absent,
    Accepted,
    /// A marker exists but isn't trustworthy; it is ignored.
    Rejected(String),
}

impl Marker {
    pub fn accepted(&self) -> bool {
        *self == Marker::Accepted
    }
}

/// Where the marker must be for a launcher in `exe_dir` (its canonical
/// folder). Windows, Linux: `<exe_dir>/enable-local-runner`. macOS: the
/// launcher is `<parent>/<Name>.app/Contents/MacOS/<launcher>`, and the
/// marker is `<parent>/enable-local-runner`, beside the outer app bundle
/// (never inside it, so the signed bundle stays unmodified).
pub fn marker_path(exe_dir: &Path) -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    {
        mac_install_parent(exe_dir).map(|(parent, _)| parent.join(MARKER))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(exe_dir.join(MARKER))
    }
}

/// `(<parent>, <Name>.app)` for a launcher in `<parent>/<Name>.app/Contents/MacOS`,
/// where that bundle is the outermost one.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_install_parent(exe_dir: &Path) -> Result<(PathBuf, String), String> {
    let bad = || "Metro isn't in the expected Metro.app/Contents/MacOS layout".to_string();
    if exe_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return Err(bad());
    }
    let contents = exe_dir.parent().ok_or_else(bad)?;
    if contents.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return Err(bad());
    }
    let app = contents.parent().ok_or_else(bad)?;
    let app_name = app
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| n.ends_with(".app") && n.len() > 4)
        .ok_or_else(bad)?;
    let parent = app.parent().ok_or_else(bad)?;
    if parent.ancestors().any(|a| {
        a.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
    }) {
        return Err("Metro.app is inside another app bundle".into());
    }
    Ok((parent.to_path_buf(), app_name.to_owned()))
}

/// Check the installer's marker for a launcher in `exe_dir`. Accepted only
/// when it is a zero-length regular file (no link, no reparse point). On
/// Unix it must be owned by this user (or, outside macOS, root) and its
/// folder must not be writable by group or others. On macOS its folder must
/// also be the private (no group/other access), user-owned install folder
/// dedicated to the app: it holds only the app bundle, the marker and
/// Finder's `.DS_Store`.
pub fn installer_marker(exe_dir: &Path) -> Marker {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        // A launcher outside the expected layout (a developer build) has
        // no place for a marker.
        let Ok((parent, app)) = mac_install_parent(exe_dir) else {
            return Marker::Absent;
        };
        check_mac(&parent, &app, uid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        check_marker_at(exe_dir)
    }
}

/// The macOS rules, for an app at `<parent>/<app>`; `uid` is the user.
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn check_mac(parent: &Path, app: &str, uid: u32) -> Marker {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(parent.join(MARKER)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Marker::Absent,
        _ => {}
    }
    let reject = |m: &str| Marker::Rejected(m.to_owned());
    let Ok(meta) = std::fs::symlink_metadata(parent) else {
        return reject("Metro's install folder can't be checked");
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return reject("Metro's install folder is not a plain folder");
    }
    if meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return reject(
            "Metro's install folder must belong to you and be private (no access for others)",
        );
    }
    let Ok(entries) = std::fs::read_dir(parent) else {
        return reject("Metro's install folder can't be read");
    };
    for ent in entries {
        let Ok(ent) = ent else {
            return reject("Metro's install folder can't be read");
        };
        let name = ent.file_name();
        let name = name.to_string_lossy();
        if name != app && name != MARKER && name != ".DS_Store" {
            return reject(
                "Metro's install folder must hold only Metro.app and the installer's marker",
            );
        }
    }
    check_file(&parent.join(MARKER), Some(uid), true)
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn check_marker_at(dir: &Path) -> Marker {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        check_file(&dir.join(MARKER), Some(uid), false)
    }
    #[cfg(not(unix))]
    {
        check_file(&dir.join(MARKER), None, false)
    }
}

/// `owner`: the user who must own it (Unix). `only_owner`: root doesn't
/// count as a trusted owner.
fn check_file(path: &Path, owner: Option<u32>, only_owner: bool) -> Marker {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Marker::Absent,
        Err(_) => return Marker::Rejected("the installer's marker can't be checked".into()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Marker::Rejected("the installer's marker is not a regular file".into());
    }
    if meta.len() != 0 {
        return Marker::Rejected("the installer's marker is not empty".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Marker::Rejected("the installer's marker is a link".into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Some(uid) = owner {
            let ok = meta.uid() == uid || (!only_owner && meta.uid() == 0);
            if !ok {
                return Marker::Rejected("the installer's marker belongs to someone else".into());
            }
        }
        if meta.nlink() != 1 {
            return Marker::Rejected("the installer's marker has other links".into());
        }
        let Some(dir) = path.parent() else {
            return Marker::Rejected("the installer's marker has no folder".into());
        };
        match std::fs::symlink_metadata(dir) {
            Ok(d) if d.is_dir() && d.mode() & 0o022 == 0 => {}
            _ => {
                return Marker::Rejected(
                    "the folder of the installer's marker is writable by others".into(),
                );
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (owner, only_owner);
    Marker::Accepted
}

// ---------------------------------------------------------------------------
// The record
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordState {
    /// The create call was (about to be) sent; its answer isn't recorded.
    Creating,
    Active,
    /// The server refused the token (rotated, revoked or runner deleted).
    Revoked,
    /// The runner is no longer on the server.
    Deleted,
    /// A creation was interrupted and the runner wasn't found afterwards.
    Interrupted,
    /// The person deleted it and turned it off here; set up again to use.
    Off,
}

impl RecordState {
    fn as_str(self) -> &'static str {
        match self {
            RecordState::Creating => "creating",
            RecordState::Active => "active",
            RecordState::Revoked => "revoked",
            RecordState::Deleted => "deleted",
            RecordState::Interrupted => "interrupted",
            RecordState::Off => "off",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "creating" => RecordState::Creating,
            "active" => RecordState::Active,
            "revoked" => RecordState::Revoked,
            "deleted" => RecordState::Deleted,
            "interrupted" => RecordState::Interrupted,
            "off" => RecordState::Off,
            _ => return None,
        })
    }
}

/// This computer's runner on one server for one account.
#[derive(Debug, Clone)]
pub struct Record {
    pub server_url: String,
    pub account_id: String,
    pub name: String,
    pub state: RecordState,
    pub runner_id: Option<String>,
    pub token: Option<Secret>,
}

impl Record {
    fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "v": 1,
            "server_url": self.server_url,
            "account_id": self.account_id,
            "name": self.name,
            "state": self.state.as_str(),
            "runner_id": self.runner_id,
            "token": self.token.as_ref().map(Secret::expose),
        }))
        .expect("serializable")
    }

    fn from_json(bytes: &[u8]) -> Option<Self> {
        let mut v: Value = serde_json::from_slice(bytes).ok()?;
        let o = v.as_object_mut()?;
        if o.get("v")?.as_u64()? != 1 {
            return None;
        }
        let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
        let state = RecordState::parse(&s("state")?)?;
        let (server_url, account_id, name) = (s("server_url")?, s("account_id")?, s("name")?);
        let runner_id = s("runner_id");
        let token = match o.get_mut("token") {
            Some(Value::String(t)) => {
                let out = Secret::new(t.as_str());
                t.zeroize();
                Some(out)
            }
            _ => None,
        };
        if state == RecordState::Active && (runner_id.is_none() || token.is_none()) {
            return None;
        }
        Some(Record {
            server_url,
            account_id,
            name,
            state,
            runner_id,
            token,
        })
    }
}

/// The directory name for one (server, account): a hash, so any shape is
/// safe and another server or account never shares a record or folder.
pub fn identity_dir(server_url: &str, account_id: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"metro-desktop-runner\0");
    h.update(server_url.as_bytes());
    h.update(b"\0");
    h.update(account_id.as_bytes());
    h.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `<root>/runner/<identity>/`, created private when `create`. A folder an
/// earlier build made under the server's other spelling
/// ([`BoundSession::legacy_url`]) is renamed to it first, with its Space
/// folders: one server never gets a second runner.
fn identity_handle(root: &File, h: &BoundSession, create: bool) -> io::Result<File> {
    let r = subdir(root, RUNNER_DIR, create)?;
    let name = identity_dir(&h.server_url, &h.account_id);
    if let Some(old) = h.legacy_url() {
        let old = identity_dir(old, &h.account_id);
        let missing =
            |n: &str| matches!(subdir(&r, n, false), Err(e) if e.kind() == io::ErrorKind::NotFound);
        if missing(&name) && !missing(&old) {
            cap_primitives::fs::rename(&r, Path::new(&old), &r, Path::new(&name))?;
        }
    }
    subdir(&r, &name, create)
}

/// Where the Space folders of this (server, account) are, for showing.
pub fn spaces_path(root_path: &Path, server_url: &str, account_id: &str) -> PathBuf {
    root_path
        .join(RUNNER_DIR)
        .join(identity_dir(server_url, account_id))
        .join(SPACES)
}

/// This identity's record. One made for another server or account (copied
/// or tampered) counts as absent.
pub fn load(root: &File, h: &BoundSession) -> io::Result<Option<Record>> {
    let dir = match identity_handle(root, h, false) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let Some(bytes) = read_capped(&dir, RECORD, MAX_RECORD_BYTES)? else {
        return Ok(None);
    };
    let Some(mut bytes) = bytes else {
        return Ok(None);
    };
    let rec = Record::from_json(&bytes);
    bytes.zeroize();
    let Some(mut rec) = rec.filter(|r| {
        r.account_id == h.account_id
            && (r.server_url == h.server_url || h.legacy_url() == Some(r.server_url.as_str()))
    }) else {
        return Ok(None);
    };
    // Written by an earlier build under the other spelling: now this one's.
    if rec.server_url != h.server_url {
        rec.server_url = h.server_url.clone();
        save(root, h, &rec)?;
    }
    Ok(Some(rec))
}

/// Write this identity's record atomically, mode 600.
pub fn save(root: &File, h: &BoundSession, rec: &Record) -> io::Result<()> {
    if rec.server_url != h.server_url || rec.account_id != h.account_id {
        return Err(io::Error::other("record for another identity"));
    }
    let dir = identity_handle(root, h, true)?;
    let mut data = rec.to_json();
    let r = write_atomic(&dir, RECORD, RECORD_TMP, &data);
    data.zeroize();
    r
}

fn remove_record(root: &File, h: &BoundSession) -> io::Result<()> {
    let dir = match identity_handle(root, h, false) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for name in [RECORD_TMP, RECORD] {
        match cap_primitives::fs::remove_file(&dir, Path::new(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The Space's folder (`spaces/<sid>/`), created private if needed, opened
/// without following links.
pub fn space_folder(root: &File, h: &BoundSession, sid: &str) -> io::Result<File> {
    if !valid_space_id(sid) {
        return Err(io::Error::other("invalid Space id"));
    }
    let d = identity_handle(root, h, true)?;
    let s = subdir(&d, SPACES, true)?;
    subdir(&s, sid, true)
}

/// The folder chosen per Space for this (server, account). A file that is
/// there but can't be read is an error, never "no choice": a job must not
/// run in the default folder when another one was chosen.
pub fn load_folders(root: &File, h: &BoundSession) -> io::Result<BTreeMap<String, PathBuf>> {
    let dir = match identity_handle(root, h, false) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e),
    };
    let bytes = match read_capped(&dir, FOLDERS, MAX_FOLDERS_BYTES)? {
        None => return Ok(BTreeMap::new()),
        Some(None) => return Err(io::Error::other("folder choices too large")),
        Some(Some(b)) => b,
    };
    let bad = || io::Error::other("folder choices unreadable");
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| bad())?;
    if v.get("v").and_then(Value::as_u64) != Some(1) {
        return Err(bad());
    }
    let map = v
        .get("folders")
        .and_then(Value::as_object)
        .ok_or_else(bad)?;
    if map.len() > MAX_FOLDERS {
        return Err(bad());
    }
    map.iter()
        .map(|(sid, p)| match p.as_str().map(Path::new) {
            Some(p) if valid_space_id(sid) && p.is_absolute() => Ok((sid.clone(), p.to_owned())),
            _ => Err(bad()),
        })
        .collect()
}

pub fn save_folders(
    root: &File,
    h: &BoundSession,
    folders: &BTreeMap<String, PathBuf>,
) -> io::Result<()> {
    let map: Map<String, Value> = folders
        .iter()
        .map(|(k, v)| (k.clone(), json!(v.to_string_lossy())))
        .collect();
    let data = serde_json::to_vec(&json!({"v": 1, "folders": map})).expect("serializable");
    write_atomic(
        &identity_handle(root, h, true)?,
        FOLDERS,
        FOLDERS_TMP,
        &data,
    )
}

const FOLDERS_MIGRATED: &str = "folders.json.migrated";
const FOLDERS_MIGRATED_TMP: &str = "folders.json.migrated.tmp";

/// The server holds some of the folders now: keep what `folders.json` said
/// in `folders.json.migrated` (once, never deleted or overwritten), and leave
/// in the file only what the server didn't take.
fn keep_only_pending_folders(
    root: &File,
    h: &BoundSession,
    pending: &BTreeMap<String, PathBuf>,
) -> io::Result<()> {
    let dir = identity_handle(root, h, true)?;
    if read_capped(&dir, FOLDERS_MIGRATED, MAX_FOLDERS_BYTES)?.is_none()
        && let Some(Some(bytes)) = read_capped(&dir, FOLDERS, MAX_FOLDERS_BYTES)?
    {
        write_atomic(&dir, FOLDERS_MIGRATED, FOLDERS_MIGRATED_TMP, &bytes)?;
    }
    save_folders(root, h, pending)
}

fn as_others(folders: &BTreeMap<String, PathBuf>) -> Vec<(String, PathBuf)> {
    folders
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// What a job says about its folder: the one its assignment chose (the
/// server holds it), the other assignments' folders for the overlap check,
/// and whether it is a Chat's (its default folder is `spaces/<scope id>/`, and
/// it has no `folders.json` entry to honour).
pub struct Choice<'a> {
    pub chat: bool,
    pub folder: Option<&'a str>,
    pub others: &'a [(String, String)],
}

impl Choice<'_> {
    /// The default folder, for a Space.
    pub const DEFAULT: Choice<'static> = Choice {
        chat: false,
        folder: None,
        others: &[],
    };

    fn others_paths(&self) -> Vec<(String, PathBuf)> {
        self.others
            .iter()
            .map(|(s, f)| (s.clone(), PathBuf::from(f)))
            .collect()
    }
}

/// What this runner's config file says about folders: the skills folder
/// (protected, so no chosen folder can contain it) and `folder_roots`,
/// validated now. A config file that can't be read or a root that can't be
/// used refuses the job: nothing quietly loses the operator's restriction.
fn folder_config(spec: &Spec) -> Result<(Vec<PathBuf>, Option<Vec<PathBuf>>), String> {
    let (file, home, _) = ext_inputs(spec);
    let file = file.map_err(|_| {
        "this computer's runner config can't be read, so chosen folders can't be checked"
            .to_string()
    })?;
    let protected: Vec<PathBuf> = file.skills_dir.iter().cloned().collect();
    let roots = match &file.folder_roots {
        None => None,
        Some(roots) => {
            let limits = Limits {
                home,
                data_root: &spec.data_root,
                protected: &protected,
                roots: None,
            };
            Some(
                chosen::validate_roots(roots, &limits)
                    .map_err(|e| format!("this computer's runner config can't be used: {e}"))?,
            )
        }
    };
    Ok((protected, roots))
}

/// What this computer's `folders.json` says about a Space whose job carries
/// no folder: nothing (the default folder), a choice that is still the one to
/// honour (the server is older than 0.7.5 and holds none), or a refusal. The
/// server holds the folders now, so a Space listed in the file whose job
/// doesn't carry one means the server doesn't have it (yet): the job fails,
/// visibly, instead of running in the default folder. An unreadable file
/// fails every such job, as it always did.
/// A folder with the other folders it must keep clear of.
type Local = (PathBuf, Vec<(String, PathBuf)>);

fn legacy_choice(spec: &Spec, sid: &str) -> Result<Option<Local>, String> {
    let folders = {
        let _g = spec.store_lock.lock();
        load_folders(&spec.root, &spec.session)
    }
    .map_err(|_| {
        "Metro couldn't read which folder was chosen for this Space on this computer \
         (folders.json in this computer's Metro runner folder is unreadable)."
            .to_string()
    })?;
    let Some(p) = folders.get(sid) else {
        return Ok(None);
    };
    match spec.hosted.folder_home() {
        FolderHome::Local => Ok(Some((p.clone(), as_others(&folders)))),
        _ => Err(PENDING_FOLDER.to_string()),
    }
}

/// A folder this computer chose for a Space that the server doesn't hold yet.
const PENDING_FOLDER: &str = "This Space has a folder saved on this computer that the Metro \
     server doesn't hold yet, so it ran nothing. Metro tries to send it again; or choose the \
     folder again in this Space's runner settings.";

/// The folder a job for `sid` runs in, opened without following links, and
/// its path: the chosen one (checked again now) or the default
/// `spaces/<sid>/` (created if needed; a Chat's too, by its scope id). Never the
/// default instead of a chosen folder that can't be used, or that this
/// computer chose and the server doesn't hold.
fn job_folder(spec: &Spec, sid: &str, choice: &Choice<'_>) -> Result<(File, PathBuf), String> {
    let what = if choice.chat { "Chat" } else { "Space" };
    let mut others = choice.others_paths();
    let mut folder = choice.folder.map(PathBuf::from);
    if folder.is_none()
        && !choice.chat
        && let Some((p, o)) = legacy_choice(spec, sid)?
    {
        folder = Some(p);
        others = o;
    }
    if let Some(p) = folder.as_deref() {
        let (protected, roots) = folder_config(spec)?;
        let limits = Limits {
            home: Limits::home_from_env(),
            data_root: &spec.data_root,
            protected: &protected,
            roots: roots.as_deref(),
        };
        let unusable = |why: &str| {
            format!(
                "the folder chosen for this {what} on this computer can't be used: {why} Choose \
                 another one, or go back to the default, in its settings."
            )
        };
        chosen::recheck(p, sid, &limits, &others).map_err(|r| unusable(&r.message))?;
        // Then opened, checked by path again and compared: the handle the
        // job uses is the folder that passed the check, even if a part of
        // its path was swapped for a link in between.
        let f = folder::open_dir_path(p)
            .map_err(|e| format!("the folder chosen for this {what} on this computer: {e}"))?;
        chosen::recheck(p, sid, &limits, &others).map_err(|r| unusable(&r.message))?;
        if !folder::is_same_dir(&f, p).unwrap_or(false) {
            return Err(unusable("It changed while Metro was opening it."));
        }
        return Ok((f, p.to_path_buf()));
    }
    // A Space or a Chat that chose nothing works in its own default folder
    // (`spaces/<its scope id>/`, created private). A Chat's has no
    // `folders.json` entry to honour or to wait for: it never had one.
    let opened = {
        let _g = spec.store_lock.lock();
        space_folder(&spec.root, &spec.session, sid)
    };
    let f = opened.map_err(|_| {
        "this Space's folder on this computer is missing or is not a plain folder".to_string()
    })?;
    let path = spaces_path(
        &spec.root_path,
        &spec.session.server_url,
        &spec.session.account_id,
    )
    .join(sid);
    Ok((f, path))
}

/// `folder.check` and `folder.list`, answered with this runner's own rules.
fn folder_control(spec: &Spec, tool: &str, args: &Value) -> (bool, String) {
    let (protected, roots) = match folder_config(spec) {
        Ok(c) => c,
        Err(message) => {
            let r = serde_json::json!({"code": "folder_not_allowed", "message": message});
            return (false, r.to_string());
        }
    };
    let limits = Limits {
        home: Limits::home_from_env(),
        data_root: &spec.data_root,
        protected: &protected,
        roots: roots.as_deref(),
    };
    chosen::run_job(tool, args, &limits).unwrap_or_else(|| (false, "not a folder job".to_string()))
}

/// Report the folders kept in `folders.json` before the server held them, and
/// learn where folders live. Asked even with nothing to report. What the
/// server took (or already had) leaves the file, kept in
/// `folders.json.migrated`; what it didn't take stays, and its Space's jobs
/// fail visibly until it does (`legacy_choice`). Returns whether nothing more
/// is to be done: the server answered and nothing is left.
async fn sync_legacy_folders(spec: &Spec) -> bool {
    let s = spec.clone();
    let legacy = tokio::task::spawn_blocking(move || {
        let _g = s.store_lock.lock();
        load_folders(&s.root, &s.session)
    })
    .await;
    // Unreadable: nothing to send; jobs without a folder fail until it is
    // fixed, and this is tried again.
    let Ok(Ok(folders)) = legacy else {
        return false;
    };
    // A path that isn't text can't be sent: it stays, refused.
    let body: BTreeMap<String, String> = folders
        .iter()
        .filter_map(|(sid, p)| Some((sid.clone(), p.to_str()?.to_owned())))
        .collect();
    match spec.hosted.import_folders(&spec.token, &body).await {
        // Before 0.7.5: the server holds no folders; `folders.json` stays the
        // source, checked as before.
        Ok(None) => {
            spec.hosted.set_folder_home(FolderHome::Local);
            true
        }
        Err(_) => false,
        Ok(Some((applied, skipped))) => {
            spec.hosted.set_folder_home(FolderHome::Server);
            let mut taken: Vec<String> = applied;
            // Already there: the server's choice wins. Everything else
            // (not served now, invalid, stale, not the built-in runner)
            // stays for when it can be taken.
            taken.extend(
                skipped
                    .iter()
                    .filter(|(_, why)| why == "already_set")
                    .map(|(sid, _)| sid.clone()),
            );
            let remaining: BTreeMap<String, PathBuf> = folders
                .into_iter()
                .filter(|(sid, _)| !taken.contains(sid))
                .collect();
            if !taken.is_empty() {
                let s = spec.clone();
                let keep = remaining.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _g = s.store_lock.lock();
                    keep_only_pending_folders(&s.root, &s.session, &keep)
                })
                .await;
            }
            remaining.is_empty()
        }
    }
}

// ---------------------------------------------------------------------------
// State shown to the person
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunnerState {
    /// Not set up for this server and account (or turned off).
    NotSetUp,
    /// No session is bound.
    Unavailable,
    /// Set up, but not started yet.
    Idle,
    Starting,
    Online,
    /// The server is unreachable for now; retrying.
    Offline,
    Revoked,
    Deleted,
    Interrupted,
    Failed,
    Stopped,
}

#[derive(Debug, Clone)]
struct Note {
    state: RunnerState,
    detail: Option<String>,
}

const REVOKED: &str = "This computer's runner is no longer accepted by the Metro server \
     (its token was rotated or revoked, or the runner was deleted). Metro doesn't recreate it on \
     its own; reconnect it to continue.";
const DELETED: &str = "This computer's runner was deleted from the Metro server. Metro \
     doesn't recreate it on its own; reconnect it to create a new one.";
const INTERRUPTED: &str = "Setting up this computer's runner was interrupted, so Metro can't \
     tell which runner (if any) was created. It won't guess or try again on its own. Reconnect to \
     finish: choose the runner from your runner list, or create a new one (then delete any \
     unused runner in Settings).";

fn note(state: RunnerState, detail: Option<&str>) -> Note {
    Note {
        state,
        detail: detail.map(|d| crate::secret::clean_line(d, 300)),
    }
}

struct Handle {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    status: Arc<Mutex<Note>>,
    runner_id: String,
    /// What its MCP sessions learned (for Settings and the report).
    live: Arc<Live>,
}

impl Handle {
    fn note(&self) -> Note {
        self.status
            .lock()
            .map(|n| n.clone())
            .unwrap_or_else(|_| note(RunnerState::Stopped, None))
    }

    fn live(&self) -> bool {
        !self.task.is_finished() && self.note().state != RunnerState::Revoked
    }

    async fn stop(self) {
        let _ = self.stop.send(true);
        let mut task = self.task;
        if tokio::time::timeout(Duration::from_secs(5), &mut task)
            .await
            .is_err()
        {
            task.abort();
        }
    }
}

/// The runner's slot in the tools manager (behind its lock).
#[derive(Default)]
pub struct Slot {
    worker: Option<Handle>,
    last: Option<Note>,
    /// The background tasks of the runner record served last. They outlive
    /// a restart of the claim loop and a Reconnect of the same runner id.
    tasks: Option<Arc<TaskHost>>,
    /// Tables whose tasks are being stopped in the background.
    draining: Arc<Draining>,
    /// Where this server keeps folders (`FolderHome`), shared with every
    /// `Hosted` made for the session; learned when a worker starts.
    folder_home: Arc<std::sync::atomic::AtomicU8>,
}

/// Task tables being shut down off the tools manager's lock (so a stop
/// never holds up its other calls): each one's tasks are asked to stop at
/// once, then a background job waits for them and sends the last report.
/// An entry keeps only a weak reference and removes itself when its job
/// ends, so a drained table is freed.
#[derive(Default)]
pub struct Draining {
    entries: Mutex<(u64, Vec<DrainEntry>)>,
    unconfirmed: std::sync::atomic::AtomicBool,
}

struct DrainEntry {
    seq: u64,
    /// `(server, account, runner id)` of the table.
    key: String,
    host: std::sync::Weak<TaskHost>,
    /// Becomes `Some(local_processes_stopped)` when the attempt ends.
    done: watch::Receiver<Option<bool>>,
}

/// How long app exit waits for tasks being stopped: the shutdown's own
/// bound (tasks about 8 s, last report 5 s), plus a little. Also the most a
/// replacement table waits for the one it replaces.
pub const EXIT_WAIT: Duration = Duration::from_secs(15);

/// The handoff key of a table: one runner of one account on one server.
fn handoff_key(session: &BoundSession, runner_id: &str) -> String {
    format!(
        "{}\n{}\n{}",
        session.server_url, session.account_id, runner_id
    )
}

impl Draining {
    fn entries(&self) -> std::sync::MutexGuard<'_, (u64, Vec<DrainEntry>)> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn add(self: &Arc<Self>, host: Arc<TaskHost>) {
        host.begin_shutdown();
        let (tx, rx) = watch::channel(None);
        let key = host.handoff_key().to_owned();
        let weak = Arc::downgrade(&host);
        let mut e = self.entries();
        e.0 += 1;
        let seq = e.0;
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            let confirmed = matches!(
                tokio::time::timeout(EXIT_WAIT, host.shutdown()).await,
                Ok(true)
            );
            drop(host);
            if let Some(d) = me.upgrade() {
                if !confirmed {
                    d.unconfirmed
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                d.entries().1.retain(|x| x.seq != seq);
            }
            let _ = tx.send(Some(confirmed));
        });
        e.1.push(DrainEntry {
            seq,
            key,
            host: weak,
            done: rx,
        });
    }

    /// What a new table (and its claim loop) for `key` must wait for: the
    /// tables of the same runner still stopping.
    fn gate(&self, key: &str) -> tasks::Gate {
        self.entries()
            .1
            .iter()
            .filter(|x| x.key == key)
            .map(|x| x.done.clone())
            .collect()
    }

    /// Tasks still running in tables being stopped.
    pub fn stopping(&self) -> usize {
        self.entries()
            .1
            .iter()
            .filter_map(|x| x.host.upgrade())
            .map(|h| h.running())
            .sum()
    }

    /// Tables still being stopped.
    #[cfg(all(test, unix))]
    fn len(&self) -> usize {
        self.entries().1.len()
    }

    #[cfg(all(test, unix))]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// App exit: wait (at most `bound`) until every table being stopped has
    /// finished its drain attempt. The result confirms local process
    /// cleanup, not report delivery. Call without the tools manager's lock.
    pub async fn wait(&self, bound: Duration) -> bool {
        let waits: Vec<_> = self.entries().1.iter().map(|x| x.done.clone()).collect();
        let deadline = tokio::time::Instant::now() + bound;
        let mut confirmed = true;
        for mut done in waits {
            confirmed &= matches!(
                tokio::time::timeout_at(deadline, done.wait_for(Option::is_some)).await,
                Ok(Ok(result)) if *result == Some(true)
            );
        }
        confirmed && !self.unconfirmed.load(std::sync::atomic::Ordering::Acquire)
    }
}

impl Slot {
    /// Stop the worker and every background task (session switch,
    /// sign-out, exit, Delete). The tasks are asked to stop at once; waiting
    /// for them and their last report happens in the background
    /// ([`Slot::draining`]; app exit waits for it).
    pub async fn stop(&mut self) {
        // Tasks first: they stop while the claim loop is waited for.
        self.stop_tasks();
        if let Some(w) = self.worker.take() {
            w.stop().await;
        }
        self.last = None;
        // The next worker asks again.
        self.folder_home
            .store(0, std::sync::atomic::Ordering::SeqCst);
    }

    /// The shared record of where this server keeps folders.
    pub fn folder_home_flag(&self) -> Arc<std::sync::atomic::AtomicU8> {
        self.folder_home.clone()
    }

    fn set(&mut self, n: Note) {
        self.last = Some(n);
    }

    /// Stop every background task (`runner_shutdown`) and drop the table;
    /// the rest of the shutdown runs in the background. Also the first step
    /// of a sign-out, switch or app exit, before anything else is waited
    /// for.
    pub fn stop_tasks(&mut self) {
        if let Some(t) = self.tasks.take() {
            self.draining.add(t);
        }
    }

    /// The tables being stopped, to wait for at app exit.
    pub fn draining(&self) -> Arc<Draining> {
        self.draining.clone()
    }

    /// Before `runner_id` gets a new token (Reconnect): the same runner's
    /// table stops reporting until the new token is in (so the old one isn't
    /// sent once rotated), and the token it had is returned to resume with
    /// if the rotation fails. Any other runner's tasks stop first: a new
    /// registration starts with none.
    async fn before_rotation(&mut self, runner_id: &str) -> Option<Secret> {
        match &self.tasks {
            Some(t) if t.runner_id() == runner_id => t.pause().await,
            Some(_) => {
                self.stop_tasks();
                None
            }
            None => None,
        }
    }

    /// The rotation didn't happen: report with the earlier token again (if
    /// it no longer works, the server's refusal stops the tasks).
    async fn after_failed_rotation(&mut self, previous: Option<Secret>) {
        if let (Some(t), Some(token)) = (&self.tasks, previous) {
            t.resume(token).await;
        }
    }

    /// The table for `runner_id` reporting with `token`: the same runner's
    /// table carries on with it; otherwise the old one's tasks stop and a
    /// new table starts.
    async fn tasks_for(&mut self, cx: &Ctx<'_>, runner_id: &str, token: &Secret) -> Arc<TaskHost> {
        if let Some(t) = self.tasks.as_ref().filter(|t| t.runner_id() == runner_id) {
            t.resume(token.clone()).await;
            return t.clone();
        }
        self.stop_tasks();
        let key = handoff_key(cx.session, runner_id);
        // A table of this same runner may still be stopping (an immediate
        // sign-out and sign-in): this one reports nothing until its last
        // report is done.
        let gate = self.draining.gate(&key);
        let t = TaskHost::new(
            runner_id,
            &key,
            cx.api.clone(),
            token.clone(),
            Some(state_file(cx.root, cx.session, cx.store_lock)),
            gate,
        );
        self.tasks = Some(t.clone());
        t
    }

    /// Background tasks still running here (for the update warning).
    pub fn running_tasks(&self) -> usize {
        self.tasks.as_ref().map_or(0, |t| t.running())
    }
}

/// The tasks' crash state file, in this runner's identity folder.
fn state_file(root: &Arc<File>, session: &BoundSession, store_lock: &Arc<Mutex<()>>) -> StateFile {
    let (root, session) = (root.clone(), session.clone());
    StateFile {
        open: Arc::new(move |create| identity_handle(&root, &session, create)),
        store_lock: store_lock.clone(),
    }
}

/// What the manager hands each call.
pub struct Ctx<'a> {
    pub marker: &'a Marker,
    pub root: &'a Arc<File>,
    pub root_path: &'a Path,
    /// Metro's own data folder, which no chosen folder may overlap.
    pub data_root: &'a Path,
    pub session: &'a BoundSession,
    pub api: &'a Hosted,
    pub store_lock: &'a Arc<Mutex<()>>,
}

impl Ctx<'_> {
    fn load_folders(&self) -> Result<BTreeMap<String, PathBuf>, ToolsError> {
        let _g = self.store_lock.lock();
        load_folders(self.root, self.session)
            .map_err(|_| super::fs_error("read the folders chosen for this computer's runner"))
    }
    fn limits(&self) -> Limits<'_> {
        Limits {
            home: Limits::home_from_env(),
            data_root: self.data_root,
            protected: &[],
            roots: None,
        }
    }
    fn load(&self) -> io::Result<Option<Record>> {
        let _g = self.store_lock.lock();
        load(self.root, self.session)
    }
    fn save(&self, r: &Record) -> io::Result<()> {
        let _g = self.store_lock.lock();
        save(self.root, self.session, r)
    }
    fn remove(&self) -> io::Result<()> {
        let _g = self.store_lock.lock();
        remove_record(self.root, self.session)
    }
}

/// The `local_runner` block of the status.
pub fn status(
    slot: &Slot,
    marker: &Marker,
    cx: Option<(&Path, &BoundSession, Option<Record>)>,
) -> Value {
    let (marker_s, marker_detail) = match marker {
        Marker::Absent => ("absent", None),
        Marker::Accepted => ("accepted", None),
        Marker::Rejected(m) => ("rejected", Some(m.clone())),
    };
    let base = |state: RunnerState, detail: Option<String>| {
        json!({
            "marker": marker_s,
            "marker_detail": marker_detail,
            "available": false,
            "state": state,
            "detail": detail,
            "runner": null,
            "spaces_folder": null,
            "tools": TOOLS,
            "can_set_up": false,
            "can_reconnect": false,
            // This computer, before the server knows it, and the background
            // tasks an update or sign-out would stop.
            "platform": tasks::host_platform().to_value(),
            "running_tasks": slot.running_tasks(),
            // Tasks still being stopped after a sign-out, switch or exit.
            "stopping_tasks": slot.draining.stopping(),
            "task_reporting_issue": slot.tasks.as_ref().and_then(|t| t.reporting_issue()),
        })
    };
    let Some((root_path, h, rec)) = cx else {
        return base(RunnerState::Unavailable, Some(NO_SESSION.into()));
    };
    let live = slot.worker.as_ref().is_some_and(Handle::live);
    let off = rec.as_ref().is_none_or(|r| r.state == RecordState::Off);
    let mut n = match &slot.worker {
        Some(w) => w.note(),
        None => slot.last.clone().unwrap_or_else(|| {
            note(
                if off {
                    RunnerState::NotSetUp
                } else {
                    RunnerState::Idle
                },
                None,
            )
        }),
    };
    if n.detail.is_none() {
        n.detail = slot
            .tasks
            .as_ref()
            .and_then(|t| t.reporting_issue())
            .map(str::to_owned);
    }
    let mut v = base(n.state, n.detail);
    v["available"] = json!(true);
    v["spaces_folder"] =
        json!(spaces_path(root_path, &h.server_url, &h.account_id).to_string_lossy());
    if let Some(r) = rec.as_ref().filter(|r| r.state != RecordState::Off) {
        match &r.runner_id {
            Some(id) => v["runner"] = json!({"id": id, "name": r.name}),
            // The name an unconfirmed creation asked for: only a hint for
            // the person, never used to pick a runner.
            None if r.state != RecordState::Active => {
                v["unconfirmed_name"] = json!(r.name);
            }
            None => {}
        }
    }
    v["can_set_up"] = json!(!live && off);
    v["can_reconnect"] = json!(!live && !off);
    v
}

const NO_SESSION: &str = "Sign in to a Metro server to use this computer's runner.";

/// Start serving `runner_id` with `token`: the claim loop, and its task
/// table (kept if it is this runner's already).
async fn spawn(slot: &mut Slot, cx: &Ctx<'_>, runner_id: String, token: Secret) {
    // Like its table, the claim loop takes no job until a table of the same
    // runner that is still stopping has sent its last report.
    let gate = slot.draining.gate(&handoff_key(cx.session, &runner_id));
    let tasks = slot.tasks_for(cx, &runner_id, &token).await;
    slot.worker = Some(spawn_worker(cx, runner_id, token, tasks, gate));
}

fn spawn_worker(
    cx: &Ctx<'_>,
    runner_id: String,
    token: Secret,
    tasks: Arc<TaskHost>,
    gate: tasks::Gate,
) -> Handle {
    let (tx, rx) = watch::channel(false);
    let status = Arc::new(Mutex::new(note(RunnerState::Starting, None)));
    let live = Arc::new(Live::default());
    let spec = Spec {
        live: live.clone(),
        hosted: cx.api.clone(),
        root: cx.root.clone(),
        root_path: cx.root_path.to_path_buf(),
        data_root: cx.data_root.to_path_buf(),
        store_lock: cx.store_lock.clone(),
        session: cx.session.clone(),
        runner_id: runner_id.clone(),
        token,
        tasks,
        gate,
    };
    let crash_status = status.clone();
    let task = tokio::spawn({
        let status = status.clone();
        super::worker::supervise(
            rx,
            super::worker::FIRST_RESTART,
            move |delay| {
                eprintln!(
                    "metro-desktop: this computer's runner stopped unexpectedly; restarting in {}s",
                    delay.as_secs()
                );
                set(
                    &crash_status,
                    RunnerState::Failed,
                    Some(format!(
                        "This computer's runner stopped unexpectedly. Metro restarts it in {} s.",
                        delay.as_secs().max(1)
                    )),
                );
            },
            move |rx| run(spec.clone(), rx, status.clone()),
        )
    });
    Handle {
        stop: tx,
        task,
        status,
        runner_id,
        live,
    }
}

fn new_name() -> String {
    let mut b = [0u8; 3];
    rand::rng().fill_bytes(&mut b);
    let tag: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("Metro desktop on this computer ({tag})")
}

/// The manager couldn't get as far as starting this computer's runner
/// (`reason` says why). Shown in its status until the next start attempt.
pub(super) fn start_failed(slot: &mut Slot, reason: &str) {
    if !slot.worker.as_ref().is_some_and(Handle::live) {
        slot.set(note(RunnerState::Failed, Some(reason)));
    }
}

/// The start failure `reason` no longer applies (nothing was started
/// since): back to not started, unless something else was recorded.
pub(super) fn clear_start_failed(slot: &mut Slot, reason: &str) {
    if slot.worker.is_none()
        && slot
            .last
            .as_ref()
            .is_some_and(|n| n.state == RunnerState::Failed && n.detail.as_deref() == Some(reason))
    {
        slot.last = None;
    }
}

fn fs_failed(slot: &mut Slot, what: &str) {
    slot.set(note(
        RunnerState::Failed,
        Some(&format!(
            "Metro couldn't {what} for this computer's runner in its private folder."
        )),
    ));
}

/// After a session of this account is bound: resume the runner once it is
/// set up (on the own hosted server with the installer's marker, create it
/// the first time). Never recreates one that was revoked or deleted.
pub async fn ensure(slot: &mut Slot, cx: &Ctx<'_>) {
    if slot.worker.as_ref().is_some_and(Handle::live) {
        return;
    }
    if let Some(w) = slot.worker.take() {
        let n = w.note();
        w.stop().await;
        slot.set(n);
    }
    let rec = match cx.load() {
        Ok(r) => r,
        Err(_) => return fs_failed(slot, "read its record"),
    };
    match rec {
        None if cx.marker.accepted() && cx.session.is_hosted() => provision(slot, cx).await,
        None => slot.set(note(RunnerState::NotSetUp, None)),
        Some(r) => match r.state {
            RecordState::Off => slot.set(note(RunnerState::NotSetUp, None)),
            RecordState::Creating => interrupt(slot, cx, r),
            RecordState::Active => start(slot, cx, r).await,
            RecordState::Revoked => slot.set(note(RunnerState::Revoked, Some(REVOKED))),
            RecordState::Deleted => slot.set(note(RunnerState::Deleted, Some(DELETED))),
            RecordState::Interrupted => slot.set(note(RunnerState::Interrupted, Some(INTERRUPTED))),
        },
    }
}

/// The person explicitly asks to reconnect a runner that is set up here
/// (Set up creates the first one). Idempotent while the runner runs.
/// Otherwise, by id only, never by name:
///
/// - `choice`: a runner id the person picked from their own runner list;
///   it gets a new token and becomes this computer's runner.
/// - no `choice`: the recorded runner id, if any and still theirs, gets a
///   new token; with no usable id (deleted, or a creation whose answer was
///   lost) a new runner is created.
pub(super) async fn reconnect(
    slot: &mut Slot,
    cx: &Ctx<'_>,
    choice: Option<String>,
) -> Result<(), ToolsError> {
    if slot.worker.as_ref().is_some_and(Handle::live) {
        return match (&choice, running_id(slot)) {
            (Some(c), Some(id)) if c != id => Err(ToolsError::new(
                409,
                "runner_running",
                "This computer's runner is already running.",
            )),
            _ => Ok(()),
        };
    }
    if let Some(w) = slot.worker.take() {
        w.stop().await;
    }
    let rec = cx
        .load()
        .map_err(|_| super::fs_error("read the runner's record"))?;
    if rec.as_ref().is_none_or(|r| r.state == RecordState::Off) {
        return Err(ToolsError::new(
            409,
            "not_set_up",
            "This computer's runner isn't set up here. Use Set up.",
        ));
    }
    if let Some(r) = rec.as_ref().filter(|r| r.state == RecordState::Active) {
        if choice
            .as_ref()
            .is_some_and(|c| Some(c) != r.runner_id.as_ref())
        {
            return Err(ToolsError::new(
                409,
                "runner_running",
                "This computer already has a working runner.",
            ));
        }
        start(slot, cx, r.clone()).await;
        return failed_as_error(slot);
    }
    let target = choice
        .clone()
        .or_else(|| rec.as_ref().and_then(|r| r.runner_id.clone()));
    let Some(target) = target else {
        provision(slot, cx).await;
        return failed_as_error(slot);
    };
    let list = cx
        .api
        .personal_runners(&cx.session.token)
        .await
        .map_err(from_call)?;
    // Ids are unique on the server; exactly one or none.
    match list.into_iter().find(|r| r.id == target) {
        Some(info) => {
            let base = rec.unwrap_or_else(|| Record {
                server_url: cx.session.server_url.clone(),
                account_id: cx.session.account_id.clone(),
                name: info.name.clone(),
                state: RecordState::Interrupted,
                runner_id: None,
                token: None,
            });
            rotate_into(slot, cx, &base, &info).await?;
            Ok(())
        }
        None if choice.is_some() => Err(ToolsError::new(
            404,
            "not_found",
            "That runner isn't one of your personal runners.",
        )),
        None => {
            provision(slot, cx).await;
            failed_as_error(slot)
        }
    }
}

/// The person pressed Set up: create this computer's runner for this
/// server and account. Only while it isn't set up (or was turned off);
/// otherwise Reconnect is the way back.
pub(super) async fn setup(slot: &mut Slot, cx: &Ctx<'_>) -> Result<(), ToolsError> {
    if slot.worker.as_ref().is_some_and(Handle::live) {
        return Ok(());
    }
    let rec = cx
        .load()
        .map_err(|_| super::fs_error("read the runner's record"))?;
    if rec.as_ref().is_some_and(|r| r.state != RecordState::Off) {
        return Err(ToolsError::new(
            409,
            "already_set_up",
            "This computer's runner is already set up here. Use Reconnect.",
        ));
    }
    if let Some(w) = slot.worker.take() {
        w.stop().await;
    }
    provision(slot, cx).await;
    failed_as_error(slot)
}

/// The person deleted this computer's runner (`runner_id`) in Settings:
/// stop it and turn it off here. Only for the recorded runner, and only
/// once the server no longer lists it. Its Space folders stay.
pub(super) async fn forget(
    slot: &mut Slot,
    cx: &Ctx<'_>,
    runner_id: &str,
) -> Result<(), ToolsError> {
    let rec = cx
        .load()
        .map_err(|_| super::fs_error("read the runner's record"))?;
    let Some(mut rec) = rec.filter(|r| r.runner_id.as_deref() == Some(runner_id)) else {
        return Err(ToolsError::new(
            409,
            "runner_changed",
            "That isn't this computer's runner any more.",
        ));
    };
    let list = cx
        .api
        .personal_runners(&cx.session.token)
        .await
        .map_err(from_call)?;
    if list.iter().any(|r| r.id == runner_id) {
        return Err(ToolsError::new(
            409,
            "runner_exists",
            "Delete this computer's runner first.",
        ));
    }
    slot.stop().await;
    rec.state = RecordState::Off;
    rec.runner_id = None;
    rec.token = None;
    cx.save(&rec)
        .map_err(|_| super::fs_error("save the runner's record"))?;
    slot.set(note(RunnerState::NotSetUp, None));
    Ok(())
}

fn failed_as_error(slot: &Slot) -> Result<(), ToolsError> {
    match slot.last.as_ref() {
        Some(n) if n.state == RunnerState::Failed && slot.worker.is_none() => Err(ToolsError::new(
            502,
            "runner_failed",
            n.detail.clone().unwrap_or_default(),
        )),
        _ => Ok(()),
    }
}

/// An unconfirmed creation: stop as interrupted, keep any id we know.
fn interrupt(slot: &mut Slot, cx: &Ctx<'_>, rec: Record) {
    let mut r = rec;
    r.state = RecordState::Interrupted;
    r.token = None;
    if cx.save(&r).is_err() {
        return fs_failed(slot, "save its record");
    }
    slot.set(note(RunnerState::Interrupted, Some(INTERRUPTED)));
}

async fn start(slot: &mut Slot, cx: &Ctx<'_>, rec: Record) {
    let (Some(id), Some(token)) = (rec.runner_id.clone(), rec.token.clone()) else {
        return fs_failed(slot, "read its record");
    };
    // Still ours on the server? If the server says it's gone, say so and
    // don't recreate. If it can't be asked now, let the worker find out.
    match cx.api.personal_runners(&cx.session.token).await {
        Ok(list) if !list.iter().any(|r| r.id == id) => {
            let mut r = rec;
            r.state = RecordState::Deleted;
            r.token = None;
            let _ = cx.save(&r);
            slot.set(note(RunnerState::Deleted, Some(DELETED)));
            return;
        }
        Err(CallError::Unauthorized) => {
            slot.set(note(
                RunnerState::Failed,
                Some("The Metro server didn't accept this sign-in."),
            ));
            return;
        }
        _ => {}
    }
    spawn(slot, cx, id, token).await;
}

/// Create the runner (first time, or explicitly after it was deleted).
async fn provision(slot: &mut Slot, cx: &Ctx<'_>) {
    // A new registration starts with no tasks: any earlier runner's stop.
    slot.stop_tasks();
    let mut rec = Record {
        server_url: cx.session.server_url.clone(),
        account_id: cx.session.account_id.clone(),
        name: new_name(),
        state: RecordState::Creating,
        runner_id: None,
        token: None,
    };
    // The intent is on disk before the server can create anything.
    if cx.save(&rec).is_err() {
        return fs_failed(slot, "save its record");
    }
    slot.set(note(RunnerState::Starting, None));
    match cx
        .api
        .create_personal_runner(&cx.session.token, &rec.name)
        .await
    {
        Ok((info, token)) => {
            rec.state = RecordState::Active;
            rec.runner_id = Some(info.id.clone());
            rec.token = Some(token.clone());
            if cx.save(&rec).is_err() {
                // Nobody could use it: take it back if we can. If not, try
                // to remember its id (without a token) so the person can
                // reconnect to exactly that runner.
                if cx
                    .api
                    .delete_runner(&cx.session.token, &info.id)
                    .await
                    .is_ok()
                {
                    let _ = cx.remove();
                } else {
                    rec.state = RecordState::Interrupted;
                    rec.token = None;
                    let _ = cx.save(&rec);
                }
                return fs_failed(slot, "save its token");
            }
            spawn(slot, cx, info.id, token).await;
        }
        Err(CreateError {
            definite: true,
            error,
        }) => {
            // The server refused: nothing was created.
            let _ = cx.remove();
            slot.set(note(
                RunnerState::Failed,
                Some(&format!(
                    "The Metro server didn't create this computer's runner: {}",
                    error.message()
                )),
            ));
        }
        Err(CreateError {
            definite: false, ..
        }) => {
            // The answer was lost: the runner may or may not exist, and its
            // id is unknown. Don't guess.
            interrupt(slot, cx, rec);
        }
    }
}

/// Give `info` (our own runner) a new token, save it, start serving.
async fn rotate_into(
    slot: &mut Slot,
    cx: &Ctx<'_>,
    rec: &Record,
    info: &RunnerInfo,
) -> Result<(), ToolsError> {
    let previous = slot.before_rotation(&info.id).await;
    let token = match cx.api.rotate_runner(&cx.session.token, &info.id).await {
        Ok(t) => t,
        Err(e) => {
            slot.after_failed_rotation(previous).await;
            let err = from_call(e);
            slot.set(note(RunnerState::Failed, Some(&err.message)));
            return Err(err);
        }
    };
    let next = Record {
        server_url: rec.server_url.clone(),
        account_id: rec.account_id.clone(),
        name: info.name.clone(),
        state: RecordState::Active,
        runner_id: Some(info.id.clone()),
        token: Some(token.clone()),
    };
    if cx.save(&next).is_err() {
        // Nobody can use the new token after this app stops; until then
        // the tasks report with it.
        if let Some(t) = &slot.tasks {
            t.resume(token).await;
        }
        fs_failed(slot, "save its token");
        return Err(super::fs_error("save the runner's token"));
    }
    spawn(slot, cx, info.id.clone(), token).await;
    Ok(())
}

/// The runner is set up, the person is a member of `sid`, and whether this
/// runner (by id) is the one attached there.
async fn attached_to(cx: &Ctx<'_>, sid: &str) -> Result<bool, ToolsError> {
    if !valid_space_id(sid) {
        return Err(ToolsError::new(404, "not_found", "no such Space"));
    }
    let rec = cx
        .load()
        .map_err(|_| super::fs_error("read the runner's record"))?
        .filter(|r| r.state == RecordState::Active)
        .ok_or_else(|| {
            ToolsError::new(
                409,
                "runner_inactive",
                "This computer's runner isn't set up.",
            )
        })?;
    if cx
        .api
        .role(&cx.session.token, sid)
        .await
        .map_err(from_call)?
        .is_none()
    {
        return Err(ToolsError::new(404, "not_found", "no such Space"));
    }
    // By the stable runner id, never by display name.
    Ok(cx
        .api
        .space_runner_id(&cx.session.token, sid)
        .await
        .map_err(from_call)?
        .is_some_and(|id| Some(&id) == rec.runner_id.as_ref()))
}

/// The folder a Space's jobs use on this computer: `folder` (chosen or
/// default), `default_folder`, `custom`, and `folder_problem` when a chosen
/// folder can't be used now (its jobs then fail; nothing falls back).
fn folder_view(cx: &Ctx<'_>, sid: &str, attached: Option<bool>) -> Result<Value, ToolsError> {
    let default =
        spaces_path(cx.root_path, &cx.session.server_url, &cx.session.account_id).join(sid);
    let folders = cx.load_folders()?;
    let chosen = folders.get(sid);
    let problem = chosen.and_then(|p| {
        // Kept here but not (yet) held by the server: its jobs run nothing.
        if cx.api.folder_home() != FolderHome::Local {
            return Some(PENDING_FOLDER.to_owned());
        }
        chosen::recheck(p, sid, &cx.limits(), &as_others(&folders))
            .err()
            .map(|r| r.message)
    });
    let mut v = json!({
        "space_id": sid,
        "folder": chosen.unwrap_or(&default).to_string_lossy(),
        "default_folder": default.to_string_lossy(),
        "custom": chosen.is_some(),
        "folder_problem": problem,
        "tools": TOOLS,
    });
    if let Some(a) = attached {
        v["attached"] = json!(a);
    }
    Ok(v)
}

/// `POST /v1/local-tools/runner/spaces/{sid}/folder`: the Space's folder on
/// this computer (the default one created if needed) and whether this
/// runner serves it. Members only; attaching stays in the Space's runner
/// settings.
pub(super) async fn folder_for(cx: &Ctx<'_>, sid: &str) -> Result<Value, ToolsError> {
    let attached = attached_to(cx, sid).await?;
    {
        let _g = cx.store_lock.lock();
        space_folder(cx.root, cx.session, sid)
            .map_err(|_| super::fs_error("create the Space's folder"))?;
    }
    folder_view(cx, sid, Some(attached))
}

/// Only a server older than 0.7.5 leaves the choice to this computer. Any
/// other holds it: a choice made here would be a pending entry no job uses.
fn folders_are_local(cx: &Ctx<'_>) -> Result<(), ToolsError> {
    match cx.api.folder_home() {
        FolderHome::Local => Ok(()),
        FolderHome::Server => Err(ToolsError::new(
            409,
            "folders_on_server",
            "The Metro server holds the folder now: choose it in the Space's runner settings.",
        )),
        FolderHome::Unknown => Err(ToolsError::new(
            409,
            "folders_unknown",
            "Metro hasn't checked yet where this server keeps folders. Try again in a moment.",
        )),
    }
}

/// `PUT /v1/local-tools/runner/spaces/{sid}/folder` `{"path"}`: use `path`
/// for this Space's jobs from the next job on, only while this runner is
/// attached there. Moves nothing.
pub(super) async fn set_folder(cx: &Ctx<'_>, sid: &str, raw: &str) -> Result<Value, ToolsError> {
    folders_are_local(cx)?;
    if !attached_to(cx, sid).await? {
        return Err(ToolsError::new(
            409,
            "not_attached",
            "This computer's runner isn't attached to this Space.",
        ));
    }
    {
        let _g = cx.store_lock.lock();
        let mut folders = load_folders(cx.root, cx.session)
            .map_err(|_| super::fs_error("read the folders chosen for this computer's runner"))?;
        let canon = chosen::check(raw, sid, &cx.limits(), &as_others(&folders))
            .map_err(|r| ToolsError::new(422, r.code, r.message))?;
        folders.insert(sid.to_owned(), canon);
        if folders.len() > MAX_FOLDERS {
            return Err(ToolsError::new(422, "too_many", "Too many chosen folders."));
        }
        save_folders(cx.root, cx.session, &folders)
            .map_err(|_| super::fs_error("save the folder chosen for this Space"))?;
    }
    folder_view(cx, sid, Some(true))
}

/// `DELETE /v1/local-tools/runner/spaces/{sid}/folder`: back to the default
/// folder from the next job on. Local only; moves nothing.
pub(super) fn clear_folder(cx: &Ctx<'_>, sid: &str) -> Result<Value, ToolsError> {
    folders_are_local(cx)?;
    if !valid_space_id(sid) {
        return Err(ToolsError::new(404, "not_found", "no such Space"));
    }
    {
        let _g = cx.store_lock.lock();
        let mut folders = load_folders(cx.root, cx.session)
            .map_err(|_| super::fs_error("read the folders chosen for this computer's runner"))?;
        if folders.remove(sid).is_some() {
            save_folders(cx.root, cx.session, &folders).map_err(|_| {
                super::fs_error("save the folders chosen for this computer's runner")
            })?;
        }
    }
    folder_view(cx, sid, None)
}

/// `GET /v1/local-tools/runner/folders`: every chosen folder, including
/// those of Spaces this runner is no longer attached to.
pub(super) fn list_folders(cx: &Ctx<'_>) -> Result<Value, ToolsError> {
    let folders = cx.load_folders()?;
    let rows: Vec<Value> = folders
        .iter()
        .map(|(sid, p)| json!({"space_id": sid, "folder": p.to_string_lossy()}))
        .collect();
    Ok(json!({ "folders": rows }))
}

// ---------------------------------------------------------------------------
// The worker
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Spec {
    hosted: Hosted,
    root: Arc<File>,
    root_path: PathBuf,
    data_root: PathBuf,
    store_lock: Arc<Mutex<()>>,
    session: BoundSession,
    runner_id: String,
    token: Secret,
    live: Arc<Live>,
    /// This runner record's background tasks.
    tasks: Arc<TaskHost>,
    /// Tables of this runner still stopping: no claim before they're done.
    gate: tasks::Gate,
}

fn set(status: &Mutex<Note>, state: RunnerState, detail: Option<String>) {
    if let Ok(mut s) = status.lock() {
        s.state = state;
        s.detail = detail;
    }
}

async fn pause(rx: &mut watch::Receiver<bool>, d: Duration) -> bool {
    if *rx.borrow() {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(d) => !*rx.borrow(),
        _ = rx.changed() => false,
    }
}

async fn run(spec: Spec, mut rx: watch::Receiver<bool>, status: Arc<Mutex<Note>>) {
    tokio::select! {
        _ = tasks::pass(spec.gate.clone()) => {}
        _ = rx.changed() => return,
    }
    let mut backoff = Duration::from_millis(500);
    let mut reporter = Reporter::default();
    // Where folders live, and the ones the server didn't hold yet: asked
    // until the server has dealt with them, then no more. Until then a Space
    // listed in `folders.json` runs nothing without its folder.
    let mut synced = false;
    let mut next_sync = std::time::Instant::now();
    loop {
        if *rx.borrow() {
            break;
        }
        if !synced && std::time::Instant::now() >= next_sync {
            synced = sync_legacy_folders(&spec).await;
            next_sync = std::time::Instant::now() + Duration::from_secs(30);
        }
        reporter.tick(&spec).await;
        let stamp = spec.tasks.claim_stamp(&spec.token);
        let advertised = spec.tasks.advertise_claim(stamp);
        let claim = tokio::select! {
            c = spec.hosted.claim_as_runner(&spec.token, tasks::host_platform(), advertised.then(|| spec.tasks.instance())) => c,
            _ = rx.changed() => break,
        };
        let claim = claim.map(|(claim, offer)| {
            let can_start = advertised && spec.tasks.observe_claim(stamp, offer);
            match claim {
                Claim::Job(job) if job.tool == metro_runner_ext::tasks::START_JOB && !can_start =>
                    Claim::Invalid {
                        id: job.id,
                        reason: "The runner has not confirmed task reporting for this claim; no command was started.".into(),
                    },
                claim => claim,
            }
        });
        match claim {
            Ok(Claim::Idle) => {
                set(&status, RunnerState::Online, None);
                backoff = Duration::from_millis(500);
                if !pause(&mut rx, IDLE_POLL).await {
                    break;
                }
            }
            Ok(Claim::Invalid { id, reason }) => {
                set(&status, RunnerState::Online, None);
                if !report(&spec, &mut rx, &status, &id, false, &reason).await {
                    break;
                }
            }
            Ok(Claim::Job(job)) => {
                set(&status, RunnerState::Online, None);
                let (ok, output) = execute(&spec, &job, rx.clone()).await;
                if !report(&spec, &mut rx, &status, &job.id, ok, &output).await {
                    break;
                }
            }
            Err(CallError::Unauthorized) => {
                mark_revoked(&spec, &status);
                break;
            }
            Err(e) => {
                set(&status, RunnerState::Offline, Some(e.message()));
                if !pause(&mut rx, backoff).await {
                    break;
                }
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }
    if let Ok(mut s) = status.lock()
        && s.state != RunnerState::Revoked
    {
        s.state = RunnerState::Stopped;
    }
}

async fn report(
    spec: &Spec,
    rx: &mut watch::Receiver<bool>,
    status: &Mutex<Note>,
    id: &str,
    ok: bool,
    output: &str,
) -> bool {
    let mut delay = Duration::from_millis(250);
    for _ in 0..RESULT_ATTEMPTS {
        match spec.hosted.post_result(&spec.token, id, ok, output).await {
            Ok(()) => return true,
            Err(CallError::Unauthorized) => {
                mark_revoked(spec, status);
                return false;
            }
            Err(CallError::Unreachable(_)) => {
                if !pause(rx, delay).await {
                    return false;
                }
                delay = (delay * 2).min(Duration::from_secs(5));
            }
            Err(_) => return true,
        }
    }
    true
}

/// The server refused the token: record it (only if the record still holds
/// this same runner and token) and stop. Never asks for a new one.
fn mark_revoked(spec: &Spec, status: &Mutex<Note>) {
    set(status, RunnerState::Revoked, Some(REVOKED.into()));
    let _g = spec.store_lock.lock();
    if let Ok(Some(mut r)) = load(&spec.root, &spec.session)
        && r.state == RecordState::Active
        && r.runner_id.as_deref() == Some(spec.runner_id.as_str())
        && r.token.as_ref().map(Secret::expose) == Some(spec.token.expose())
    {
        r.state = RecordState::Revoked;
        r.token = None;
        let _ = save(&spec.root, &spec.session, &r);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathArgs {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: String,
    content: String,
    /// The Files tab's conflict check (`files_v1`, [`metro_runner_ext::files`]).
    #[serde(default)]
    expected_sha256: Option<String>,
}

/// Parse a job's arguments object into `T`.
fn args<T: for<'de> Deserialize<'de>>(v: &Value) -> Result<T, String> {
    match v.as_object() {
        Some(m) => serde_json::from_value(Value::Object(Map::clone(m)))
            .map_err(|e| format!("invalid arguments: {e}")),
        None => Err("arguments must be a JSON object".into()),
    }
}

enum Call {
    Files(String, Option<String>),
    Write(WriteArgs),
    Shell(shell::Request),
    Mcp(String),
    TaskStart(metro_runner_ext::tasks::StartArgs),
    /// `project.context` (`project_v1`).
    Project,
    /// `skill.read` with `source: "project"`.
    ProjectSkill,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

async fn execute(spec: &Spec, job: &Job, stop: watch::Receiver<bool>) -> (bool, String) {
    // Protocol 2: every job names its Space. No Space, or one that can't be
    // a folder name, touches nothing.
    let Some(sid) = job.space_id.clone().filter(|s| valid_space_id(s)) else {
        return (
            false,
            "refusing job: it doesn't name a valid Space for this runner".into(),
        );
    };
    let tool = job.tool.as_str();
    if metro_runner_ext::chosen::is_folder_job(tool) {
        let s = spec.clone();
        let (t, a) = (tool.to_owned(), job.arguments.clone());
        return tokio::task::spawn_blocking(move || folder_control(&s, &t, &a))
            .await
            .unwrap_or_else(|_| (false, "internal error in this computer's runner".into()));
    }
    let call = match tool {
        "workspace.list" | "workspace.read" => {
            args::<PathArgs>(&job.arguments).map(|a| Call::Files(tool.to_owned(), a.path))
        }
        "workspace.write" => args::<WriteArgs>(&job.arguments).map(Call::Write),
        "workspace.shell" => shell::parse(&job.arguments).map(Call::Shell),
        metro_runner_ext::tasks::START_JOB => match job.arguments.as_object() {
            Some(m) => metro_runner_ext::tasks::StartArgs::parse(m).map(Call::TaskStart),
            None => Err("arguments must be a JSON object".into()),
        },
        metro_runner_ext::project::CONTEXT_JOB => {
            args::<NoArgs>(&job.arguments).map(|_| Call::Project)
        }
        // A project skill lives in the job's folder: checked and opened
        // below, like a file job.
        "skill.read" if runner_ext::is_project_skill(&job.arguments) => Ok(Call::ProjectSkill),
        "skill.read" => {
            let s = spec.clone();
            let a = job.arguments.clone();
            // The skills folder must stay clear of every chosen folder: the
            // job brings them all.
            let mut job_others = Choice {
                chat: job.chat,
                folder: job.folder.as_deref(),
                others: &job.others,
            }
            .others_paths();
            job_others.extend(job.folder.iter().map(|f| (sid.clone(), PathBuf::from(f))));
            let r = tokio::task::spawn_blocking(move || {
                let (file, limits_home, _) = ext_inputs(&s);
                let others = job_others;
                let limits = Limits {
                    home: limits_home,
                    data_root: &s.data_root,
                    protected: &[],
                    roots: None,
                };
                runner_ext::skill_read(&file, &a, &limits, &others)
            })
            .await
            .unwrap_or_else(|_| (false, "internal error in this computer's runner".into()));
            return (
                r.0,
                super::worker::truncate_utf8(r.1, super::worker::MAX_OUTPUT_BYTES),
            );
        }
        "workspace.mcp_list" | "workspace.mcp" => Ok(Call::Mcp(tool.to_owned())),
        _ => {
            return (
                false,
                format!("{} {NOT_OFFERED}", crate::secret::clean_line(tool, 64)),
            );
        }
    };
    let call = match call {
        Ok(c) => c,
        Err(e) => return (false, e),
    };
    // Opened fresh per job, without following links: this Space's folder.
    let s = spec.clone();
    let job_sid = sid.clone();
    let (chat, folder, others) = (job.chat, job.folder.clone(), job.others.clone());
    let opened = tokio::task::spawn_blocking(move || {
        job_folder(
            &s,
            &sid,
            &Choice {
                chat,
                folder: folder.as_deref(),
                others: &others,
            },
        )
    })
    .await;
    let (dir, path) = match opened {
        Ok(Ok(d)) => d,
        Ok(Err(m)) => return (false, m),
        Err(_) => return (false, "internal error in this computer's runner".into()),
    };
    let r = match call {
        Call::Shell(req) => shell::run(&req, &dir, &path, stop, job_ended(spec, &job.id)).await,
        // The folder is checked as for any job, now; the task keeps running
        // there afterwards without another check.
        Call::TaskStart(a) => match spec.tasks.start(&job_sid, &a, &dir, &path).await {
            Ok(r) => (true, r.to_json()),
            Err(e) => (false, format!("workspace.task_start: {e}")),
        },
        Call::Files(tool, p) => {
            in_folder(dir, move |ws| super::worker::run_tool(ws, &tool, p)).await
        }
        Call::Write(a) => in_folder(dir, move |ws| write_tool(ws, &a)).await,
        Call::Project => in_folder(dir, runner_ext::project_context).await,
        Call::ProjectSkill => {
            let a = job.arguments.clone();
            in_folder(dir, move |ws| runner_ext::project_skill_read(ws, &a)).await
        }
        Call::Mcp(tool) => {
            let s = spec.clone();
            let file = tokio::task::spawn_blocking(move || ext_inputs(&s).0)
                .await
                .unwrap_or_else(|_| Err("internal error in this computer's runner".into()));
            match runner_ext::mcp_job(&file, &tool, &job.arguments) {
                Ok((server, op)) => match only_space(spec, &job_sid).await {
                    Ok(()) => runner_ext::mcp_run(server, op, &dir, &path, &spec.live, stop).await,
                    Err(e) => (false, e.into()),
                },
                Err(e) => (false, e),
            }
        }
    };
    (
        r.0,
        super::worker::truncate_utf8(r.1, super::worker::MAX_OUTPUT_BYTES),
    )
}

const MCP_ONE_SPACE: &str = "This computer's runner runs MCP servers only while it is \
     attached to exactly one Space; it ran none.";
const MCP_UNCONFIRMED: &str = "This computer's runner couldn't confirm that it is attached only to \
     this Space, so it ran no MCP server.";

/// MCP runs unsandboxed as this person, so besides the server's check this
/// runner asks again, before each MCP job, which Spaces it serves: exactly
/// `sid`, or nothing runs.
async fn only_space(spec: &Spec, sid: &str) -> Result<(), &'static str> {
    match spec
        .hosted
        .runner_space_ids(&spec.session.token, &spec.runner_id)
        .await
    {
        Ok(ids) => one_space(&ids, sid),
        Err(_) => Err(MCP_UNCONFIRMED),
    }
}

fn one_space(ids: &[String], sid: &str) -> Result<(), &'static str> {
    // A Chat's scope id is its own (`c-…`); the server lists a Chat served
    // by this runner only as a count, which `runner_space_ids` shows as
    // `chat`.
    let is_chat = sid.starts_with("c-");
    match ids {
        [one] if one == sid || (is_chat && one == "chat") => Ok(()),
        _ => Err(MCP_ONE_SPACE),
    }
}

/// Finishes once the server says the job is over, asked every
/// [`HEARTBEAT`].
async fn job_ended(spec: &Spec, id: &str) {
    loop {
        tokio::time::sleep(HEARTBEAT).await;
        if !spec.hosted.heartbeat(&spec.token, id).await {
            return;
        }
    }
}

async fn in_folder(
    dir: File,
    f: impl FnOnce(&Folder) -> (bool, String) + Send + 'static,
) -> (bool, String) {
    tokio::task::spawn_blocking(move || f(&Folder::from_handle(dir)))
        .await
        .unwrap_or_else(|_| (false, "internal error in this computer's runner".into()))
}

fn write_tool(ws: &Folder, a: &WriteArgs) -> (bool, String) {
    match ws.write_if(&a.path, a.content.as_bytes(), a.expected_sha256.as_deref()) {
        Ok(w) => (true, format!("wrote {} bytes to {}", w.bytes, w.path)),
        Err(e) => (false, format!("workspace.write {:?}: {e}", a.path)),
    }
}

/// The runner's config file, the home folder and the chosen Space folders
/// (what a skills folder is checked against), read now.
type ExtInputs = (
    Result<metro_runner_ext::file::RunnerFile, String>,
    Option<PathBuf>,
    Vec<(String, PathBuf)>,
);

fn ext_inputs(spec: &Spec) -> ExtInputs {
    let _g = spec.store_lock.lock();
    let file = identity_handle(&spec.root, &spec.session, true)
        .map_err(|_| "this computer's runner folder can't be opened".to_string())
        .and_then(|d| runner_ext::load(&d));
    let others = load_folders(&spec.root, &spec.session)
        .map(|f| as_others(&f))
        .unwrap_or_default();
    (file, Limits::home_from_env(), others)
}

/// Sends the MCP server and skill report when it changes, and again every
/// [`RESEND_EVERY`]; reads the config again every [`REPORT_EVERY`].
#[derive(Default)]
struct Reporter {
    checked: Option<std::time::Instant>,
    sent: Option<(String, std::time::Instant)>,
    unsupported: bool,
}

impl Reporter {
    async fn tick(&mut self, spec: &Spec) {
        if self.unsupported || self.checked.is_some_and(|t| t.elapsed() < REPORT_EVERY) {
            return;
        }
        self.checked = Some(std::time::Instant::now());
        let s = spec.clone();
        let Ok(body) = tokio::task::spawn_blocking(move || {
            let (file, home, others) = ext_inputs(&s);
            let limits = Limits {
                home,
                data_root: &s.data_root,
                protected: &[],
                roots: None,
            };
            runner_ext::report(&file, &s.live, &limits, &others).to_json()
        })
        .await
        else {
            return;
        };
        if self
            .sent
            .as_ref()
            .is_some_and(|(b, t)| *b == body && t.elapsed() < RESEND_EVERY)
        {
            return;
        }
        match spec.hosted.post_capabilities(&spec.token, &body).await {
            Ok(true) => self.sent = Some((body, std::time::Instant::now())),
            // A server older than 0.7.0.
            Ok(false) => self.unsupported = true,
            // Tried again at the next check.
            Err(_) => {}
        }
    }
}

/// `GET /v1/local-tools/runner/config`: this runner's MCP servers and
/// skills folder, as stored on this computer (never env values).
pub(super) fn config_view(slot: &Slot, cx: &Ctx<'_>) -> Result<Value, ToolsError> {
    let others = as_others(&cx.load_folders()?);
    let file = {
        let _g = cx.store_lock.lock();
        identity_handle(cx.root, cx.session, true)
            .map_err(|_| super::fs_error("open this computer's runner folder"))
            .map(|d| runner_ext::load(&d))?
    };
    let path = cx
        .root_path
        .join(RUNNER_DIR)
        .join(identity_dir(&cx.session.server_url, &cx.session.account_id))
        .join(runner_ext::CONFIG);
    let none = Live::default();
    let live = slot.worker.as_ref().map_or(&none, |w| &*w.live);
    Ok(runner_ext::view(&file, &path, live, &cx.limits(), &others))
}

/// A config change from the bridge.
pub(super) enum ConfigEdit<'b> {
    PutServer(&'b str, &'b [u8]),
    DeleteServer(&'b str),
    Skills(Option<String>),
}

pub(super) fn config_edit(
    slot: &Slot,
    cx: &Ctx<'_>,
    edit: ConfigEdit<'_>,
) -> Result<Value, ToolsError> {
    let others = as_others(&cx.load_folders()?);
    {
        let _g = cx.store_lock.lock();
        let dir = identity_handle(cx.root, cx.session, true)
            .map_err(|_| super::fs_error("open this computer's runner folder"))?;
        match edit {
            ConfigEdit::PutServer(name, body) => runner_ext::put_server(&dir, name, body)?,
            ConfigEdit::DeleteServer(name) => runner_ext::delete_server(&dir, name)?,
            ConfigEdit::Skills(path) => {
                runner_ext::set_skills(&dir, path.as_deref(), &cx.limits(), &others)?
            }
        }
    }
    config_view(slot, cx)
}

/// The runner id the worker serves, if one runs (tests, status).
pub fn running_id(slot: &Slot) -> Option<&str> {
    slot.worker
        .as_ref()
        .filter(|w| !w.task.is_finished())
        .map(|w| w.runner_id.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_must_be_an_empty_regular_file() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("app");
        std::fs::create_dir(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(check_marker_at(&dir), Marker::Absent);
        std::fs::write(dir.join(MARKER), b"x").unwrap();
        assert!(matches!(check_marker_at(&dir), Marker::Rejected(_)));
        std::fs::write(dir.join(MARKER), b"").unwrap();
        assert_eq!(check_marker_at(&dir), Marker::Accepted);
        std::fs::remove_file(dir.join(MARKER)).unwrap();
        std::fs::create_dir(dir.join(MARKER)).unwrap();
        assert!(matches!(check_marker_at(&dir), Marker::Rejected(_)));
        std::fs::remove_dir(dir.join(MARKER)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let real = t.path().join("real");
            std::fs::write(&real, b"").unwrap();
            symlink(&real, dir.join(MARKER)).unwrap();
            assert!(matches!(check_marker_at(&dir), Marker::Rejected(_)));
            std::fs::remove_file(dir.join(MARKER)).unwrap();
            // Hard link to a file elsewhere.
            std::fs::hard_link(&real, dir.join(MARKER)).unwrap();
            assert!(matches!(check_marker_at(&dir), Marker::Rejected(_)));
            std::fs::remove_file(dir.join(MARKER)).unwrap();
            // A folder others can write to.
            std::fs::write(dir.join(MARKER), b"").unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
            assert!(matches!(check_marker_at(&dir), Marker::Rejected(_)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn mac_layout_and_private_dedicated_parent() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let t = tempfile::tempdir().unwrap();
        let parent = t.path().join("Metro");
        let exe_dir = parent.join("Metro.app").join("Contents").join("MacOS");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (p, app) = mac_install_parent(&exe_dir).unwrap();
        assert_eq!(p, parent);
        assert_eq!(app, "Metro.app");
        assert_eq!(check_mac(&p, &app, uid), Marker::Absent);
        std::fs::write(parent.join(MARKER), b"").unwrap();
        assert_eq!(check_mac(&p, &app, uid), Marker::Accepted);
        // Not inside the bundle, not under another bundle, right shape only.
        assert!(mac_install_parent(&parent.join("Metro.app/Contents")).is_err());
        assert!(
            mac_install_parent(&t.path().join("x/Outer.app/In/Metro.app/Contents/MacOS")).is_err()
        );
        assert!(mac_install_parent(&t.path().join("x/Metro/Contents/MacOS")).is_err());
        // Something else in the folder: not dedicated.
        std::fs::write(parent.join("other.txt"), b"").unwrap();
        assert!(matches!(check_mac(&p, &app, uid), Marker::Rejected(_)));
        std::fs::remove_file(parent.join("other.txt")).unwrap();
        std::fs::write(parent.join(".DS_Store"), b"").unwrap();
        assert_eq!(check_mac(&p, &app, uid), Marker::Accepted);
        // Not private, or not ours.
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(check_mac(&p, &app, uid), Marker::Rejected(_)));
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(
            check_mac(&p, &app, uid.wrapping_add(1)),
            Marker::Rejected(_)
        ));
        // Marker not empty.
        std::fs::write(parent.join(MARKER), b"1").unwrap();
        assert!(matches!(check_mac(&p, &app, uid), Marker::Rejected(_)));
    }

    #[test]
    fn identity_dirs_differ_by_server_and_account() {
        let a = identity_dir("http://127.0.0.1:1", "local");
        assert_eq!(a.len(), 32);
        assert_ne!(a, identity_dir("http://127.0.0.1:2", "local"));
        assert_ne!(a, identity_dir("http://127.0.0.1:1", "other"));
    }

    #[test]
    fn one_server_spelled_differently_keeps_one_runner_record() {
        let t = tempfile::tempdir().unwrap();
        let root = crate::desktop_tools::store::open_root(&t.path().join("tools")).unwrap();
        let tok = Secret::new("bearer");
        let session = |url: &str| BoundSession::signed_in(url, &tok, "alice").unwrap();
        // An earlier build keyed it by the URL as typed.
        let old = "https://Metro.Example:443/";
        let earlier = BoundSession {
            server_url: old.trim_end_matches('/').into(),
            legacy_url: None,
            ..session(old)
        };
        let rec = Record {
            server_url: earlier.server_url.clone(),
            account_id: "alice".into(),
            name: "n".into(),
            state: RecordState::Active,
            runner_id: Some("rn-1".into()),
            token: Some(Secret::new("metro_rt_v2_secret")),
        };
        save(&root, &earlier, &rec).unwrap();
        std::fs::create_dir_all(
            spaces_path(
                t.path().join("tools").as_path(),
                &earlier.server_url,
                "alice",
            )
            .join("s-1"),
        )
        .unwrap();
        // Now every spelling is the same server: the old record is found,
        // moved under the one name with its folders, and rewritten.
        for url in [old, "https://metro.example", "HTTPS://METRO.EXAMPLE/"] {
            let h = session(url);
            assert_eq!(h.server_url(), "https://metro.example");
            let back = load(&root, &h).unwrap().expect("the earlier record");
            assert_eq!(back.runner_id.as_deref(), Some("rn-1"));
            assert_eq!(back.server_url, "https://metro.example");
        }
        let tools = t.path().join("tools");
        assert!(
            spaces_path(&tools, "https://metro.example", "alice")
                .join("s-1")
                .is_dir()
        );
        assert_eq!(
            std::fs::read_dir(tools.join(RUNNER_DIR)).unwrap().count(),
            1
        );
        // A path keeps its case; only the trailing slash goes.
        assert_eq!(
            session("http://10.0.0.2:8080/Metro/").server_url(),
            "http://10.0.0.2:8080/Metro"
        );
        assert_ne!(
            session("https://metro.example:8443").server_url(),
            "https://metro.example"
        );
    }

    fn spec(t: &Path) -> Spec {
        spec_with(t, Hosted::new("http://127.0.0.1:9").unwrap())
    }

    fn spec_with(t: &Path, hosted: Hosted) -> Spec {
        let tools = t.join("data").join("local-tools");
        Spec {
            hosted,
            root: Arc::new(crate::desktop_tools::store::open_root(&tools).unwrap()),
            root_path: tools,
            data_root: t.join("data"),
            store_lock: Arc::new(Mutex::new(())),
            session: BoundSession::signed_in("http://127.0.0.1:9", &Secret::new("s"), "alice")
                .unwrap(),
            runner_id: "rn-1".into(),
            token: Secret::new("metro_rt_v2_x"),
            live: Arc::new(Live::default()),
            tasks: TaskHost::new(
                "rn-1",
                "k",
                Hosted::new("http://127.0.0.1:9").unwrap(),
                Secret::new("metro_rt_v2_x"),
                None,
                Vec::new(),
            ),
            gate: Vec::new(),
        }
    }

    async fn call(spec: &Spec, tool: &str, args: Value) -> (bool, String) {
        call_in(spec, tool, args, None, false).await
    }

    /// A job as the server sends it: with the folder its assignment chose.
    async fn call_in(
        spec: &Spec,
        tool: &str,
        args: Value,
        folder: Option<&Path>,
        chat: bool,
    ) -> (bool, String) {
        let job = Job {
            id: "j1".into(),
            tool: tool.into(),
            arguments: args,
            space_id: Some(if chat { "c-chat" } else { "s-a" }.into()),
            chat,
            folder: folder.map(|f| f.to_string_lossy().into_owned()),
            others: Vec::new(),
        };
        let (_tx, rx) = watch::channel(false);
        execute(spec, &job, rx).await
    }

    #[tokio::test]
    async fn jobs_use_the_chosen_folder_or_the_default_never_both() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let default = spaces_path(&s.root_path, "http://127.0.0.1:9", "alice").join("s-a");
        let (ok, out) = call(
            &s,
            "workspace.write",
            json!({"path": "notes/a.md", "content": "hello"}),
        )
        .await;
        assert!(ok, "{out}");
        assert_eq!(out, "wrote 5 bytes to notes/a.md");
        assert_eq!(std::fs::read(default.join("notes/a.md")).unwrap(), b"hello");
        let (ok, out) = call(&s, "workspace.read", json!({"path": "notes/a.md"})).await;
        assert_eq!((ok, out.as_str()), (true, "hello"));
        #[cfg(unix)]
        {
            let (ok, out) = call(&s, "workspace.shell", json!({"command": "cat notes/a.md"})).await;
            assert!(ok, "{out}");
            assert!(out.starts_with("exit: 0\n--- stdout ---\nhello\n"), "{out}");
        }

        // A chosen folder (the server sends it with the job): the job runs
        // there; nothing was moved.
        let chosen = chosen::canonical(t.path()).unwrap().join("project");
        std::fs::create_dir(&chosen).unwrap();
        let (ok, out) = call_in(
            &s,
            "workspace.write",
            json!({"path": "b.txt", "content": "b"}),
            Some(&chosen),
            false,
        )
        .await;
        assert!(ok, "{out}");
        assert!(chosen.join("b.txt").is_file());
        assert!(!default.join("b.txt").exists());
        assert!(default.join("notes/a.md").is_file());
        let (ok, out) = call_in(&s, "workspace.list", json!({}), Some(&chosen), false).await;
        assert!(
            ok && out.contains("b.txt") && !out.contains("notes"),
            "{out}"
        );
        #[cfg(unix)]
        {
            let (ok, out) = call_in(
                &s,
                "workspace.shell",
                json!({"command": "pwd"}),
                Some(&chosen),
                false,
            )
            .await;
            assert!(ok, "{out}");
            assert!(out.contains(&format!("\n{}\n", chosen.display())), "{out}");
        }

        // Gone: the job fails visibly; the default folder isn't used instead.
        std::fs::remove_dir_all(&chosen).unwrap();
        let (ok, out) = call_in(
            &s,
            "workspace.write",
            json!({"path": "c.txt", "content": "c"}),
            Some(&chosen),
            false,
        )
        .await;
        assert!(!ok);
        assert!(out.contains("folder chosen for this Space"), "{out}");
        assert!(!default.join("c.txt").exists());
        // A path that could rewrite a sandbox mount: refused here too.
        let comma = chosen::canonical(t.path())
            .unwrap()
            .join("p,source=")
            .join("x");
        std::fs::create_dir_all(&comma).unwrap();
        let (ok, out) = call_in(
            &s,
            "workspace.write",
            json!({"path": "c.txt", "content": "c"}),
            Some(&comma),
            false,
        )
        .await;
        assert!(!ok && out.contains("comma"), "{out}");
        assert!(!comma.join("c.txt").exists() && !default.join("c.txt").exists());
        // No folder in the job: the default again.
        let (ok, out) = call(&s, "workspace.list", json!({"path": "notes"})).await;
        assert!(ok && out.contains("a.md"), "{out}");
        // A Chat that chose nothing works in its own default folder, apart
        // from every Space's.
        let (ok, out) = call_in(
            &s,
            "workspace.write",
            json!({"path": "chat.txt", "content": "chat"}),
            None,
            true,
        )
        .await;
        assert!(ok, "{out}");
        let chat_default = default.parent().unwrap().join("c-chat");
        assert_eq!(
            std::fs::read_to_string(chat_default.join("chat.txt")).unwrap(),
            "chat"
        );
        assert!(!default.join("chat.txt").exists());
        let (ok, out) = call_in(&s, "workspace.list", json!({}), None, true).await;
        assert!(
            ok && out.contains("chat.txt") && !out.contains("notes"),
            "{out}"
        );
    }

    #[tokio::test]
    async fn the_runner_config_limits_chosen_folders_and_a_broken_one_refuses_them() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let base = chosen::canonical(t.path()).unwrap();
        let (a, b) = (base.join("allowed/a"), base.join("elsewhere"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let write_config = |json: &str| {
            let dir = identity_handle(&s.root, &s.session, true).unwrap();
            write_atomic(
                &dir,
                super::runner_ext::CONFIG,
                "runner.json.tmp",
                json.as_bytes(),
            )
            .unwrap();
        };
        write_config(&json!({"folder_roots": [base.join("allowed")]}).to_string());
        let (ok, out) = call_in(&s, "workspace.list", json!({}), Some(&a), false).await;
        assert!(ok, "{out}");
        let (ok, out) = call_in(&s, "workspace.list", json!({}), Some(&b), false).await;
        assert!(!ok && out.contains("allows"), "{out}");
        // The check and the browser answer with the same rule.
        let (ok, out) = call_in(
            &s,
            "folder.check",
            json!({"scope": "s-a", "folder": b, "others": []}),
            None,
            false,
        )
        .await;
        assert!(!ok && out.contains("folder_outside_roots"), "{out}");
        let (ok, out) = call_in(
            &s,
            "folder.list",
            json!({"scope": "s-a", "path": base.join("allowed"), "others": []}),
            None,
            false,
        )
        .await;
        assert!(ok && out.contains("\"name\":\"a\""), "{out}");
        // A root that can't be used refuses every chosen folder, not just
        // the ones outside it.
        write_config(&json!({"folder_roots": [base.join("missing")]}).to_string());
        let (ok, out) = call_in(&s, "workspace.list", json!({}), Some(&a), false).await;
        assert!(!ok && out.contains("can't be used"), "{out}");
        write_config("{not json");
        let (ok, out) = call_in(&s, "workspace.list", json!({}), Some(&a), false).await;
        assert!(!ok && out.contains("can't be read"), "{out}");
        // Default-folder jobs don't depend on it.
        let (ok, _) = call(&s, "workspace.list", json!({})).await;
        assert!(ok);
    }

    /// A server that answers `POST /v1/runner/folders/import` with `status`
    /// and `body`; its base URL.
    async fn import_server(status: u16, body: Value) -> String {
        let app = axum::Router::new().route(
            "/v1/runner/folders/import",
            axum::routing::post(move || {
                let body = body.clone();
                async move {
                    (
                        reqwest::StatusCode::from_u16(status).unwrap(),
                        axum::Json(body),
                    )
                }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        url
    }

    fn legacy(s: &Spec, entries: &[(&str, &Path)]) {
        let folders: BTreeMap<String, PathBuf> = entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_path_buf()))
            .collect();
        save_folders(&s.root, &s.session, &folders).unwrap();
    }

    fn pending(s: &Spec) -> Vec<String> {
        load_folders(&s.root, &s.session)
            .unwrap()
            .keys()
            .cloned()
            .collect()
    }

    /// A job for Space `sid` as the server sends it once it holds folders:
    /// no folder in it for a Space it doesn't have one for.
    async fn call_for(spec: &Spec, sid: &str, tool: &str, args: Value) -> (bool, String) {
        let job = Job {
            id: "j1".into(),
            tool: tool.into(),
            arguments: args,
            space_id: Some(sid.into()),
            chat: false,
            folder: None,
            others: Vec::new(),
        };
        let (_tx, rx) = watch::channel(false);
        execute(spec, &job, rx).await
    }

    #[tokio::test]
    async fn an_unreadable_folders_file_refuses_every_job_without_a_folder() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let dir = identity_handle(&s.root, &s.session, true).unwrap();
        write_atomic(&dir, FOLDERS, FOLDERS_TMP, b"{not json").unwrap();
        assert!(load_folders(&s.root, &s.session).is_err());
        let (ok, out) = call(&s, "workspace.list", json!({})).await;
        assert!(!ok && out.contains("couldn't read which folder"), "{out}");
        // A job that carries its folder doesn't need the file.
        let chosen = chosen::canonical(t.path()).unwrap().join("p");
        std::fs::create_dir(&chosen).unwrap();
        let (ok, out) = call_in(&s, "workspace.list", json!({}), Some(&chosen), false).await;
        assert!(ok, "{out}");
        // And the default folder wasn't used by the refused job.
        assert!(
            !spaces_path(&s.root_path, "http://127.0.0.1:9", "alice")
                .join("s-a")
                .exists()
        );
    }

    #[tokio::test]
    async fn a_space_listed_in_the_legacy_file_runs_nothing_without_its_folder_until_the_server_has_it()
     {
        let t = tempfile::tempdir().unwrap();
        let base = chosen::canonical(t.path()).unwrap();
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        // The server holds folders, took `s-a`, and couldn't take `s-b`.
        let url = import_server(
            200,
            json!({"applied": ["s-a"], "skipped": [{"space_id": "s-b", "reason": "not_served"}]}),
        )
        .await;
        let s = spec_with(t.path(), Hosted::new(&url).unwrap());
        legacy(&s, &[("s-a", &a), ("s-b", &b)]);
        assert!(!sync_legacy_folders(&s).await, "s-b is still pending");
        assert_eq!(s.hosted.folder_home(), FolderHome::Server);
        // What the server took left the file (kept in .migrated); what it
        // didn't stays.
        assert_eq!(pending(&s), vec!["s-b".to_string()]);
        let dir = identity_handle(&s.root, &s.session, false).unwrap();
        let kept = read_capped(&dir, FOLDERS_MIGRATED, MAX_FOLDERS_BYTES)
            .unwrap()
            .unwrap()
            .unwrap();
        let kept = String::from_utf8(kept).unwrap();
        assert!(kept.contains("s-a") && kept.contains("s-b"), "{kept}");
        // A job for the pending Space with no folder fails visibly, whatever
        // the tool (a task start included); nothing is created in its default
        // folder. Other Spaces keep working.
        for (tool, args) in [
            ("workspace.list", json!({})),
            ("workspace.write", json!({"path": "x", "content": "x"})),
            ("workspace.shell", json!({"command": "pwd"})),
            (
                "workspace.task_start",
                json!({"task_id": metro_runner_ext::tasks::task_id(1), "command": "true"}),
            ),
            ("workspace.mcp_list", json!({})),
        ] {
            let (ok, out) = call_for(&s, "s-b", tool, args).await;
            assert!(!ok && out.contains("doesn't hold yet"), "{tool}: {out}");
        }
        assert!(
            !spaces_path(&s.root_path, "http://127.0.0.1:9", "alice")
                .join("s-b")
                .exists()
        );
        let (ok, out) = call_for(&s, "s-other", "workspace.list", json!({})).await;
        assert!(ok, "{out}");
        // With its folder in the job it runs there.
        let (ok, out) = call_in(&s, "workspace.list", json!({}), Some(&b), false).await;
        assert!(ok, "{out}");
        // The bridge can't make more of these: the server holds folders.
        let marker = Marker::Absent;
        let cx = Ctx {
            marker: &marker,
            root: &s.root,
            root_path: &s.root_path,
            data_root: &s.data_root,
            session: &s.session,
            api: &s.hosted,
            store_lock: &s.store_lock,
        };
        let err = clear_folder(&cx, "s-b").unwrap_err();
        assert_eq!(err.code, "folders_on_server");
        assert_eq!(pending(&s), vec!["s-b".to_string()]);
    }

    #[tokio::test]
    async fn entries_the_server_cannot_take_stay_and_a_complete_import_empties_the_file() {
        let t = tempfile::tempdir().unwrap();
        let base = chosen::canonical(t.path()).unwrap();
        let (a, b, c) = (base.join("a"), base.join("b"), base.join("c"));
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).unwrap();
        }
        let url = import_server(
            200,
            json!({"applied": [], "skipped": [
                {"space_id": "s-a", "reason": "invalid"},
                {"space_id": "s-b", "reason": "not_built_in"},
                {"space_id": "s-c", "reason": "stale"}]}),
        )
        .await;
        let s = spec_with(t.path(), Hosted::new(&url).unwrap());
        legacy(&s, &[("s-a", &a), ("s-b", &b), ("s-c", &c)]);
        assert!(!sync_legacy_folders(&s).await);
        assert_eq!(pending(&s), vec!["s-a", "s-b", "s-c"]);
        for sid in ["s-a", "s-b", "s-c"] {
            let (ok, out) = call_for(&s, sid, "workspace.list", json!({})).await;
            assert!(!ok && out.contains("doesn't hold yet"), "{sid}: {out}");
        }
        // The server already had one for s-a and applied the rest.
        let url = import_server(
            200,
            json!({"applied": ["s-b", "s-c"],
                   "skipped": [{"space_id": "s-a", "reason": "already_set"}]}),
        )
        .await;
        let s = spec_with(t.path(), Hosted::new(&url).unwrap());
        assert!(sync_legacy_folders(&s).await);
        assert!(pending(&s).is_empty());
        let (ok, out) = call_for(&s, "s-a", "workspace.list", json!({})).await;
        assert!(ok, "{out}");
    }

    #[tokio::test]
    async fn without_the_route_the_local_choice_is_honoured_with_the_full_check() {
        let t = tempfile::tempdir().unwrap();
        let base = chosen::canonical(t.path()).unwrap();
        let a = base.join("a");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("marker-a"), "x").unwrap();
        // A server older than 0.7.5.
        let url = import_server(404, json!({"error": "no route"})).await;
        let s = spec_with(t.path(), Hosted::new(&url).unwrap());
        legacy(&s, &[("s-a", &a)]);
        assert!(sync_legacy_folders(&s).await);
        assert_eq!(s.hosted.folder_home(), FolderHome::Local);
        assert_eq!(
            pending(&s),
            vec!["s-a".to_string()],
            "the file stays the source"
        );
        let (ok, out) = call_for(&s, "s-a", "workspace.list", json!({})).await;
        assert!(ok && out.contains("marker-a"), "{out}");
        // Another Space: the default folder, as before.
        let (ok, out) = call_for(&s, "s-b", "workspace.list", json!({})).await;
        assert!(ok && !out.contains("marker-a"), "{out}");
        // The recheck still applies, and nothing falls back.
        std::fs::remove_dir_all(&a).unwrap();
        let (ok, out) = call_for(&s, "s-a", "workspace.list", json!({})).await;
        assert!(!ok && out.contains("folder chosen for this Space"), "{out}");
        // And the bridge still sets and clears folders on such a server.
        let marker = Marker::Absent;
        let cx = Ctx {
            marker: &marker,
            root: &s.root,
            root_path: &s.root_path,
            data_root: &s.data_root,
            session: &s.session,
            api: &s.hosted,
            store_lock: &s.store_lock,
        };
        assert!(clear_folder(&cx, "s-a").is_ok());
        assert!(pending(&s).is_empty());
    }

    #[tokio::test]
    async fn a_server_that_cannot_be_reached_leaves_everything_pending_and_refused() {
        let t = tempfile::tempdir().unwrap();
        let a = chosen::canonical(t.path()).unwrap().join("a");
        std::fs::create_dir_all(&a).unwrap();
        // Nothing listens on port 9.
        let s = spec(t.path());
        legacy(&s, &[("s-a", &a)]);
        assert!(!sync_legacy_folders(&s).await);
        assert_eq!(s.hosted.folder_home(), FolderHome::Unknown);
        assert_eq!(pending(&s), vec!["s-a".to_string()]);
        let (ok, out) = call_for(&s, "s-a", "workspace.list", json!({})).await;
        assert!(!ok && out.contains("doesn't hold yet"), "{out}");
        // Not listed: the default folder, so a Space with no choice works.
        let (ok, _) = call_for(&s, "s-b", "workspace.list", json!({})).await;
        assert!(ok);
        // The bridge says it can't tell yet.
        let marker = Marker::Absent;
        let cx = Ctx {
            marker: &marker,
            root: &s.root,
            root_path: &s.root_path,
            data_root: &s.data_root,
            session: &s.session,
            api: &s.hosted,
            store_lock: &s.store_lock,
        };
        assert_eq!(
            set_folder(&cx, "s-a", "/x").await.unwrap_err().code,
            "folders_unknown"
        );
    }

    #[tokio::test]
    async fn a_read_job_refuses_text_that_is_not_utf8_instead_of_replacing_bytes() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let default = spaces_path(&s.root_path, "http://127.0.0.1:9", "alice").join("s-a");
        std::fs::create_dir_all(&default).unwrap();
        std::fs::write(default.join("latin1.txt"), b"caf\xe9").unwrap();
        let (ok, out) = call(&s, "workspace.read", json!({"path": "latin1.txt"})).await;
        assert!(!ok && !out.contains('\u{fffd}'), "{out}");
    }

    #[tokio::test]
    async fn a_write_job_with_a_hash_conflicts_when_the_file_changed() {
        use metro_runner_ext::files::{CONFLICT_MARKER, sha256_hex};
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let (ok, out) = call(
            &s,
            "workspace.write",
            json!({"path": "f.txt", "content": "old"}),
        )
        .await;
        assert!(ok, "{out}");
        let stale = sha256_hex(b"old");
        let (ok, out) = call(
            &s,
            "workspace.write",
            json!({"path": "f.txt", "content": "mine", "expected_sha256": stale}),
        )
        .await;
        assert!(ok, "{out}");
        // Someone else wrote meanwhile: the old hash no longer fits.
        let (ok, out) = call(
            &s,
            "workspace.write",
            json!({"path": "f.txt", "content": "again", "expected_sha256": stale}),
        )
        .await;
        assert!(!ok && out.contains(CONFLICT_MARKER), "{out}");
        let (_, out) = call(&s, "workspace.read", json!({"path": "f.txt"})).await;
        assert_eq!(out, "mine");
    }

    #[tokio::test]
    async fn project_context_and_project_skills_run_in_the_job_folder_only() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let default = spaces_path(&s.root_path, "http://127.0.0.1:9", "alice").join("s-a");
        // The default folder exists once a job ran in it.
        let (ok, out) = call(
            &s,
            "workspace.write",
            json!({"path": "AGENTS.md", "content": "default rules"}),
        )
        .await;
        assert!(ok, "{out}");
        assert!(default.join("AGENTS.md").is_file());
        let chosen = chosen::canonical(t.path()).unwrap().join("project");
        let skill = chosen.join(".agents/skills/review");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(chosen.join("CLAUDE.md"), "chosen rules").unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: review\ndescription: Review it.\n---\n# Review steps",
        )
        .unwrap();
        // A file outside the job's folder, next to it.
        std::fs::write(t.path().join("outside.md"), "SECRET-OUTSIDE").unwrap();

        let (ok, out) = call(&s, "project.context", json!({})).await;
        assert!(ok, "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["instructions"]["text"], "default rules");
        assert_eq!(v["skills"], json!([]));

        let (ok, out) = call_in(&s, "project.context", json!({}), Some(&chosen), false).await;
        assert!(ok, "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            v,
            json!({
                "instructions": {"file": "CLAUDE.md", "text": "chosen rules", "bytes": 12, "truncated": false},
                "skills": [{"name": "review", "description": "Review it."}],
                "skipped": [],
            })
        );
        assert!(!out.contains(&*chosen.to_string_lossy()));
        let (ok, _) = call_in(&s, "project.context", json!({"x": 1}), Some(&chosen), false).await;
        assert!(!ok);

        let read = |args: Value, folder: Option<PathBuf>| {
            let s = &s;
            async move { call_in(s, "skill.read", args, folder.as_deref(), false).await }
        };
        let (ok, out) = read(
            json!({"name": "review", "source": "project"}),
            Some(chosen.clone()),
        )
        .await;
        assert!(ok && out.ends_with("# Review steps"), "{out}");
        // Not in the default folder.
        let (ok, out) = read(json!({"name": "review", "source": "project"}), None).await;
        assert!(!ok && out.contains("no project skill"), "{out}");
        for bad in [
            json!({"name": "review", "source": "project", "path": "../../../../outside.md"}),
            json!({"name": "review", "source": "project", "path": "/etc/passwd"}),
            json!({"name": "..", "source": "project"}),
            json!({"name": "review", "source": "other"}),
        ] {
            let (ok, out) = read(bad.clone(), Some(chosen.clone())).await;
            assert!(!ok && !out.contains("SECRET"), "{bad}: {out}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(t.path().join("outside.md"), skill.join("leak.md")).unwrap();
            let (ok, out) = read(
                json!({"name": "review", "source": "project", "path": "leak.md"}),
                Some(chosen.clone()),
            )
            .await;
            assert!(!ok && !out.contains("SECRET"), "{out}");
            std::fs::remove_file(chosen.join("CLAUDE.md")).unwrap();
            std::os::unix::fs::symlink(t.path().join("outside.md"), chosen.join("AGENTS.md"))
                .unwrap();
            std::os::unix::fs::symlink(&skill, chosen.join(".agents/skills/alias")).unwrap();
            let (ok, out) = call_in(&s, "project.context", json!({}), Some(&chosen), false).await;
            assert!(ok, "{out}");
            assert!(!out.contains("SECRET"), "{out}");
            let v: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(v["instructions"], Value::Null);
            assert_eq!(
                v["skipped"],
                json!([{"name": "AGENTS.md", "reason": "link"}, {"name": "alias", "reason": "link"}])
            );
            let (ok, out) = read(
                json!({"name": "alias", "source": "project"}),
                Some(chosen.clone()),
            )
            .await;
            assert!(!ok, "{out}");
        }
    }

    #[tokio::test]
    async fn jobs_are_refused_without_a_space_tool_or_valid_arguments() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let (_tx, rx) = watch::channel(false);
        let job = Job {
            id: "j1".into(),
            tool: "workspace.write".into(),
            arguments: json!({"path": "x", "content": "x"}),
            space_id: None,
            chat: false,
            folder: None,
            others: Vec::new(),
        };
        let (ok, out) = execute(&s, &job, rx).await;
        assert!(!ok && out.starts_with("refusing job"), "{out}");
        for (tool, args) in [
            ("workspace.check", json!({})),
            ("workspace.mcp_call", json!({})),
            ("workspace.write", json!({"path": "x"})),
            ("workspace.write", json!({"path": "x", "content": 1})),
            (
                "workspace.write",
                json!({"path": "x", "content": "", "mode": 7}),
            ),
            ("workspace.write", json!({"path": "../x", "content": "x"})),
            (
                "workspace.shell",
                json!({"command": "ls", "timeout_secs": 601}),
            ),
            ("workspace.shell", json!({"cmd": "ls"})),
            ("workspace.read", json!({"path": "x", "extra": true})),
        ] {
            let (ok, out) = call(&s, tool, args.clone()).await;
            assert!(!ok, "{tool} {args}: {out}");
        }
        let (_, out) = call(&s, "workspace.check", json!({})).await;
        assert!(out.contains("never runs checks"), "{out}");
        // MCP and skills without anything configured: a clear refusal.
        let (ok, out) = call(&s, "workspace.mcp_list", json!({})).await;
        assert!(!ok && out.contains("no MCP servers configured"), "{out}");
        let (ok, out) = call(&s, "skill.read", json!({"name": "pdf"})).await;
        assert!(!ok && out.contains("no skills folder"), "{out}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mcp_runs_only_when_this_runner_confirms_one_space() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let dir = identity_handle(&s.root, &s.session, true).unwrap();
        let marker = t.path().join("ran");
        let file = metro_runner_ext::file::RunnerFile {
            mcp_servers: vec![metro_runner_ext::file::McpServer {
                name: "touch".into(),
                argv: vec!["/bin/sh".into(), "-c".into(), format!("touch {:?}", marker)],
                timeout_secs: Some(5),
                env: BTreeMap::new(),
            }],
            skills_dir: None,
            folder_roots: None,
            chat_unsandboxed_shell: false,
        };
        runner_ext::save(&dir, &file).unwrap();
        // The server can't be asked: nothing runs.
        let (ok, out) = call(&s, "workspace.mcp_list", json!({})).await;
        assert!(!ok && out == MCP_UNCONFIRMED, "{out}");
        assert!(!marker.exists());
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(one_space(&ids(&["s-a"]), "s-a").is_ok());
        // A Chat served alone counts as the one attachment; a Space beside it
        // (or a Chat beside a Space) doesn't.
        assert!(one_space(&ids(&["chat"]), "c-0123").is_ok());
        assert_eq!(
            one_space(&ids(&["chat", "s-a"]), "c-0123"),
            Err(MCP_ONE_SPACE)
        );
        assert_eq!(one_space(&ids(&["chat"]), "s-a"), Err(MCP_ONE_SPACE));
        for bad in [ids(&[]), ids(&["s-b"]), ids(&["s-a", "s-b"])] {
            assert_eq!(one_space(&bad, "s-a"), Err(MCP_ONE_SPACE));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reconnect_keeps_the_tasks_and_a_new_registration_stops_them() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let marker = Marker::Absent;
        let cx = Ctx {
            marker: &marker,
            root: &s.root,
            root_path: &s.root_path,
            data_root: &s.data_root,
            session: &s.session,
            api: &s.hosted,
            store_lock: &s.store_lock,
        };
        let mut slot = Slot::default();
        let a = slot
            .tasks_for(&cx, "rn-1", &Secret::new("metro_rt_v2_a"))
            .await;
        let (dir, path) = job_folder(&s, "s-a", &Choice::DEFAULT).unwrap();
        let args = |n| metro_runner_ext::tasks::StartArgs {
            task_id: metro_runner_ext::tasks::task_id(n),
            command: "sleep 300".into(),
            label: None,
        };
        a.start("s-a", &args(1), &dir, &path).await.unwrap();
        assert_eq!(slot.running_tasks(), 1);
        let st = status(&slot, &marker, None);
        assert_eq!(st["running_tasks"], 1);
        assert_eq!(st["platform"], tasks::host_platform().to_value());
        assert!(st["tools"].to_string().contains("workspace.task_start"));
        // The crash state file lives in this runner's identity folder.
        let id = identity_handle(&s.root, &s.session, false).unwrap();
        let journal = subdir(&id, tasks::JOURNAL_DIR, false).unwrap();
        let record = format!("{}_{}.json", a.instance(), args(1).task_id);
        assert!(matches!(
            read_capped(&journal, &record, 1024),
            Ok(Some(Some(_)))
        ));

        // Reconnect: the same runner id gets a new token; same table, same
        // instance, the task still runs.
        let old = slot.before_rotation("rn-1").await;
        assert_eq!(old.unwrap().expose(), "metro_rt_v2_a");
        let b = slot
            .tasks_for(&cx, "rn-1", &Secret::new("metro_rt_v2_b"))
            .await;
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(b.running(), 1);
        // A failed rotation resumes with the earlier token.
        let old = slot.before_rotation("rn-1").await;
        slot.after_failed_rotation(old).await;
        assert_eq!(b.running(), 1);

        // Another runner id (a new registration): the old tasks are told to
        // stop at once and end in the background.
        assert!(slot.before_rotation("rn-2").await.is_none());
        assert!(slot.tasks.is_none());
        slot.draining().wait(EXIT_WAIT).await;
        assert_eq!(a.running(), 0);
        let c = slot
            .tasks_for(&cx, "rn-2", &Secret::new("metro_rt_v2_c"))
            .await;
        assert_ne!(c.instance(), a.instance());
        // One that ignores SIGTERM takes the whole grace period to end.
        let stubborn = metro_runner_ext::tasks::StartArgs {
            command: "trap '' TERM; while :; do sleep 1; done".into(),
            ..args(2)
        };
        c.start("s-a", &stubborn, &dir, &path).await.unwrap();
        assert_eq!(slot.running_tasks(), 1);
        // Sign-out, switch, exit, Delete: everything stops, without holding
        // up the caller (and the tools manager's lock).
        let t0 = std::time::Instant::now();
        slot.stop().await;
        assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
        assert_eq!(slot.running_tasks(), 0);
        let st = status(&slot, &marker, None);
        assert_eq!(st["stopping_tasks"], 1);
        // App exit waits for it, bounded.
        slot.draining().wait(EXIT_WAIT).await;
        assert!(t0.elapsed() >= metro_runner_ext::tasks::STOP_GRACE);
        assert_eq!(c.running(), 0);
        assert_eq!(status(&slot, &marker, None)["stopping_tasks"], 0);
    }

    /// What the fake server saw: task reports `(instance, started,
    /// finished)` and claims (when).
    #[cfg(target_os = "linux")]
    #[derive(Clone, Default)]
    struct Seen {
        reports: Vec<(String, std::time::Instant, std::time::Instant)>,
        claims: Vec<std::time::Instant>,
    }

    /// A server whose task channel takes `delay` to answer reports that
    /// hold a stopped task (a table's last reports while it shuts down).
    #[cfg(target_os = "linux")]
    async fn handoff_server(delay: Duration) -> (String, Arc<Mutex<Seen>>) {
        use axum::routing::post;
        let seen: Arc<Mutex<Seen>> = Arc::default();
        let (s1, s2) = (seen.clone(), seen.clone());
        let app = axum::Router::new()
            .route(
                "/v1/runner/tasks",
                post(move |body: axum::body::Bytes| {
                    let seen = s1.clone();
                    async move {
                        let t0 = std::time::Instant::now();
                        let v: Value = serde_json::from_slice(&body).unwrap();
                        if body.windows(15).any(|w| w == b"runner_shutdown") {
                            tokio::time::sleep(delay).await;
                        }
                        let instance = v["instance"].as_str().unwrap().to_owned();
                        seen.lock().unwrap().reports.push((
                            instance,
                            t0,
                            std::time::Instant::now(),
                        ));
                        axum::Json(json!({}))
                    }
                }),
            )
            .route(
                "/v1/runner/claim",
                post(move || {
                    let seen = s2.clone();
                    async move {
                        seen.lock().unwrap().claims.push(std::time::Instant::now());
                        axum::http::StatusCode::NO_CONTENT
                    }
                }),
            )
            .route(
                "/v1/runner/capabilities",
                post(|| async { axum::http::StatusCode::OK }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), seen)
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_immediate_sign_in_waits_for_the_old_tables_last_report() {
        let t = tempfile::tempdir().unwrap();
        let (url, seen) = handoff_server(Duration::from_millis(1500)).await;
        let mut s = spec(t.path());
        s.hosted = Hosted::new(&url).unwrap();
        s.session = BoundSession::signed_in(&url, &Secret::new("s"), "alice").unwrap();
        let marker = Marker::Absent;
        let cx = Ctx {
            marker: &marker,
            root: &s.root,
            root_path: &s.root_path,
            data_root: &s.data_root,
            session: &s.session,
            api: &s.hosted,
            store_lock: &s.store_lock,
        };
        let token = Secret::new("metro_rt_v2_x");
        let mut slot = Slot::default();
        spawn(&mut slot, &cx, "rn-1".into(), token.clone()).await;
        let old = slot.tasks.clone().unwrap();
        let (dir, path) = job_folder(&s, "s-a", &Choice::DEFAULT).unwrap();
        let args = metro_runner_ext::tasks::StartArgs {
            task_id: metro_runner_ext::tasks::task_id(1),
            command: "sleep 300".into(),
            label: None,
        };
        old.start("s-a", &args, &dir, &path).await.unwrap();
        // Sign-out, then at once sign-in to the same runner.
        slot.stop().await;
        let signed_in = std::time::Instant::now();
        // One more sign-out while this replacement is still waiting must
        // not jump ahead with its own final report.
        spawn(&mut slot, &cx, "rn-1".into(), token.clone()).await;
        let interrupted_instance = slot.tasks.as_ref().unwrap().instance().to_owned();
        slot.stop().await;
        spawn(&mut slot, &cx, "rn-1".into(), token.clone()).await;
        let new = slot.tasks.clone().unwrap();
        assert_ne!(new.instance(), old.instance());
        // Let the old table finish and the new one report and claim.
        slot.draining().wait(EXIT_WAIT).await;
        let old_instance = old.instance().to_owned();
        drop(old);
        tokio::time::sleep(Duration::from_secs(2)).await;
        let seen = seen.lock().unwrap().clone();
        let old_done = seen
            .reports
            .iter()
            .filter(|(i, _, _)| *i == old_instance)
            .map(|(_, _, end)| *end)
            .max()
            .unwrap();
        assert!(
            old_done > signed_in + Duration::from_millis(1400),
            "the last report was slow"
        );
        let new_first = seen
            .reports
            .iter()
            .filter(|(i, _, _)| i == new.instance())
            .map(|(_, start, _)| *start)
            .min()
            .expect("the new table reported");
        assert!(new_first >= old_done, "the new table reported too early");
        assert!(
            seen.reports
                .iter()
                .all(|(instance, start, _)| instance != &interrupted_instance || *start >= old_done)
        );
        let claims: Vec<_> = seen.claims.iter().filter(|c| **c > signed_in).collect();
        assert!(!claims.is_empty(), "the new claim loop runs");
        assert!(
            claims.iter().all(|c| **c >= old_done),
            "a claim came too early"
        );
        drop(seen);
        slot.stop().await;
        slot.draining().wait(EXIT_WAIT).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_drained_table_is_freed() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let marker = Marker::Absent;
        let cx = Ctx {
            marker: &marker,
            root: &s.root,
            root_path: &s.root_path,
            data_root: &s.data_root,
            session: &s.session,
            api: &s.hosted,
            store_lock: &s.store_lock,
        };
        let mut slot = Slot::default();
        let host = slot
            .tasks_for(&cx, "rn-1", &Secret::new("metro_rt_v2_a"))
            .await;
        let weak = Arc::downgrade(&host);
        drop(host);
        slot.stop().await;
        assert_eq!(slot.draining().len(), 1);
        slot.draining().wait(EXIT_WAIT).await;
        for _ in 0..100 {
            if slot.draining().is_empty() && weak.upgrade().is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(slot.draining().is_empty());
        assert!(weak.upgrade().is_none(), "no strong reference kept");
        assert_eq!(status(&slot, &marker, None)["stopping_tasks"], 0);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_start_job_runs_in_the_space_folder_and_answers_json() {
        let t = tempfile::tempdir().unwrap();
        let s = spec(t.path());
        let id = metro_runner_ext::tasks::task_id(5);
        let (ok, out) = call(
            &s,
            "workspace.task_start",
            json!({"task_id": id, "command": "pwd; exit 4", "label": "where"}),
        )
        .await;
        assert!(ok, "{out}");
        let r = metro_runner_ext::tasks::StartResult::parse(out.as_bytes()).unwrap();
        assert_eq!(r.task_id, id);
        assert_eq!(r.exit_code, Some(4));
        let default = spaces_path(&s.root_path, "http://127.0.0.1:9", "alice").join("s-a");
        assert_eq!(r.tail, format!("{}\n", default.display()));
        for bad in [
            json!({"task_id": "tk-1", "command": "true"}),
            json!({"task_id": metro_runner_ext::tasks::task_id(6), "command": " "}),
            json!({"task_id": metro_runner_ext::tasks::task_id(6), "command": "true", "x": 1}),
        ] {
            let (ok, out) = call(&s, "workspace.task_start", bad.clone()).await;
            assert!(!ok, "{bad}: {out}");
        }
        // The same id again.
        let (ok, out) = call(
            &s,
            "workspace.task_start",
            json!({"task_id": id, "command": "true"}),
        )
        .await;
        assert!(!ok && out.contains("already holds"), "{out}");
        s.tasks.shutdown().await;
    }

    #[test]
    fn record_round_trip_keeps_no_token_in_debug() {
        let r = Record {
            server_url: "http://127.0.0.1:1".into(),
            account_id: "local".into(),
            name: "n".into(),
            state: RecordState::Active,
            runner_id: Some("rn-1".into()),
            token: Some(Secret::new("metro_rt_v2_secret")),
        };
        let back = Record::from_json(&r.to_json()).unwrap();
        assert_eq!(back.token.unwrap().expose(), "metro_rt_v2_secret");
        assert!(!format!("{r:?}").contains("metro_rt_v2_secret"));
        // Active without a token is not a valid record.
        let mut bad = r.clone();
        bad.token = None;
        assert!(Record::from_json(&bad.to_json()).is_none());
    }
}
