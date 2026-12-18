//! A folder chosen for one assignment (a Space or a Chat) of a runner.
//!
//! Shared by `metro-runner` and the desktop's built-in runner. A choice must
//! be an existing absolute directory that is not itself a link or reparse
//! point, not a filesystem root, not the home folder itself, not inside (or
//! around) a protected folder (the runner's data folder; for a standalone
//! runner also its workspace base, config and skills folders), inside the
//! operator's `folder_roots` when that is set, and must not equal, contain or
//! be inside the folder of another assignment of the same runner. Paths are
//! compared after canonicalisation, and without case on Windows and macOS.
//! The canonical path is what gets stored. The same checks run again before
//! each job ([`recheck`]).
//!
//! Refusals carry a stable `code` and a message that never names another
//! assignment, its id or its path: the person choosing may not be a member of
//! the other Space, or may be a different person on a shared runner.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const MAX_PATH_BYTES: usize = 4096;
/// The job that checks a folder a person wants to choose.
pub const CHECK_JOB: &str = "folder.check";
/// Whether `tool` is one of the folder jobs.
pub fn is_folder_job(tool: &str) -> bool {
    tool == CHECK_JOB || tool == LIST_JOB
}
/// The job that lists the directories of the runner's host, for choosing.
pub const LIST_JOB: &str = "folder.list";

/// Why a folder can't be used; `code` is the bridge error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse(code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        code,
        message: message.into(),
    }
}

/// What a choice is checked against.
pub struct Limits<'a> {
    /// The person's home folder, if known.
    pub home: Option<PathBuf>,
    /// Metro's own data folder (the desktop root).
    pub data_root: &'a Path,
    /// More folders no choice may overlap: a standalone runner's workspace
    /// base, config folder, skills folder and task state folder.
    pub protected: &'a [PathBuf],
    /// The operator's `folder_roots`: when set, a folder must be equal to or
    /// inside one of them. `None`: any folder.
    pub roots: Option<&'a [PathBuf]>,
}

impl Limits<'_> {
    /// The home folder from the environment.
    pub fn home_from_env() -> Option<PathBuf> {
        #[cfg(windows)]
        let v = std::env::var_os("USERPROFILE");
        #[cfg(not(windows))]
        let v = std::env::var_os("HOME");
        v.filter(|h| !h.is_empty()).map(PathBuf::from)
    }
}

/// `\\?\C:\x` → `C:\x` and `\\?\UNC\h\s` → `\\h\s`, so stored and shown
/// paths look like the ones the person typed. Other forms stay as they are.
fn simplify(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            let b = rest.as_bytes();
            if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
                return PathBuf::from(rest);
            }
        }
    }
    p
}

/// The canonical form of `p`, simplified as above.
pub fn canonical(p: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(p).map(simplify)
}

/// Comparable form: case folded where the usual file systems ignore case.
fn fold(p: &Path) -> PathBuf {
    if cfg!(any(windows, target_os = "macos")) {
        PathBuf::from(p.to_string_lossy().to_lowercase())
    } else {
        p.to_path_buf()
    }
}

fn overlaps(a: &Path, b: &Path) -> bool {
    let (a, b) = (fold(a), fold(b));
    a.starts_with(&b) || b.starts_with(&a)
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn plain_dir(p: &Path) -> Result<(), Refusal> {
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            Err(refuse("folder_missing", "That folder doesn't exist."))
        }
        Err(_) => Err(refuse("folder_missing", "Metro can't open that folder.")),
        Ok(m) if is_link(&m) => Err(refuse(
            "folder_is_link",
            "That folder is a link or junction. Choose the folder it points to.",
        )),
        Ok(m) if !m.is_dir() => Err(refuse("folder_not_directory", "That isn't a folder.")),
        Ok(_) => Ok(()),
    }
}

