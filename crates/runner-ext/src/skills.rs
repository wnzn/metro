//! Agent Skills: `<skills_dir>/<name>/SKILL.md`, starting with YAML front
//! matter that has at least `name` (equal to the folder name) and
//! `description`.
//!
//! ```text
//! ---
//! name: pdf-forms
//! description: Fill in PDF forms. Use when the user asks to fill a PDF.
//! ---
//! # Instructions …
//! ```
//!
//! Only the two keys are read; other keys (`license`, `metadata`, …) are
//! skipped. The parser understands plain, single- and double-quoted scalars
//! and `|` / `>` block scalars, which is what skill files use; anything else
//! for `name` or `description` makes that skill invalid (reported, never
//! guessed). Skills are files to read: a runner never executes anything in a
//! skill folder.

use std::io::Read;
use std::path::Path;

pub const SKILL_FILE: &str = "SKILL.md";
pub const MAX_SKILLS: usize = 64;
pub const MAX_SKILL_NAME: usize = 64;
pub const MAX_DESCRIPTION: usize = 1024;
/// Front matter must end within this many bytes of the file's start.
pub const MAX_FRONT_MATTER: usize = 16 * 1024;
/// Largest file `skill_read` returns in full; longer ones are cut.
pub const MAX_READ_BYTES: usize = 256 * 1024;
pub const MAX_ISSUES: usize = 16;
const MAX_ENTRIES_SCANNED: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// Valid skills, sorted by name, at most [`MAX_SKILLS`].
    pub skills: Vec<Skill>,
    /// Short notes about folders that aren't valid skills.
    pub issues: Vec<String>,
}

impl Scan {
    fn issue(&mut self, s: String) {
        if self.issues.len() < MAX_ISSUES {
            self.issues.push(crate::clip(&s, 300).to_owned());
        }
    }
}

/// A skill name per the Agent Skills format: `[a-z0-9-]`, 1 to 64, no
/// leading, trailing or doubled hyphen.
pub fn valid_skill_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= MAX_SKILL_NAME
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !n.starts_with('-')
        && !n.ends_with('-')
        && !n.contains("--")
}

/// Parse `name` and `description` from the start of a SKILL.md.
pub fn parse_front_matter(text: &str) -> Result<Skill, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
    if lines.next() != Some("---") {
        return Err("SKILL.md must start with a --- front matter line".into());
    }
    let mut body = Vec::new();
    let mut used = 4;
    let mut closed = false;
    for l in lines {
        used += l.len() + 1;
        if used > MAX_FRONT_MATTER {
            return Err(format!(
                "front matter is not closed within {MAX_FRONT_MATTER} bytes"
            ));
        }
        if l == "---" || l == "..." {
            closed = true;
            break;
        }
        body.push(l);
    }
    if !closed {
        return Err("front matter has no closing --- line".into());
    }
    let mut name = None;
    let mut description = None;
    let mut i = 0;
    while i < body.len() {
        let l = body[i];
        i += 1;
        if l.trim().is_empty() || l.starts_with('#') || l.starts_with([' ', '\t']) {
            continue;
        }
        let Some((key, rest)) = l.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key != "name" && key != "description" {
            continue;
        }
        let rest = rest.trim();
        let value = if let Some(ind) = rest.strip_prefix(['|', '>']) {
            let folded = rest.starts_with('>');
            if !ind.is_empty() && !matches!(ind, "-" | "+") {
                return Err(format!("{key}: unsupported block scalar header"));
            }
            let mut parts = Vec::new();
            while i < body.len() && (body[i].starts_with([' ', '\t']) || body[i].trim().is_empty())
            {
                parts.push(body[i].trim());
                i += 1;
            }
            let sep = if folded { " " } else { "\n" };
            parts.join(sep).trim().to_owned()
        } else {
            scalar(rest).ok_or_else(|| format!("{key}: unsupported or unterminated value"))?
        };
        let slot = if key == "name" {
            &mut name
        } else {
            &mut description
        };
        if slot.is_some() {
            return Err(format!("{key} appears twice"));
        }
        *slot = Some(value);
    }
    let name = name.ok_or("front matter has no name")?;
    // One line for the agent's list; whitespace runs collapse.
    let description = description
        .ok_or("front matter has no description")?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if !valid_skill_name(&name) {
        return Err(format!(
            "name must be 1 to {MAX_SKILL_NAME} characters of a-z, 0-9 and single hyphens"
        ));
    }
    if description.is_empty() || description.chars().count() > MAX_DESCRIPTION {
        return Err(format!(
            "description must be 1 to {MAX_DESCRIPTION} characters"
        ));
    }
    if description.chars().any(char::is_control) {
        return Err("description has control characters".into());
    }
    Ok(Skill { name, description })
}

