//! Project instructions and project skills (`project_v1`), read from a
//! runner assignment's folder:
//!
//! - **Instructions**: the folder's root `AGENTS.md`, or, when that is
//!   absent or unusable, its root `CLAUDE.md`. At most
//!   [`PROJECT_INSTRUCTIONS_MAX`] bytes of it, cut on a character boundary.
//! - **Skills**: `<folder>/.agents/skills/<name>/SKILL.md`, with the same
//!   front matter, name rules and caps as runner skills ([`crate::skills`]).
//!
//! Nothing here touches the file system directly: each runner brings its own
//! jailed, handle-based directory ([`ProjectDir`]) that never follows a link
//! (symlink, junction or other reparse point) and opens only regular files,
//! so both runners share one scan and one set of rules. The job's folder is
//! checked by the runner before the job, as for every other job.
//!
//! What a runner answers to `project.context` (args `{}`):
//!
//! ```json
//! {
//!   "instructions": {"file": "AGENTS.md", "text": "…", "bytes": 1234, "truncated": false},
//!   "skills": [{"name": "review", "description": "Review a change."}],
//!   "skipped": [{"name": "CLAUDE.md", "reason": "link"}]
//! }
//! ```
//!
//! `skipped` holds a folder or file name relative to the assigned folder
//! (never an absolute path) and one of the fixed [`reason`] codes: never
//! file contents or OS error text.

use serde::{Deserialize, Serialize};

use crate::skills::{
    MAX_DESCRIPTION, MAX_FRONT_MATTER, MAX_SKILL_NAME, MAX_SKILLS, SKILL_FILE, Skill,
    parse_front_matter, valid_skill_name,
};

/// The op a server queues to read a folder's project context.
pub const CONTEXT_JOB: &str = "project.context";
/// `skill.read`'s `source` for a project skill (`"runner"` is the default).
pub const SOURCE_PROJECT: &str = "project";
pub const SOURCE_RUNNER: &str = "runner";

/// The instructions files, in order of precedence.
pub const AGENTS_FILE: &str = "AGENTS.md";
pub const CLAUDE_FILE: &str = "CLAUDE.md";
pub const INSTRUCTION_FILES: [&str; 2] = [AGENTS_FILE, CLAUDE_FILE];
/// The folders project skills live in, from the assigned folder.
pub const AGENTS_DIR: &str = ".agents";
pub const SKILLS_DIR: &str = "skills";
/// `.agents/skills`, as named in `skipped`.
pub const SKILLS_PATH: &str = ".agents/skills";

/// The most instruction text sent, in bytes.
pub const PROJECT_INSTRUCTIONS_MAX: usize = 32 * 1024;
/// How much of an instructions file is read and checked for UTF-8.
pub const INSTRUCTIONS_SCAN_BYTES: usize = 256 * 1024;
/// At most this many `skipped` entries.
pub const MAX_SKIPPED: usize = 64;
/// A `skipped` name, in bytes.
pub const MAX_SKIPPED_NAME: usize = 64;
/// Folder entries looked at in `.agents/skills`.
pub const MAX_ENTRIES_SCANNED: usize = 1000;
/// The largest `project.context` answer a server should accept.
pub const MAX_CONTEXT_BYTES: usize = 256 * 1024;