/// Check `raw` for Space `sid`; `others` are the other Spaces' chosen
/// folders of the same record. Returns the canonical path to store.
pub fn check(
    raw: &str,
    sid: &str,
    limits: &Limits<'_>,
    others: &[(String, PathBuf)],
) -> Result<PathBuf, Refusal> {
    if raw.is_empty() || raw.len() > MAX_PATH_BYTES || raw.chars().any(char::is_control) {
        return Err(refuse("folder_not_absolute", "Enter a full folder path."));
    }
    let given = Path::new(raw);
    if !given.is_absolute() {
        return Err(refuse(
            "folder_not_absolute",
            "Enter a full folder path, not a relative one.",
        ));
    }
    plain_dir(given)?;
    let canon =
        canonical(given).map_err(|_| refuse("folder_missing", "Metro can't open that folder."))?;
    if canon.to_str().is_none() {
        return Err(refuse(
            "folder_unsupported",
            "That folder's path has characters Metro can't store.",
        ));
    }
    plain_dir(&canon)?;
    within_limits(&canon, sid, limits, others)?;
    Ok(canon)
}

/// Whether `p` can be passed safely as one value of a comma-separated option
/// list, such as the source of docker's `--mount`: UTF-8, and no `,`, `"` or
/// control character (newlines included). A folder that isn't is refused on
/// every runner, sandboxed or not, so a choice never depends on the mode.
pub fn mount_safe(p: &Path) -> bool {
    p.to_str()
        .is_some_and(|s| !s.chars().any(|c| c == ',' || c == '"' || c.is_control()))
}

fn within_limits(
    canon: &Path,
    sid: &str,
    limits: &Limits<'_>,
    others: &[(String, PathBuf)],
) -> Result<(), Refusal> {
    if !mount_safe(canon) {
        return Err(refuse(
            "folder_unsupported",
            "That folder's path has a comma, quote or control character. Choose or rename a \
             folder without them.",
        ));
    }
    if canon.parent().is_none() {
        return Err(refuse(
            "folder_is_root",
            "Choose a folder, not the root of a drive or file system.",
        ));
    }
    if let Some(home) = limits.home.as_deref()
        && fold(&canonical(home).unwrap_or_else(|_| home.to_path_buf())) == fold(canon)
    {
        return Err(refuse(
            "folder_is_home",
            "Choose a folder inside your home folder, not the home folder itself.",
        ));
    }
    for protected in
        std::iter::once(limits.data_root).chain(limits.protected.iter().map(PathBuf::as_path))
    {
        let p = canonical(protected).unwrap_or_else(|_| protected.to_path_buf());
        if overlaps(canon, &p) {
            return Err(refuse(
                "folder_in_app_data",
                "That folder is inside or contains a folder Metro keeps for itself.",
            ));
        }
    }
    if let Some(roots) = limits.roots
        && !roots.iter().any(|r| {
            let r = canonical(r).unwrap_or_else(|_| r.clone());
            fold(canon).starts_with(fold(&r))
        })
    {
        return Err(refuse(
            "folder_outside_roots",
            "That folder isn't inside the folders this runner's operator allows.",
        ));
    }
    for (_, p) in others.iter().filter(|(o, _)| o != sid) {
        let p = canonical(p).unwrap_or_else(|_| p.clone());
        if overlaps(canon, &p) {
            return Err(refuse(
                "folder_overlaps",
                "That folder is the same as, inside or around another folder on this runner.",
            ));
        }
    }
    Ok(())
}

