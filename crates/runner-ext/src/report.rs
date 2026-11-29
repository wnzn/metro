//! What a runner reports about its MCP servers and skills
//! (`POST /v1/runner/capabilities`). Names, statuses, tool names and skill
//! descriptions only: never an argv, an env value or server output.
//!
//! ```json
//! {
//!   "mcp_servers": [
//!     {"name": "github", "status": "ok", "tool_count": 2, "tools": ["create_issue", "search"]},
//!     {"name": "notes", "status": "disabled", "reason": "needs METRO_SANDBOX=docker"}
//!   ],
//!   "skills": [{"name": "pdf-forms", "description": "Fill PDF forms."}],
//!   "skill_issues": ["drafts: front matter has no description"],
//!   "config_error": null
//! }
//! ```

use serde::{Deserialize, Serialize};

use crate::skills::{MAX_DESCRIPTION, MAX_ISSUES, MAX_SKILLS, Skill, valid_skill_name};

pub const MAX_REPORT_BYTES: usize = 192 * 1024;
pub const MAX_TOOL_NAMES: usize = 100;
pub const MAX_TOOL_NAME: usize = 128;
pub const MAX_TOOL_COUNT: u32 = 2000;
pub const MAX_REASON: usize = 300;
pub const MAX_CONFIG_ERROR: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Configured; its tools haven't been listed yet.
    Configured,
    /// The last session with it worked.
    Ok,
    /// The last session with it failed (`reason`).
    Error,
    /// This runner won't start it (`reason`, for example no sandbox).
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerReport {
    pub name: String,
    pub status: Status,
    /// Known after a successful tool listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_count: Option<u32>,
    /// The first [`MAX_TOOL_NAMES`] tool names, when known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    #[serde(default)]
    pub mcp_servers: Vec<ServerReport>,
    #[serde(default)]
    pub skills: Vec<Skill>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_issues: Vec<String>,
    /// The config file couldn't be used (its servers and skills are off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_error: Option<String>,
}

/// One line without control characters, at most `max` bytes.
pub fn line(s: &str, max: usize) -> String {
    let one: String = s
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    crate::clip(one.trim(), max).to_owned()
}

impl Report {
    /// Parse and validate a report from an untrusted body.
    pub fn parse(body: &[u8]) -> Result<Report, String> {
        if body.len() > MAX_REPORT_BYTES {
            return Err(format!("report is larger than {MAX_REPORT_BYTES} bytes"));
        }
        // serde would also take a struct from a JSON array.
        if body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err("invalid report: must be a JSON object".into());
        }
        let r: Report = serde_json::from_slice(body)
            .map_err(|e| format!("invalid report: {}", line(&e.to_string(), 200)))?;
        r.validate()?;
        Ok(r)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.mcp_servers.len() > crate::file::MAX_SERVERS {
            return Err("too many MCP servers".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for s in &self.mcp_servers {
            if !crate::valid_name(&s.name, crate::file::MAX_SERVER_NAME) || !seen.insert(&s.name) {
                return Err("invalid or duplicate MCP server name".into());
            }
            if s.tools.len() > MAX_TOOL_NAMES
                || s.tools.iter().any(|t| {
                    t.is_empty() || t.len() > MAX_TOOL_NAME || t.chars().any(char::is_control)
                })
                || s.tool_count.is_some_and(|n| n > MAX_TOOL_COUNT)
            {
                return Err(format!("MCP server {}: invalid tool list", s.name));
            }
            if s.reason
                .as_ref()
                .is_some_and(|r| r.len() > MAX_REASON || r.chars().any(char::is_control))
            {
                return Err(format!("MCP server {}: invalid reason", s.name));
            }
        }
        if self.skills.len() > MAX_SKILLS {
            return Err("too many skills".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for s in &self.skills {
            if !valid_skill_name(&s.name) || !seen.insert(&s.name) {
                return Err("invalid or duplicate skill name".into());
            }
            if s.description.is_empty()
                || s.description.chars().count() > MAX_DESCRIPTION
                || s.description.chars().any(char::is_control)
            {
                return Err(format!("skill {}: invalid description", s.name));
            }
        }
        if self.skill_issues.len() > MAX_ISSUES
            || self
                .skill_issues
                .iter()
                .any(|i| i.len() > MAX_REASON || i.chars().any(char::is_control))
        {
            return Err("invalid skill issues".into());
        }
        if self
            .config_error
            .as_ref()
            .is_some_and(|e| e.len() > MAX_CONFIG_ERROR || e.chars().any(char::is_control))
        {
            return Err("invalid config_error".into());
        }
        Ok(())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_bounds() {
        let r = Report {
            mcp_servers: vec![ServerReport {
                name: "github".into(),
                status: Status::Ok,
                tool_count: Some(1),
                tools: vec!["search".into()],
                reason: None,
            }],
            skills: vec![Skill {
                name: "pdf".into(),
                description: "Fill PDFs.".into(),
            }],
            skill_issues: vec![],
            config_error: None,
        };
        assert_eq!(Report::parse(r.to_json().as_bytes()).unwrap(), r);
        assert_eq!(Report::parse(b"{}").unwrap(), Report::default());
        for bad in [
            r#"{"mcp_servers": [{"name": "A", "status": "ok"}]}"#,
            r#"{"mcp_servers": [{"name": "a", "status": "ok"}, {"name": "a", "status": "ok"}]}"#,
            r#"{"mcp_servers": [{"name": "a", "status": "weird"}]}"#,
            r#"{"mcp_servers": [{"name": "a", "status": "ok", "argv": ["x"]}]}"#,
            r#"{"mcp_servers": [{"name": "a", "status": "ok", "tool_count": 5000}]}"#,
            r#"{"skills": [{"name": "a", "description": ""}]}"#,
            r#"{"skills": [{"name": "a", "description": "x\ny"}]}"#,
            r#"{"extra": 1}"#,
        ] {
            assert!(Report::parse(bad.as_bytes()).is_err(), "{bad}");
        }
        assert_eq!(line("a\u{7}b\nsecond", 10), "a b");
    }
}