/// Why something was skipped: fixed, Metro-written codes.
pub mod reason {
    /// A symlink, junction or other link: never followed.
    pub const LINK: &str = "link";
    /// Expected a folder (`.agents`, `.agents/skills`), found something else.
    pub const NOT_DIR: &str = "not_dir";
    /// Expected a regular file (an instructions file, a SKILL.md).
    pub const NOT_FILE: &str = "not_file";
    /// The file isn't UTF-8 text.
    pub const NOT_UTF8: &str = "not_utf8";
    /// It exists but couldn't be opened or read.
    pub const UNREADABLE: &str = "unreadable";
    /// A skill folder whose name isn't a valid skill name.
    pub const INVALID_NAME: &str = "invalid_name";
    /// A skill folder without a SKILL.md.
    pub const MISSING_SKILL_FILE: &str = "missing_skill_file";
    /// SKILL.md front matter that can't be used.
    pub const INVALID_FRONT_MATTER: &str = "invalid_front_matter";
    /// Front matter `name` differs from the folder name.
    pub const NAME_MISMATCH: &str = "name_mismatch";
    /// Front matter not closed within [`crate::skills::MAX_FRONT_MATTER`].
    pub const TOO_LARGE: &str = "too_large";
    /// More than [`crate::skills::MAX_SKILLS`] valid skills; this and the
    /// rest are left out.
    pub const TOO_MANY: &str = "too_many";

    pub const ALL: &[&str] = &[
        LINK,
        NOT_DIR,
        NOT_FILE,
        NOT_UTF8,
        UNREADABLE,
        INVALID_NAME,
        MISSING_SKILL_FILE,
        INVALID_FRONT_MATTER,
        NAME_MISMATCH,
        TOO_LARGE,
        TOO_MANY,
    ];
}

/// Why a [`ProjectDir`] couldn't give what was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsError {
    /// Nothing by that name.
    Missing,
    /// A link: never followed.
    Link,
    /// Not a directory (when a directory was asked for).
    NotDir,
    /// Not a regular file (when a file was asked for).
    NotFile,
    /// Anything else (permissions, I/O). The detail stays on the runner.
    Unreadable,
}

/// What a folder entry is, without following links.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Link,
    Other,
}