/// Validate the operator's `folder_roots` at startup. Each root must be an
/// existing absolute plain directory, and must not be equal to or inside a
/// protected folder (nothing there could ever be allowed). Returns the
/// canonical roots. A root that *contains* a protected folder is fine:
/// choices overlapping the protected folder are still refused one by one. A
/// root is never itself selectable if it is a filesystem root.
pub fn validate_roots(roots: &[PathBuf], limits: &Limits<'_>) -> Result<Vec<PathBuf>, String> {
    if roots.is_empty() {
        return Err(
            "folder_roots is empty; remove it to allow any folder, or list the folders allowed"
                .into(),
        );
    }
    let mut out = Vec::with_capacity(roots.len());
    for r in roots {
        let shown = r.display();
        if !r.is_absolute()
            || r.to_str()
                .is_none_or(|s| s.len() > MAX_PATH_BYTES || s.chars().any(char::is_control))
        {
            return Err(format!(
                "folder_roots: {shown} must be an absolute folder path"
            ));
        }
        plain_dir(r).map_err(|e| format!("folder_roots: {shown}: {}", e.message))?;
        let canon = canonical(r).map_err(|_| format!("folder_roots: can't open {shown}"))?;
        plain_dir(&canon).map_err(|e| format!("folder_roots: {shown}: {}", e.message))?;
        for protected in
            std::iter::once(limits.data_root).chain(limits.protected.iter().map(PathBuf::as_path))
        {
            let p = canonical(protected).unwrap_or_else(|_| protected.to_path_buf());
            if fold(&canon).starts_with(fold(&p)) {
                return Err(format!(
                    "folder_roots: {shown} is inside a folder Metro keeps for itself"
                ));
            }
        }
        out.push(canon);
    }
    Ok(out)
}

/// Before a job: the stored choice must still be a plain directory, still
/// canonical (nothing on its path became a link) and still within limits.
pub fn recheck(
    stored: &Path,
    sid: &str,
    limits: &Limits<'_>,
    others: &[(String, PathBuf)],
) -> Result<(), Refusal> {
    plain_dir(stored)?;
    let canon =
        canonical(stored).map_err(|_| refuse("folder_missing", "Metro can't open that folder."))?;
    if fold(&canon) != fold(&simplify(stored.to_path_buf())) {
        return Err(refuse(
            "folder_is_link",
            "Part of that folder's path is now a link or junction.",
        ));
    }
    within_limits(&canon, sid, limits, others)
}

// ---- the folder jobs ----

/// Most directories one listing returns (as `workspace.list`).
pub const MAX_LIST_ENTRIES: usize = 2000;

impl Refusal {
    /// What the runner answers a refused folder job with.
    pub fn to_json(&self) -> String {
        serde_json::json!({"code": self.code, "message": self.message}).to_string()
    }
}

fn parse_others(args: &serde_json::Value) -> Result<Vec<(String, PathBuf)>, Refusal> {
    let bad = || {
        refuse(
            "folder_unsupported",
            "The server sent a job this runner can't read.",
        )
    };
    match args.get("others") {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .map(|o| {
                let scope = o.get("scope").and_then(|v| v.as_str()).ok_or_else(bad)?;
                let folder = o.get("folder").and_then(|v| v.as_str()).ok_or_else(bad)?;
                if folder.is_empty() || folder.len() > MAX_PATH_BYTES {
                    return Err(bad());
                }
                Ok((scope.to_owned(), PathBuf::from(folder)))
            })
            .collect(),
        Some(_) => Err(bad()),
    }
}

fn scope_of(args: &serde_json::Value) -> Result<&str, Refusal> {
    args.get("scope")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .ok_or_else(|| {
            refuse(
                "folder_unsupported",
                "The server sent a job this runner can't read.",
            )
        })
}

/// Run `folder.check` or `folder.list` against `limits`. `None`: not a folder
/// job. The answer is `(ok, output)`: JSON either way.
pub fn run_job(
    tool: &str,
    args: &serde_json::Value,
    limits: &Limits<'_>,
) -> Option<(bool, String)> {
    let outcome = match tool {
        CHECK_JOB => check_job(args, limits),
        LIST_JOB => list_job(args, limits),
        _ => return None,
    };
    Some(match outcome {
        Ok(out) => (true, out),
        Err(r) => (false, r.to_json()),
    })
}

fn check_job(args: &serde_json::Value, limits: &Limits<'_>) -> Result<String, Refusal> {
    let sid = scope_of(args)?;
    let raw = args
        .get("folder")
        .and_then(|v| v.as_str())
        .ok_or_else(|| refuse("folder_not_absolute", "Enter a full folder path."))?;
    let canon = check(raw, sid, limits, &parse_others(args)?)?;
    let folder = canon.to_str().ok_or_else(|| {
        refuse(
            "folder_unsupported",
            "That folder's path has characters Metro can't store.",
        )
    })?;
    Ok(serde_json::json!({"folder": folder}).to_string())
}