fn scalar(v: &str) -> Option<String> {
    if let Some(inner) = v.strip_prefix('\'') {
        let inner = inner.strip_suffix('\'')?;
        if inner.replace("''", "").contains('\'') {
            return None;
        }
        return Some(inner.replace("''", "'"));
    }
    if let Some(inner) = v.strip_prefix('"') {
        let inner = inner.strip_suffix('"')?;
        let mut out = String::new();
        let mut it = inner.chars();
        while let Some(c) = it.next() {
            match c {
                '\\' => match it.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    _ => return None,
                },
                '"' => return None,
                c => out.push(c),
            }
        }
        return Some(out);
    }
    // A plain scalar ends at a ` #` comment.
    let v = match v.find(" #") {
        Some(i) => &v[..i],
        None => v,
    };
    let v = v.trim();
    if v.starts_with(['[', '{', '&', '*', '!', '%', '@', '`']) {
        return None;
    }
    Some(v.to_owned())
}

/// List the skills in `dir`. Links (symlinks, junctions) are skipped, never
/// followed, both for skill folders and for their SKILL.md. Never fails:
/// problems are notes in [`Scan::issues`].
pub fn scan(dir: &Path) -> Scan {
    let mut out = Scan::default();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            out.issue(format!("the skills folder can't be read ({:?})", e.kind()));
            return out;
        }
    };
    let mut names: Vec<String> = Vec::new();
    for e in entries.take(MAX_ENTRIES_SCANNED).flatten() {
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        // file_type() doesn't follow links.
        match e.file_type() {
            Ok(t) if t.is_dir() => names.push(name),
            Ok(t) if t.is_symlink() => out.issue(format!("{name:?} is a link and is skipped")),
            _ => {}
        }
    }
    names.sort();
    for name in names {
        if !valid_skill_name(&name) {
            out.issue(format!(
                "folder {:?} isn't a valid skill name",
                crate::clip(&name, 64)
            ));
            continue;
        }
        match read_front(&dir.join(&name).join(SKILL_FILE)) {
            Ok(text) => match parse_front_matter(&text) {
                Ok(s) if s.name == name => {
                    if out.skills.len() >= MAX_SKILLS {
                        out.issue(format!(
                            "more than {MAX_SKILLS} skills; the rest are skipped"
                        ));
                        break;
                    }
                    out.skills.push(s);
                }
                Ok(_) => out.issue(format!(
                    "{name}: front matter name differs from the folder name"
                )),
                Err(e) => out.issue(format!("{name}: {e}")),
            },
            Err(e) => out.issue(format!("{name}: {e}")),
        }
    }
    out
}