/// One directory of the job's folder, held open by the runner. Every
/// method works on a direct child `name` (one plain name, never a path) and
/// never follows a link at that name.
pub trait ProjectDir: Sized {
    /// The child directory `name`.
    fn open_dir(&self, name: &str) -> Result<Self, FsError>;
    /// At most `max` bytes from the start of the regular child file `name`,
    /// and its whole size in bytes.
    fn read_prefix(&self, name: &str, max: usize) -> Result<(Vec<u8>, u64), FsError>;
    /// This directory's entries (any order, bounded by the runner).
    fn entries(&self) -> Result<Vec<(String, EntryKind)>, FsError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instructions {
    /// [`AGENTS_FILE`] or [`CLAUDE_FILE`].
    pub file: String,
    pub text: String,
    /// The file's whole size.
    pub bytes: u64,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Skipped {
    pub name: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    pub instructions: Option<Instructions>,
    #[serde(default)]
    pub skills: Vec<Skill>,
    #[serde(default)]
    pub skipped: Vec<Skipped>,
}

impl Context {
    fn skip(&mut self, name: &str, why: &'static str) {
        if self.skipped.len() < MAX_SKIPPED {
            self.skipped.push(Skipped {
                name: shown_name(name),
                reason: why.to_owned(),
            });
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("json")
    }

    /// Server side: parse and validate a runner's answer (untrusted).
    pub fn parse(body: &[u8]) -> Result<Context, String> {
        if body.len() > MAX_CONTEXT_BYTES {
            return Err(format!(
                "project context is larger than {MAX_CONTEXT_BYTES} bytes"
            ));
        }
        if body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err("invalid project context: must be a JSON object".into());
        }
        let c: Context = serde_json::from_slice(body).map_err(|e| {
            format!(
                "invalid project context: {}",
                crate::report::line(&e.to_string(), 200)
            )
        })?;
        c.validate()?;
        Ok(c)
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(i) = &self.instructions {
            if !INSTRUCTION_FILES.contains(&i.file.as_str()) {
                return Err("invalid project context: unknown instructions file".into());
            }
            if i.text.len() > PROJECT_INSTRUCTIONS_MAX || i.text.len() as u64 > i.bytes {
                return Err("invalid project context: instructions too long".into());
            }
        }
        if self.skills.len() > MAX_SKILLS {
            return Err("invalid project context: too many skills".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for s in &self.skills {
            if !valid_skill_name(&s.name) || !seen.insert(&s.name) {
                return Err("invalid project context: invalid or duplicate skill name".into());
            }
            if s.description.is_empty()
                || s.description.chars().count() > MAX_DESCRIPTION
                || s.description.chars().any(char::is_control)
            {
                return Err(format!(
                    "invalid project context: skill {}: invalid description",
                    s.name
                ));
            }
        }
        if self.skipped.len() > MAX_SKIPPED
            || self.skipped.iter().any(|s| {
                s.name.is_empty()
                    || s.name.len() > MAX_SKIPPED_NAME
                    || s.name.chars().any(char::is_control)
                    || s.name.starts_with('/')
                    || s.name.contains([':', '\\'])
                    || !reason::ALL.contains(&s.reason.as_str())
            })
        {
            return Err("invalid project context: invalid skipped entries".into());
        }
        Ok(())
    }
}

/// A name for `skipped`: one line, bounded, without control characters or
/// anything that could read as a drive or a Windows path (`:`, `\`).
fn shown_name(name: &str) -> String {
    let one: String = name
        .chars()
        .map(|c| {
            if c.is_control() || c == ':' || c == '\\' {
                '?'
            } else {
                c
            }
        })
        .collect();
    let s = crate::clip(&one, MAX_SKIPPED_NAME);
    if s.is_empty() { "?".into() } else { s.into() }
}

fn fs_reason(e: FsError) -> &'static str {
    match e {
        FsError::Link => reason::LINK,
        FsError::NotDir => reason::NOT_DIR,
        FsError::NotFile => reason::NOT_FILE,
        FsError::Missing | FsError::Unreadable => reason::UNREADABLE,
    }
}

/// `bytes` (the first part of a file that may be longer) as text, or `None`
/// when it isn't UTF-8. A character cut by the read limit is dropped.
fn utf8_prefix(mut bytes: Vec<u8>, cut: bool) -> Option<String> {
    match std::str::from_utf8(&bytes) {
        Ok(_) => Some(String::from_utf8(bytes).expect("checked")),
        Err(e) if cut && e.error_len().is_none() => {
            bytes.truncate(e.valid_up_to());
            Some(String::from_utf8(bytes).expect("checked"))
        }
        Err(_) => None,
    }
}

/// The project context of the folder `root` (the job's assigned folder).
pub fn context<D: ProjectDir>(root: &D) -> Context {
    let mut out = Context::default();
    out.instructions = instructions(root, &mut out);
    scan_skills(root, &mut out);
    out
}

fn instructions<D: ProjectDir>(root: &D, out: &mut Context) -> Option<Instructions> {
    for file in INSTRUCTION_FILES {
        let (bytes, size) = match root.read_prefix(file, INSTRUCTIONS_SCAN_BYTES) {
            Ok(r) => r,
            Err(FsError::Missing) => continue,
            Err(e) => {
                out.skip(file, fs_reason(e));
                continue;
            }
        };
        let cut = (bytes.len() as u64) < size;
        let Some(text) = utf8_prefix(bytes, cut) else {
            out.skip(file, reason::NOT_UTF8);
            continue;
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let kept = crate::clip(text, PROJECT_INSTRUCTIONS_MAX);
        let truncated = cut || kept.len() < text.len();
        return Some(Instructions {
            file: file.to_owned(),
            text: kept.to_owned(),
            bytes: size,
            truncated,
        });
    }
    None
}

/// `.agents/skills` of `root`, opened without following links. `Ok(None)`:
/// there is none (not an error). `Err`: what to put in `skipped`.
pub fn open_skills_dir<D: ProjectDir>(root: &D) -> Result<Option<D>, Skipped> {
    let refuse = |name: &str, e: FsError| Skipped {
        name: name.into(),
        reason: fs_reason(e).into(),
    };
    let agents = match root.open_dir(AGENTS_DIR) {
        Ok(d) => d,
        Err(FsError::Missing) => return Ok(None),
        Err(e) => return Err(refuse(AGENTS_DIR, e)),
    };
    match agents.open_dir(SKILLS_DIR) {
        Ok(d) => Ok(Some(d)),
        Err(FsError::Missing) => Ok(None),
        Err(e) => Err(refuse(SKILLS_PATH, e)),
    }
}

fn scan_skills<D: ProjectDir>(root: &D, out: &mut Context) {
    let dir = match open_skills_dir(root) {
        Ok(Some(d)) => d,
        Ok(None) => return,
        Err(s) => {
            if out.skipped.len() < MAX_SKIPPED {
                out.skipped.push(s);
            }
            return;
        }
    };
    let mut entries = match dir.entries() {
        Ok(e) => e,
        Err(e) => {
            out.skip(SKILLS_PATH, fs_reason(e));
            return;
        }
    };
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.truncate(MAX_ENTRIES_SCANNED);
    for (name, kind) in entries {
        if name.starts_with('.') {
            continue;
        }
        match kind {
            EntryKind::Dir => {}
            EntryKind::Link => {
                out.skip(&name, reason::LINK);
                continue;
            }
            // Loose files in the skills folder aren't skills.
            EntryKind::File | EntryKind::Other => continue,
        }
        if !valid_skill_name(&name) {
            out.skip(&name, reason::INVALID_NAME);
            continue;
        }
        match one_skill(&dir, &name) {
            Ok(s) => {
                if out.skills.len() >= MAX_SKILLS {
                    out.skip(&name, reason::TOO_MANY);
                    break;
                }
                out.skills.push(s);
            }
            Err(why) => out.skip(&name, why),
        }
    }
}

fn one_skill<D: ProjectDir>(dir: &D, name: &str) -> Result<Skill, &'static str> {
    debug_assert!(name.len() <= MAX_SKILL_NAME);
    let skill = dir.open_dir(name).map_err(fs_reason)?;
    let (bytes, size) = match skill.read_prefix(SKILL_FILE, MAX_FRONT_MATTER + 8) {
        Ok(r) => r,
        Err(FsError::Missing) => return Err(reason::MISSING_SKILL_FILE),
        Err(e) => return Err(fs_reason(e)),
    };
    let cut = (bytes.len() as u64) < size;
    let text = utf8_prefix(bytes, cut).ok_or(reason::NOT_UTF8)?;
    match parse_front_matter(&text) {
        Ok(s) if s.name == name => Ok(s),
        Ok(_) => Err(reason::NAME_MISMATCH),
        Err(e) if e.starts_with("front matter is not closed within") => Err(reason::TOO_LARGE),
        Err(_) => Err(reason::INVALID_FRONT_MATTER),
    }
}

/// `skill.read`'s `source`: `None` and `"runner"` are the runner's skills
/// folder, `"project"` the assignment's `.agents/skills`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Runner,
    Project,
}

impl Source {
    pub fn parse(v: Option<&str>) -> Result<Source, String> {
        match v {
            None | Some(SOURCE_RUNNER) => Ok(Source::Runner),
            Some(SOURCE_PROJECT) => Ok(Source::Project),
            Some(_) => Err("invalid arguments: `source` must be \"runner\" or \"project\"".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// A test directory that refuses links the way the runners' jails do:
    /// nothing is ever followed at the name asked for. (The runners' own
    /// handle-based directories are tested in their crates.)
    struct TestDir(PathBuf);

    impl ProjectDir for TestDir {
        fn open_dir(&self, name: &str) -> Result<Self, FsError> {
            let p = self.0.join(name);
            let md = std::fs::symlink_metadata(&p).map_err(|_| FsError::Missing)?;
            if md.file_type().is_symlink() {
                return Err(FsError::Link);
            }
            if !md.is_dir() {
                return Err(FsError::NotDir);
            }
            Ok(TestDir(p))
        }
        fn read_prefix(&self, name: &str, max: usize) -> Result<(Vec<u8>, u64), FsError> {
            let p = self.0.join(name);
            let md = std::fs::symlink_metadata(&p).map_err(|_| FsError::Missing)?;
            if md.file_type().is_symlink() {
                return Err(FsError::Link);
            }
            if !md.is_file() {
                return Err(FsError::NotFile);
            }
            let mut b = std::fs::read(&p).map_err(|_| FsError::Unreadable)?;
            b.truncate(max);
            Ok((b, md.len()))
        }
        fn entries(&self) -> Result<Vec<(String, EntryKind)>, FsError> {
            let mut v = Vec::new();
            for e in std::fs::read_dir(&self.0).map_err(|_| FsError::Unreadable)? {
                let e = e.map_err(|_| FsError::Unreadable)?;
                let t = e.file_type().map_err(|_| FsError::Unreadable)?;
                let k = if t.is_symlink() {
                    EntryKind::Link
                } else if t.is_dir() {
                    EntryKind::Dir
                } else if t.is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Other
                };
                v.push((e.file_name().to_string_lossy().into_owned(), k));
            }
            Ok(v)
        }
    }

    fn ctx(p: &Path) -> Context {
        let c = context(&TestDir(p.to_path_buf()));
        // Whatever a runner sends, the server accepts.
        assert_eq!(Context::parse(c.to_json().as_bytes()).unwrap(), c);
        c
    }

    fn skill(root: &Path, name: &str, body: &str) {
        let d = root.join(".agents/skills").join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(SKILL_FILE), body).unwrap();
    }

    fn skipped(c: &Context) -> Vec<(&str, &str)> {
        c.skipped
            .iter()
            .map(|s| (s.name.as_str(), s.reason.as_str()))
            .collect()
    }

    #[test]
    fn an_empty_folder_has_nothing_and_skips_nothing() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(ctx(d.path()), Context::default());
        assert_eq!(
            Context::default().to_json(),
            r#"{"instructions":null,"skills":[],"skipped":[]}"#
        );
        // `.agents` without `skills` is no error either.
        std::fs::create_dir(d.path().join(".agents")).unwrap();
        assert_eq!(ctx(d.path()), Context::default());
    }

    #[test]
    fn agents_md_wins_over_claude_md() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("CLAUDE.md"), "claude").unwrap();
        let i = ctx(d.path()).instructions.unwrap();
        assert_eq!((i.file.as_str(), i.text.as_str()), ("CLAUDE.md", "claude"));
        std::fs::write(d.path().join("AGENTS.md"), "\u{feff}agents").unwrap();
        let c = ctx(d.path());
        let i = c.instructions.unwrap();
        assert_eq!(
            (i.file.as_str(), i.text.as_str(), i.bytes, i.truncated),
            ("AGENTS.md", "agents", 9, false)
        );
        assert!(c.skipped.is_empty());
    }