/// Where a listing starts without a path: the home folder when it may be
/// browsed, else the first allowed root, else the top of the file system.
fn start_dir(limits: &Limits<'_>) -> PathBuf {
    let inside = |p: &Path| {
        limits.roots.is_none_or(|roots| {
            roots.iter().any(|r| {
                let r = canonical(r).unwrap_or_else(|_| r.clone());
                fold(p).starts_with(fold(&r))
            })
        })
    };
    if let Some(home) = limits.home.as_deref().and_then(|h| canonical(h).ok())
        && plain_dir(&home).is_ok()
        && inside(&home)
    {
        return home;
    }
    if let Some(root) = limits.roots.and_then(|r| r.first()) {
        return canonical(root).unwrap_or_else(|_| root.clone());
    }
    #[cfg(windows)]
    {
        PathBuf::from("C:\\")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/")
    }
}

fn list_job(args: &serde_json::Value, limits: &Limits<'_>) -> Result<String, Refusal> {
    let sid = scope_of(args)?;
    let others = parse_others(args)?;
    let path = match args.get("path") {
        None | Some(serde_json::Value::Null) => start_dir(limits),
        Some(serde_json::Value::String(p)) => {
            if p.is_empty() || p.len() > MAX_PATH_BYTES || p.chars().any(char::is_control) {
                return Err(refuse("folder_not_absolute", "Enter a full folder path."));
            }
            PathBuf::from(p)
        }
        Some(_) => {
            return Err(refuse(
                "folder_unsupported",
                "The server sent a job this runner can't read.",
            ));
        }
    };
    if !path.is_absolute() {
        return Err(refuse(
            "folder_not_absolute",
            "Enter a full folder path, not a relative one.",
        ));
    }
    // Only a plain folder whose own path holds no link: what the listing
    // returned before is what comes back.
    plain_dir(&path)?;
    let canon =
        canonical(&path).map_err(|_| refuse("folder_missing", "Metro can't open that folder."))?;
    if fold(&canon) != fold(&simplify(path.clone())) {
        return Err(refuse(
            "folder_is_link",
            "Part of that folder's path is a link or junction.",
        ));
    }
    let inside_roots = |p: &Path| {
        limits.roots.is_none_or(|roots| {
            roots.iter().any(|r| {
                let r = canonical(r).unwrap_or_else(|_| r.clone());
                fold(p).starts_with(fold(&r))
            })
        })
    };
    if !inside_roots(&canon) {
        return Err(refuse(
            "folder_outside_roots",
            "That folder isn't inside the folders this runner's operator allows.",
        ));
    }
    let read = fs::read_dir(&canon)
        .map_err(|_| refuse("folder_missing", "Metro can't read that folder."))?;
    let mut names: Vec<String> = Vec::new();
    let mut truncated = false;
    for entry in read.flatten() {
        // `DirEntry::file_type` doesn't follow links: a link is never a
        // directory here, so it is never listed.
        let Ok(t) = entry.file_type() else { continue };
        if !t.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Ok(meta) = entry.metadata()
            && is_link(&meta)
        {
            continue;
        }
        if names.len() >= MAX_LIST_ENTRIES {
            truncated = true;
            break;
        }
        names.push(name);
    }
    names.sort_by_key(|n| n.to_lowercase());
    let entries: Vec<_> = names
        .iter()
        .map(|n| {
            let child = canon.join(n);
            let usable = within_limits(&child, sid, limits, &others).is_ok();
            serde_json::json!({"name": n, "usable": usable})
        })
        .collect();
    let parent = canon
        .parent()
        .filter(|p| inside_roots(p))
        .and_then(|p| p.to_str());
    let path = canon.to_str().ok_or_else(|| {
        refuse(
            "folder_unsupported",
            "That folder's path has characters Metro can't store.",
        )
    })?;
    Ok(serde_json::json!({
        "path": path,
        "parent": parent,
        "entries": entries,
        "truncated": truncated,
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Env {
        _t: tempfile::TempDir,
        base: PathBuf,
        data: PathBuf,
        home: PathBuf,
    }

    fn env() -> Env {
        let t = tempfile::tempdir().unwrap();
        let base = canonical(t.path()).unwrap();
        let (data, home) = (base.join("appdata"), base.join("home"));
        for d in [&data, &data.join("local-tools"), &home, &home.join("p1")] {
            fs::create_dir_all(d).unwrap();
        }
        Env {
            _t: t,
            base,
            data,
            home,
        }
    }

    fn limits(e: &Env) -> Limits<'_> {
        Limits {
            home: Some(e.home.clone()),
            data_root: &e.data,
            protected: &[],
            roots: None,
        }
    }

    fn code(r: Result<PathBuf, Refusal>) -> &'static str {
        r.unwrap_err().code
    }

    #[test]
    fn accepts_a_plain_folder_and_stores_it_canonical() {
        let e = env();
        let p = e.home.join("p1");
        let raw = format!("{}/./", p.display());
        assert_eq!(check(&raw, "s-a", &limits(&e), &[]).unwrap(), p);
    }

    #[test]
    fn refuses_what_is_not_allowed() {
        let e = env();
        let l = limits(&e);
        fs::write(e.home.join("file"), "x").unwrap();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        assert_eq!(code(check("", "s", &l, &[])), "folder_not_absolute");
        assert_eq!(code(check("p1", "s", &l, &[])), "folder_not_absolute");
        assert_eq!(code(check("./p1", "s", &l, &[])), "folder_not_absolute");
        assert_eq!(
            code(check(&s(&e.home.join("nope")), "s", &l, &[])),
            "folder_missing"
        );
        assert_eq!(
            code(check(&s(&e.home.join("file")), "s", &l, &[])),
            "folder_not_directory"
        );
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        assert_eq!(code(check(root, "s", &l, &[])), "folder_is_root");
        assert_eq!(code(check(&s(&e.home), "s", &l, &[])), "folder_is_home");
        assert_eq!(
            code(check(&s(&e.data.join("local-tools")), "s", &l, &[])),
            "folder_in_app_data"
        );
        assert_eq!(code(check(&s(&e.data), "s", &l, &[])), "folder_in_app_data");
        // Containing the data folder is refused too.
        assert_eq!(code(check(&s(&e.base), "s", &l, &[])), "folder_in_app_data");
        // `..` is resolved before comparing.
        let sneaky = format!("{}/../appdata/local-tools", e.home.display());
        assert_eq!(code(check(&sneaky, "s", &l, &[])), "folder_in_app_data");
    }

    #[test]
    fn a_path_that_could_change_a_docker_mount_is_refused_when_chosen_and_before_jobs() {
        let e = env();
        let l = limits(&e);
        // `p,source=/etc`: as a `--mount` value the second `source=` wins.
        #[allow(unused_mut)]
        let mut bad = vec![e.home.join("p,source=").join("etc")];
        // Windows names can't hold `"`.
        #[cfg(unix)]
        bad.push(e.home.join("q\"x"));
        for p in &bad {
            fs::create_dir_all(p).unwrap();
            let raw = p.to_string_lossy().into_owned();
            let r = check(&raw, "s", &l, &[]).unwrap_err();
            assert_eq!(r.code, "folder_unsupported", "{p:?}");
            // Stored before this check existed: refused before every job.
            assert_eq!(
                recheck(p, "s", &l, &[]).unwrap_err().code,
                "folder_unsupported",
                "{p:?}"
            );
        }
        // A control character never gets as far as the file system.
        #[cfg(unix)]
        {
            let nl = e.home.join("n\nl");
            fs::create_dir_all(&nl).unwrap();
            assert!(check(&nl.to_string_lossy(), "s", &l, &[]).is_err());
            assert_eq!(
                recheck(&nl, "s", &l, &[]).unwrap_err().code,
                "folder_unsupported"
            );
        }
        // Listed, but not offered as usable.
        let args = serde_json::json!({"scope": "s", "path": e.home.to_str().unwrap()});
        let (ok, out) = run_job(LIST_JOB, &args, &l).unwrap();
        assert!(ok, "{out}");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        for entry in v["entries"].as_array().unwrap() {
            let name = entry["name"].as_str().unwrap();
            let bad = name.contains(',') || name.contains('"') || name.contains('\n');
            assert_eq!(entry["usable"], !bad, "{name:?}");
        }
        assert!(mount_safe(&e.home.join("p1")));
        assert!(mount_safe(Path::new("/srv/a=b c")));
        assert!(!mount_safe(Path::new("/srv/a,b")));
    }

    #[test]
    fn other_spaces_folders_never_overlap() {
        let e = env();
        let l = limits(&e);
        let a = e.home.join("p1");
        fs::create_dir_all(a.join("inner")).unwrap();
        fs::create_dir_all(e.home.join("p2")).unwrap();
        fs::create_dir_all(e.home.join("p10")).unwrap();
        let others = vec![("s-a".to_string(), a.clone())];
        let s = |p: &Path| p.to_string_lossy().into_owned();
        for p in [a.clone(), a.join("inner")] {
            assert_eq!(code(check(&s(&p), "s-b", &l, &others)), "folder_overlaps");
        }
        // Around it: also refused.
        let wide = e.base.join("w");
        fs::create_dir_all(wide.join("x")).unwrap();
        let others_w = vec![("s-a".to_string(), wide.join("x"))];
        assert_eq!(
            code(check(&s(&wide), "s-b", &l, &others_w)),
            "folder_overlaps"
        );
        // A sibling, and a name that only shares a prefix, are fine.
        assert!(check(&s(&e.home.join("p2")), "s-b", &l, &others).is_ok());
        assert!(check(&s(&e.home.join("p10")), "s-b", &l, &others).is_ok());
        // The Space's own earlier choice doesn't count against it.
        assert!(check(&s(&a), "s-a", &l, &others).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_refused_and_compared_resolved() {
        use std::os::unix::fs::symlink;
        let e = env();
        let l = limits(&e);
        let a = e.home.join("p1");
        symlink(&a, e.home.join("link")).unwrap();
        symlink(&e.data, e.home.join("data-link")).unwrap();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        assert_eq!(
            code(check(&s(&e.home.join("link")), "s", &l, &[])),
            "folder_is_link"
        );
        // Through a linked parent: resolved, then compared.
        fs::create_dir(e.data.join("x")).unwrap();
        assert_eq!(
            code(check(&s(&e.home.join("data-link/x")), "s", &l, &[])),
            "folder_in_app_data"
        );
        fs::create_dir(a.join("sub")).unwrap();
        let others = vec![("s-a".to_string(), a.clone())];
        assert_eq!(
            code(check(&s(&e.home.join("link/sub")), "s-b", &l, &others)),
            "folder_overlaps"
        );
        // Stored before, a link now: the job-time check refuses it.
        let p = e.home.join("later");
        fs::create_dir(&p).unwrap();
        assert!(recheck(&p, "s", &l, &[]).is_ok());
        fs::remove_dir(&p).unwrap();
        symlink(&a, &p).unwrap();
        assert_eq!(
            recheck(&p, "s", &l, &[]).unwrap_err().code,
            "folder_is_link"
        );
        fs::remove_file(&p).unwrap();
        assert_eq!(
            recheck(&p, "s", &l, &[]).unwrap_err().code,
            "folder_missing"
        );
    }

    #[test]
    fn overlap_messages_never_name_another_assignment() {
        let e = env();
        let l = limits(&e);
        let a = e.home.join("p1");
        let others = vec![("s-secret-other".to_string(), a.clone())];
        let r = check(&a.to_string_lossy(), "s-b", &l, &others).unwrap_err();
        assert_eq!(r.code, "folder_overlaps");
        assert!(!r.message.contains("secret"), "{}", r.message);
        assert!(!r.message.contains(&*a.to_string_lossy()), "{}", r.message);
    }

    #[test]
    fn extra_protected_folders_are_refused_around_and_inside() {
        let e = env();
        let base = e.base.join("workspace-base");
        let cfg = e.base.join("etc-metro");
        fs::create_dir_all(base.join("spaces/s-a")).unwrap();
        fs::create_dir_all(&cfg).unwrap();
        let protected = vec![base.clone(), cfg.clone()];
        let l = Limits {
            protected: &protected,
            ..limits(&e)
        };
        let s = |p: &Path| p.to_string_lossy().into_owned();
        for p in [&base, &base.join("spaces/s-a"), &cfg, &e.base] {
            assert_eq!(
                code(check(&s(p), "s", &l, &[])),
                "folder_in_app_data",
                "{p:?}"
            );
        }
        assert!(check(&s(&e.home.join("p1")), "s", &l, &[]).is_ok());
    }

    #[test]
    fn roots_limit_every_check_and_are_validated() {
        let e = env();
        let work = e.base.join("work");
        fs::create_dir_all(work.join("a/b")).unwrap();
        fs::create_dir_all(e.base.join("workshop")).unwrap();
        let roots = vec![work.clone()];
        let l = Limits {
            roots: Some(&roots),
            ..limits(&e)
        };
        let s = |p: &Path| p.to_string_lossy().into_owned();
        // Equal to a root, and inside one: fine. A name sharing a prefix, and
        // anywhere else: refused.
        assert!(check(&s(&work), "s", &l, &[]).is_ok());
        assert!(check(&s(&work.join("a/b")), "s", &l, &[]).is_ok());
        assert_eq!(
            code(check(&s(&e.base.join("workshop")), "s", &l, &[])),
            "folder_outside_roots"
        );
        assert_eq!(
            code(check(&s(&e.home.join("p1")), "s", &l, &[])),
            "folder_outside_roots"
        );
        // The job-time check enforces them too, for a stored choice.
        assert_eq!(
            recheck(&e.home.join("p1"), "s", &l, &[]).unwrap_err().code,
            "folder_outside_roots"
        );
        assert!(recheck(&work.join("a"), "s", &l, &[]).is_ok());

        let base = limits(&e);
        assert_eq!(validate_roots(&roots, &base).unwrap(), vec![work.clone()]);
        let msg = |r: Result<Vec<PathBuf>, String>| r.unwrap_err();
        assert!(msg(validate_roots(&[], &base)).contains("empty"));
        assert!(msg(validate_roots(&[PathBuf::from("rel")], &base)).contains("absolute"));
        assert!(msg(validate_roots(&[e.base.join("nope")], &base)).contains("doesn't exist"));
        // Inside the app's own data: never allowable.
        assert!(msg(validate_roots(&[e.data.join("local-tools")], &base)).contains("keeps"));
        // Around it is fine (choices overlapping data are refused one by one).
        assert!(validate_roots(std::slice::from_ref(&e.base), &base).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_a_root_is_refused() {
        use std::os::unix::fs::symlink;
        let e = env();
        let work = e.base.join("work");
        fs::create_dir_all(&work).unwrap();
        symlink(e.home.join("p1"), work.join("out")).unwrap();
        let roots = vec![work.clone()];
        let l = Limits {
            roots: Some(&roots),
            ..limits(&e)
        };
        assert_eq!(
            code(check(&work.join("out").to_string_lossy(), "s", &l, &[])),
            "folder_is_link"
        );
    }

    #[test]
    fn the_check_job_answers_with_the_canonical_folder_or_a_stable_refusal() {
        let e = env();
        let l = limits(&e);
        let p = e.home.join("p1");
        let args = serde_json::json!({"scope": "s-a", "folder": format!("{}/./", p.display()), "others": []});
        let (ok, out) = run_job(CHECK_JOB, &args, &l).unwrap();
        assert!(ok, "{out}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&out).unwrap()["folder"],
            p.to_str().unwrap()
        );
        // An overlap with another assignment's folder.
        let args = serde_json::json!({"scope": "s-b", "folder": p.to_str().unwrap(),
            "others": [{"scope": "s-a", "folder": p.to_str().unwrap()}]});
        let (ok, out) = run_job(CHECK_JOB, &args, &l).unwrap();
        assert!(!ok);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["code"], "folder_overlaps");
        assert!(!out.contains("s-a"), "{out}");
        // Bad input is a refusal, never a panic.
        for bad in [
            serde_json::json!({}),
            serde_json::json!({"scope": "s-a"}),
            serde_json::json!({"scope": "s-a", "folder": "/x", "others": 3}),
            serde_json::json!({"scope": "s-a", "folder": "/x", "others": [{"scope": 1}]}),
        ] {
            assert!(!run_job(CHECK_JOB, &bad, &l).unwrap().0, "{bad}");
        }
        assert!(run_job("workspace.list", &args, &l).is_none());
    }

    #[test]
    fn the_list_job_returns_directories_only_marks_unusable_ones_and_stays_in_the_roots() {
        let e = env();
        let work = e.base.join("work");
        for d in ["a", "b", "z-last", ".hidden"] {
            fs::create_dir_all(work.join(d)).unwrap();
        }
        fs::write(work.join("file.txt"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(work.join("a"), work.join("link")).unwrap();
        let roots = vec![work.clone()];
        let l = Limits {
            roots: Some(&roots),
            ..limits(&e)
        };
        let others = vec![("s-a".to_string(), work.join("b"))];
        let args = serde_json::json!({"scope": "s-z", "path": work.to_str().unwrap(),
            "others": [{"scope": "s-a", "folder": work.join("b").to_str().unwrap()}]});
        let (ok, out) = run_job(LIST_JOB, &args, &l).unwrap();
        assert!(ok, "{out}");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let names: Vec<_> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, [".hidden", "a", "b", "z-last"], "no files, no links");
        let usable: Vec<_> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["usable"].as_bool().unwrap())
            .collect();
        assert_eq!(
            usable,
            [true, true, false, true],
            "b overlaps another assignment"
        );
        let _ = others;
        // The parent of a root is outside the roots: not offered.
        assert_eq!(v["parent"], serde_json::Value::Null);
        // Below the root, the parent is the root.
        let inner = serde_json::json!({"scope": "s-z", "path": work.join("a").to_str().unwrap()});
        let (ok, out) = run_job(LIST_JOB, &inner, &l).unwrap();
        assert!(ok);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&out).unwrap()["parent"],
            work.to_str().unwrap()
        );
        // Outside the roots, relative, missing, a link, a file: all refused.
        let refused = |path: serde_json::Value| {
            let (ok, out) = run_job(
                LIST_JOB,
                &serde_json::json!({"scope": "s-z", "path": path}),
                &l,
            )
            .unwrap();
            assert!(!ok);
            serde_json::from_str::<serde_json::Value>(&out).unwrap()["code"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(
            refused(e.home.to_str().unwrap().into()),
            "folder_outside_roots"
        );
        assert_eq!(refused("work".into()), "folder_not_absolute");
        assert_eq!(
            refused(work.join("nope").to_str().unwrap().into()),
            "folder_missing"
        );
        assert_eq!(
            refused(work.join("file.txt").to_str().unwrap().into()),
            "folder_not_directory"
        );
        #[cfg(unix)]
        assert_eq!(
            refused(work.join("link").to_str().unwrap().into()),
            "folder_is_link"
        );
        // Without a path: the home folder if it may be browsed, else the first root.
        let (ok, out) = run_job(LIST_JOB, &serde_json::json!({"scope": "s-z"}), &l).unwrap();
        assert!(ok);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&out).unwrap()["path"],
            work.to_str().unwrap()
        );
        let open = limits(&e);
        let (ok, out) = run_job(LIST_JOB, &serde_json::json!({"scope": "s-z"}), &open).unwrap();
        assert!(ok);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&out).unwrap()["path"],
            e.home.to_str().unwrap()
        );
    }
}