/// The first [`MAX_FRONT_MATTER`] bytes of a regular, unlinked file.
fn read_front(path: &Path) -> Result<String, String> {
    let md = std::fs::symlink_metadata(path).map_err(|_| format!("no readable {SKILL_FILE}"))?;
    if !md.file_type().is_file() {
        return Err(format!("{SKILL_FILE} is not a regular file"));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc_flags());
    }
    let f = opts
        .open(path)
        .map_err(|_| format!("no readable {SKILL_FILE}"))?;
    let mut buf = Vec::new();
    f.take(MAX_FRONT_MATTER as u64 + 8)
        .read_to_end(&mut buf)
        .map_err(|_| format!("{SKILL_FILE} can't be read"))?;
    // A cut multi-byte character at the end doesn't matter for the header.
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(unix)]
fn libc_flags() -> i32 {
    libc::O_NOFOLLOW | libc::O_NONBLOCK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_front_matter() {
        let s = parse_front_matter(
            "---\nname: pdf-forms\ndescription: Fill PDF forms. # note\nlicense: MIT\nmetadata:\n  a: b\n---\n# Body\n",
        )
        .unwrap();
        assert_eq!(
            s,
            Skill {
                name: "pdf-forms".into(),
                description: "Fill PDF forms.".into()
            }
        );
        let s = parse_front_matter(
            "\u{feff}---\r\nname: 'x'\r\ndescription: >-\r\n  Two\r\n  lines\r\n---\r\n",
        )
        .unwrap();
        assert_eq!(s.description, "Two lines");
        let s = parse_front_matter("---\nname: \"a1\"\ndescription: |\n  a\n  b\n---").unwrap();
        assert_eq!(s.description, "a b");
        let s = parse_front_matter("---\nname: a\ndescription: 'it''s'\n---").unwrap();
        assert_eq!(s.description, "it's");
    }

    #[test]
    fn refuses_invalid_front_matter() {
        for bad in [
            "name: a\ndescription: b\n",
            "---\nname: a\ndescription: b\n",
            "---\nname: A\ndescription: b\n---",
            "---\nname: a--b\ndescription: b\n---",
            "---\nname: -a\ndescription: b\n---",
            "---\nname: a\n---",
            "---\ndescription: b\n---",
            "---\nname: a\ndescription: [b]\n---",
            "---\nname: a\nname: b\ndescription: c\n---",
            "---\nname: a\ndescription: \"open\n---",
            "---\nname: a\ndescription:\n---",
        ] {
            assert!(parse_front_matter(bad).is_err(), "{bad:?}");
        }
        let long = format!("---\nname: a\ndescription: {}\n---", "x".repeat(1025));
        assert!(parse_front_matter(&long).is_err());
        let unclosed = format!("---\nname: a\ndescription: b\n{}", "#\n".repeat(9000));
        assert!(parse_front_matter(&unclosed).is_err());
    }

    #[test]
    fn scans_folders_and_skips_links() {
        let d = tempfile::tempdir().unwrap();
        let mk = |n: &str, body: &str| {
            std::fs::create_dir_all(d.path().join(n)).unwrap();
            std::fs::write(d.path().join(n).join(SKILL_FILE), body).unwrap();
        };
        mk("b-skill", "---\nname: b-skill\ndescription: B\n---\n");
        mk("a-skill", "---\nname: a-skill\ndescription: A\n---\n");
        mk("wrong", "---\nname: other\ndescription: A\n---\n");
        mk("Bad Name", "---\nname: x\ndescription: A\n---\n");
        mk(".hidden", "---\nname: hidden\ndescription: A\n---\n");
        std::fs::create_dir(d.path().join("empty")).unwrap();
        #[cfg(unix)]
        {
            let o = tempfile::tempdir().unwrap();
            std::fs::create_dir(o.path().join("linked")).unwrap();
            std::fs::write(
                o.path().join("linked").join(SKILL_FILE),
                "---\nname: linked\ndescription: L\n---",
            )
            .unwrap();
            std::os::unix::fs::symlink(o.path().join("linked"), d.path().join("linked")).unwrap();
            mk("filelink", "");
            std::fs::remove_file(d.path().join("filelink").join(SKILL_FILE)).unwrap();
            std::os::unix::fs::symlink(
                o.path().join("linked").join(SKILL_FILE),
                d.path().join("filelink").join(SKILL_FILE),
            )
            .unwrap();
        }
        let s = scan(d.path());
        assert_eq!(
            s.skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["a-skill", "b-skill"]
        );
        assert!(s.issues.iter().any(|i| i.contains("wrong")));
        assert!(s.issues.iter().any(|i| i.contains("empty")));
        #[cfg(unix)]
        {
            assert!(
                s.issues
                    .iter()
                    .any(|i| i.contains("linked") && i.contains("link"))
            );
            assert!(s.issues.iter().any(|i| i.starts_with("filelink")));
        }
        assert!(scan(&d.path().join("missing")).issues[0].contains("can't be read"));
    }
}