    #[test]
    fn long_instructions_are_cut_on_a_character_boundary() {
        let d = tempfile::tempdir().unwrap();
        // 3-byte characters: 32 KiB isn't a multiple of 3.
        let text = "€".repeat(20_000);
        std::fs::write(d.path().join("AGENTS.md"), &text).unwrap();
        let i = ctx(d.path()).instructions.unwrap();
        assert!(i.truncated);
        assert_eq!(i.bytes, 60_000);
        assert_eq!(
            i.text.len(),
            PROJECT_INSTRUCTIONS_MAX - PROJECT_INSTRUCTIONS_MAX % 3
        );
        assert!(text.starts_with(&i.text));
        // Longer than what is read at all: still cut, still valid.
        let big = "é".repeat(INSTRUCTIONS_SCAN_BYTES);
        std::fs::write(d.path().join("AGENTS.md"), &big).unwrap();
        let i = ctx(d.path()).instructions.unwrap();
        assert!(i.truncated && i.text.len() <= PROJECT_INSTRUCTIONS_MAX);
        assert_eq!(i.bytes, big.len() as u64);
    }

    #[test]
    fn instructions_that_are_not_utf8_are_absent_and_reported() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("AGENTS.md"), b"caf\xe9").unwrap();
        let c = ctx(d.path());
        assert_eq!(c.instructions, None);
        assert_eq!(skipped(&c), [("AGENTS.md", "not_utf8")]);
        // CLAUDE.md stands in.
        std::fs::write(d.path().join("CLAUDE.md"), "ok").unwrap();
        let c = ctx(d.path());
        assert_eq!(c.instructions.as_ref().unwrap().file, "CLAUDE.md");
        assert_eq!(skipped(&c), [("AGENTS.md", "not_utf8")]);
        // A directory named AGENTS.md isn't a file.
        std::fs::remove_file(d.path().join("AGENTS.md")).unwrap();
        std::fs::create_dir(d.path().join("AGENTS.md")).unwrap();
        assert_eq!(skipped(&ctx(d.path())), [("AGENTS.md", "not_file")]);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_never_followed() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        let o = outside.path();
        std::fs::write(o.join("secret.md"), "SECRET-OUTSIDE").unwrap();
        skill(
            o,
            "far",
            "---\nname: far\ndescription: Far.\n---\nSECRET-OUTSIDE",
        );

        // AGENTS.md is a link: skipped, CLAUDE.md used.
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        symlink(o.join("secret.md"), p.join("AGENTS.md")).unwrap();
        std::fs::write(p.join("CLAUDE.md"), "plain").unwrap();
        let c = ctx(p);
        assert_eq!(c.instructions.as_ref().unwrap().text, "plain");
        assert_eq!(skipped(&c), [("AGENTS.md", "link")]);
        // Both links: nothing.
        std::fs::remove_file(p.join("CLAUDE.md")).unwrap();
        symlink(o.join("secret.md"), p.join("CLAUDE.md")).unwrap();
        let c = ctx(p);
        assert_eq!(c.instructions, None);
        assert_eq!(skipped(&c), [("AGENTS.md", "link"), ("CLAUDE.md", "link")]);
        assert!(!c.to_json().contains("SECRET"));

        // `.agents` is a link.
        let d = tempfile::tempdir().unwrap();
        symlink(o.join(".agents"), d.path().join(".agents")).unwrap();
        let c = ctx(d.path());
        assert!(c.skills.is_empty());
        assert_eq!(skipped(&c), [(".agents", "link")]);

        // `.agents/skills` is a link.
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".agents")).unwrap();
        symlink(o.join(".agents/skills"), d.path().join(".agents/skills")).unwrap();
        let c = ctx(d.path());
        assert!(c.skills.is_empty());
        assert_eq!(skipped(&c), [(".agents/skills", "link")]);

        // A skill folder is a link; a SKILL.md is a link.
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        skill(p, "ok", "---\nname: ok\ndescription: Fine.\n---\n");
        symlink(o.join(".agents/skills/far"), p.join(".agents/skills/far")).unwrap();
        std::fs::create_dir(p.join(".agents/skills/file-link")).unwrap();
        symlink(
            o.join(".agents/skills/far/SKILL.md"),
            p.join(".agents/skills/file-link/SKILL.md"),
        )
        .unwrap();
        let c = ctx(p);
        assert_eq!(c.skills.len(), 1);
        assert_eq!(c.skills[0].name, "ok");
        assert_eq!(skipped(&c), [("far", "link"), ("file-link", "link")]);
        assert!(!c.to_json().contains("SECRET"));
        assert!(!c.to_json().contains(&*o.to_string_lossy()));
    }

    #[test]
    fn skills_are_scanned_with_fixed_reasons() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        skill(p, "b-skill", "---\nname: b-skill\ndescription: B\n---\n");
        skill(p, "a-skill", "---\nname: a-skill\ndescription: A\n---\n");
        skill(p, "wrong", "---\nname: other\ndescription: A\n---\n");
        skill(p, "Bad Name", "---\nname: x\ndescription: A\n---\n");
        skill(p, ".hidden", "---\nname: hidden\ndescription: A\n---\n");
        skill(p, "no-desc", "---\nname: no-desc\n---\n");
        skill(
            p,
            "latin",
            "---\nname: latin\ndescription: caf\u{e9}\n---\n",
        );
        std::fs::write(
            p.join(".agents/skills/latin/SKILL.md"),
            b"---\nname: latin\ndescription: caf\xe9\n---\n",
        )
        .unwrap();
        let huge = format!("---\nname: huge\n{}", "# pad\n".repeat(4000));
        skill(p, "huge", &huge);
        std::fs::create_dir(p.join(".agents/skills/empty")).unwrap();
        std::fs::write(p.join(".agents/skills/loose.md"), "x").unwrap();
        let c = ctx(p);
        assert_eq!(
            c.skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["a-skill", "b-skill"]
        );
        assert_eq!(
            skipped(&c),
            [
                ("Bad Name", "invalid_name"),
                ("empty", "missing_skill_file"),
                ("huge", "too_large"),
                ("latin", "not_utf8"),
                ("no-desc", "invalid_front_matter"),
                ("wrong", "name_mismatch"),
            ]
        );
        // No file contents in `skipped`.
        assert!(!c.to_json().contains("# pad"));
    }

    #[test]
    fn not_a_folder_where_one_is_expected() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".agents"), "x").unwrap();
        assert_eq!(skipped(&ctx(d.path())), [(".agents", "not_dir")]);
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".agents")).unwrap();
        std::fs::write(d.path().join(".agents/skills"), "x").unwrap();
        assert_eq!(skipped(&ctx(d.path())), [(".agents/skills", "not_dir")]);
    }

    #[test]
    fn too_many_skills_stop_with_one_note() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..MAX_SKILLS + 3 {
            let n = format!("s{i:03}");
            skill(
                d.path(),
                &n,
                &format!("---\nname: {n}\ndescription: D\n---\n"),
            );
        }
        let c = ctx(d.path());
        assert_eq!(c.skills.len(), MAX_SKILLS);
        assert_eq!(skipped(&c), [("s064", "too_many")]);
    }

    #[test]
    fn the_server_refuses_answers_outside_the_contract() {
        for bad in [
            r#"{"instructions": {"file": "/etc/passwd", "text": "", "bytes": 0, "truncated": false}, "skills": [], "skipped": []}"#,
            r#"{"instructions": null, "skills": [{"name": "A", "description": "x"}], "skipped": []}"#,
            r#"{"instructions": null, "skills": [], "skipped": [{"name": "x", "reason": "ENOENT: /home/a"}]}"#,
            r#"{"instructions": null, "skills": [], "skipped": [{"name": "/home/a/x", "reason": "link"}]}"#,
            r#"{"instructions": null, "skills": [], "skipped": [], "extra": 1}"#,
            r#"[]"#,
        ] {
            assert!(Context::parse(bad.as_bytes()).is_err(), "{bad}");
        }
        let long = Context {
            instructions: Some(Instructions {
                file: "AGENTS.md".into(),
                text: "x".repeat(PROJECT_INSTRUCTIONS_MAX + 1),
                bytes: 1 << 20,
                truncated: true,
            }),
            ..Default::default()
        };
        assert!(long.validate().is_err());
    }

    #[test]
    fn source_defaults_to_the_runner() {
        assert_eq!(Source::parse(None), Ok(Source::Runner));
        assert_eq!(Source::parse(Some("runner")), Ok(Source::Runner));
        assert_eq!(Source::parse(Some("project")), Ok(Source::Project));
        assert!(Source::parse(Some("../x")).is_err());
    }
}
