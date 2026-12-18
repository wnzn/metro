//! Runner extensions shared by `metro-runner`, the desktop app's built-in
//! runner (`metro-connector`) and `metro-server`.
//!
//! - [`chosen`]: the folder checks for a folder chosen per assignment.
//! - [`file`]: the runner config file: named MCP servers (JSON argv, never a
//!   shell) and a skills folder, strictly validated.
//! - [`files`]: the Files tab's `files_v1` contract (entry mtimes and the
//!   write conflict check).
//! - [`skills`]: Agent Skills (`<skills>/<name>/SKILL.md` with YAML front
//!   matter `name` and `description`).
//! - [`project`]: project instructions (`AGENTS.md` / `CLAUDE.md`) and
//!   project skills (`.agents/skills`) of an assignment's folder
//!   (`project_v1`), behind each runner's own link-refusing jail.
//! - [`report`]: what a runner tells the server about its MCP servers and
//!   skills (bounded, validated again by the server). Never argv or env.
//! - [`mcp`]: a sans-IO MCP (JSON-RPC 2.0 over newline-delimited stdio)
//!   protocol core; each runner brings its own process I/O.
//! - [`tasks`]: background tasks and runner OS reporting: the host platform
//!   and features in the claim body, the `workspace.task_start` job, the task
//!   channel's report and orders, and output cleaning. Bounded and validated
//!   on both sides.

pub mod chosen;
pub mod file;
pub mod files;
pub mod mcp;
pub mod project;
pub mod report;
pub mod skills;
pub mod tasks;

/// A name of an MCP server or a skill: `[a-z0-9_-]`, 1 to `max` bytes.
pub fn valid_name(name: &str, max: usize) -> bool {
    !name.is_empty()
        && name.len() <= max
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// `s` cut to at most `max` bytes on a character boundary.
pub fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}
