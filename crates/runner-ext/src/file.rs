//! The runner config file: named MCP servers and a skills folder.
//!
//! ```json
//! {
//!   "mcp_servers": {
//!     "github": {"argv": ["github-mcp-server", "stdio"], "timeout_secs": 60,
//!                "env": {"LOG_LEVEL": "info"}}
//!   },
//!   "skills_dir": "/srv/metro/skills",
//!   "folder_roots": ["/srv/projects"]
//! }
//! ```
//!
//! Every invalid or ambiguous entry is an error (unknown fields, duplicate
//! keys, bad names, empty argv); nothing is silently dropped. An argv is a
//! fixed executable plus arguments and is never run through a shell. `env`
//! holds literal, non-secret variables added to that server's otherwise
//! cleared environment. `folder_roots` limits which folders a Space or Chat
//! may be given (see [`crate::chosen`]); absent means any folder, and an empty
//! list is an error rather than "nothing" or "anything". Error messages name the server and the field, never
//! an argument or an env value.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::{Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};

/// Largest config file read.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
pub const MAX_SERVERS: usize = 16;
pub const MAX_SERVER_NAME: usize = 40;
pub const MAX_ARGS: usize = 256;
pub const MAX_ARG_BYTES: usize = 8192;
pub const MAX_ENV: usize = 32;
pub const MAX_ENV_NAME: usize = 128;
pub const MAX_ENV_VALUE: usize = 4096;
pub const MAX_PATH_BYTES: usize = 4096;
/// The server `METRO_MCP_ARGV` stands for.
pub const LEGACY_SERVER: &str = "default";

/// One configured MCP server. `Debug` shows no argument or env value.
#[derive(Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub argv: Vec<String>,
    /// `None`: the runner's default MCP timeout.
    pub timeout_secs: Option<u64>,
    pub env: BTreeMap<String, String>,
}

impl fmt::Debug for McpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpServer")
            .field("name", &self.name)
            .field("args", &self.argv.len())
            .field("timeout_secs", &self.timeout_secs)
            .field("env", &self.env.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunnerFile {
    /// Sorted by name.
    pub mcp_servers: Vec<McpServer>,
    pub skills_dir: Option<PathBuf>,
    /// The operator's allowlist of folders a Space or Chat may use. `None`:
    /// any folder. Checked on every job, not only when a folder is chosen.
    pub folder_roots: Option<Vec<PathBuf>>,
    /// An organization runner's operator allows a personal Chat's shell
    /// commands and background tasks without a Docker sandbox. Off unless
    /// `true`. Never covers MCP servers.
    pub chat_unsandboxed_shell: bool,
}

impl RunnerFile {
    pub fn server(&self, name: &str) -> Option<&McpServer> {
        self.mcp_servers.iter().find(|s| s.name == name)
    }
}

/// A JSON object that refuses duplicate keys.
struct Unique<V>(BTreeMap<String, V>);

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Unique<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V2<V>(std::marker::PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for V2<V> {
            type Value = Unique<V>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Self::Value, A::Error> {
                let mut out = BTreeMap::new();
                while let Some(k) = m.next_key::<String>()? {
                    if out.contains_key(&k) {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate key {:?}",
                            crate::clip(&k, 64)
                        )));
                    }
                    let v = m.next_value()?;
                    out.insert(k, v);
                }
                Ok(Unique(out))
            }
        }
        d.deserialize_map(V2(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    mcp_servers: Option<Unique<RawServer>>,
    #[serde(default)]
    skills_dir: Option<String>,
    #[serde(default)]
    folder_roots: Option<Vec<String>>,
    #[serde(default)]
    chat_unsandboxed_shell: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServer {
    argv: Vec<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
    #[serde(default)]
    env: Option<Unique<String>>,
}

#[derive(Serialize)]
struct OutFile<'a> {
    mcp_servers: BTreeMap<&'a str, OutServer<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skills_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_roots: Option<Vec<String>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    chat_unsandboxed_shell: bool,
}

#[derive(Serialize)]
struct OutServer<'a> {
    argv: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    env: &'a BTreeMap<String, String>,
}

/// Parse and validate a config file. `max_timeout_secs` is the longest
/// session the runner can finish inside the server's job lease.
pub fn parse(bytes: &[u8], max_timeout_secs: u64) -> Result<RunnerFile, String> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("is larger than {MAX_FILE_BYTES} bytes"));
    }
    // serde would also take a struct from a JSON array.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err("not a valid runner config: must be a JSON object".into());
    }
    let raw: RawFile = serde_json::from_slice(bytes).map_err(|e| {
        let what = match e.classify() {
            // Field and type errors name fields in backticks; a string value
            // would be in double quotes, so those are blanked.
            serde_json::error::Category::Data => redact_quoted(crate::clip(&e.to_string(), 300)),
            _ => format!("invalid JSON at line {} column {}", e.line(), e.column()),
        };
        format!("not a valid runner config: {what}")
    })?;
    let mut servers = Vec::new();
    for (name, s) in raw.mcp_servers.map(|u| u.0).unwrap_or_default() {
        if !crate::valid_name(&name, MAX_SERVER_NAME) {
            return Err(format!(
                "MCP server name {:?} must be 1 to {MAX_SERVER_NAME} characters of a-z, 0-9, - and _",
                crate::clip(&name, 64)
            ));
        }
        servers.push(validate_server(
            McpServer {
                name,
                argv: s.argv,
                timeout_secs: s.timeout_secs,
                env: s.env.map(|u| u.0).unwrap_or_default(),
            },
            max_timeout_secs,
        )?);
    }
    if servers.len() > MAX_SERVERS {
        return Err(format!("more than {MAX_SERVERS} MCP servers"));
    }
    let skills_dir = raw.skills_dir.map(|d| validate_dir(&d)).transpose()?;
    let folder_roots = raw.folder_roots.map(validate_roots).transpose()?;
    Ok(RunnerFile {
        mcp_servers: servers,
        skills_dir,
        folder_roots,
        chat_unsandboxed_shell: raw.chat_unsandboxed_shell,
    })
}

/// `a "b" c` -> `a "…" c`: no quoted value survives into a message.
fn redact_quoted(m: &str) -> String {
    let mut out = String::with_capacity(m.len());
    let mut inside = false;
    for c in m.chars() {
        if c == '"' {
            if !inside {
                out.push_str("\"…\"");
            }
            inside = !inside;
        } else if !inside {
            out.push(c);
        }
    }
    out
}

/// Check one server (also for the desktop editor before it saves).
pub fn validate_server(s: McpServer, max_timeout_secs: u64) -> Result<McpServer, String> {
    let n = &s.name;
    if !crate::valid_name(n, MAX_SERVER_NAME) {
        return Err(format!(
            "MCP server name must be 1 to {MAX_SERVER_NAME} characters of a-z, 0-9, - and _"
        ));
    }
    validate_argv(&s.argv).map_err(|e| format!("MCP server {n:?}: argv {e}"))?;
    if let Some(t) = s.timeout_secs
        && !(1..=max_timeout_secs).contains(&t)
    {
        return Err(format!(
            "MCP server {n:?}: timeout_secs must be 1 to {max_timeout_secs}"
        ));
    }
    if s.env.len() > MAX_ENV {
        return Err(format!("MCP server {n:?}: more than {MAX_ENV} env entries"));
    }
    for (k, v) in &s.env {
        if !valid_env_name(k) {
            return Err(format!(
                "MCP server {n:?}: env name {:?} must match [A-Za-z_][A-Za-z0-9_]* (at most {MAX_ENV_NAME}) and not start with METRO_",
                crate::clip(k, 64)
            ));
        }
        if v.len() > MAX_ENV_VALUE || v.contains('\0') {
            return Err(format!(
                "MCP server {n:?}: env {k} must be at most {MAX_ENV_VALUE} bytes without NUL"
            ));
        }
    }
    Ok(s)
}

/// A JSON argv: a non-empty executable plus arguments, bounded, no NUL.
pub fn validate_argv(argv: &[String]) -> Result<(), String> {
    match argv.first() {
        None => Err("must not be empty".into()),
        Some(e) if e.is_empty() => Err("executable must not be empty".into()),
        _ if argv.len() > MAX_ARGS
            || argv
                .iter()
                .any(|a| a.len() > MAX_ARG_BYTES || a.contains('\0')) =>
        {
            Err(format!(
                "has more than {MAX_ARGS} entries, one longer than {MAX_ARG_BYTES} bytes, or a NUL"
            ))
        }
        _ => Ok(()),
    }
}

pub fn valid_env_name(k: &str) -> bool {
    let mut b = k.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_alphabetic() || c == b'_')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && k.len() <= MAX_ENV_NAME
        && !k.to_ascii_uppercase().starts_with("METRO_")
}

/// An absolute folder path, bounded.
pub fn validate_dir(d: &str) -> Result<PathBuf, String> {
    if d.is_empty() || d.len() > MAX_PATH_BYTES || d.contains('\0') {
        return Err(format!(
            "skills_dir must be 1 to {MAX_PATH_BYTES} bytes without NUL"
        ));
    }
    let p = PathBuf::from(d);
    if !p.is_absolute() {
        return Err("skills_dir must be an absolute path".into());
    }
    Ok(p)
}

/// `folder_roots`: a non-empty list of absolute folder paths, bounded. That
/// they exist and are plain folders is checked by the runner at startup
/// ([`crate::chosen::validate_roots`]), where the file system is.
fn validate_roots(roots: Vec<String>) -> Result<Vec<PathBuf>, String> {
    if roots.is_empty() {
        return Err(
            "folder_roots is empty; remove it to allow any folder, or list the folders allowed"
                .into(),
        );
    }
    roots
        .into_iter()
        .map(|r| {
            if r.is_empty() || r.len() > MAX_PATH_BYTES || r.contains('\0') {
                return Err(format!(
                    "folder_roots entries must be 1 to {MAX_PATH_BYTES} bytes without NUL"
                ));
            }
            let p = PathBuf::from(r);
            if !p.is_absolute() {
                return Err("folder_roots entries must be absolute paths".into());
            }
            Ok(p)
        })
        .collect()
}

/// The file's JSON, for an editor that saves it (pretty, sorted).
pub fn to_json(f: &RunnerFile) -> Vec<u8> {
    let out = OutFile {
        mcp_servers: f
            .mcp_servers
            .iter()
            .map(|s| {
                (
                    s.name.as_str(),
                    OutServer {
                        argv: &s.argv,
                        timeout_secs: s.timeout_secs,
                        env: &s.env,
                    },
                )
            })
            .collect(),
        skills_dir: f
            .skills_dir
            .as_deref()
            .map(Path::to_string_lossy)
            .map(Into::into),
        chat_unsandboxed_shell: f.chat_unsandboxed_shell,
        folder_roots: f
            .folder_roots
            .as_ref()
            .map(|r| r.iter().map(|p| p.to_string_lossy().into_owned()).collect()),
    };
    let mut v = serde_json::to_vec_pretty(&out).expect("json");
    v.push(b'\n');
    v
}

/// Add the legacy `METRO_MCP_ARGV` server as `default`. A file that also
/// defines `default` is ambiguous and refused.
pub fn with_legacy(
    mut f: RunnerFile,
    legacy_argv: Option<Vec<String>>,
) -> Result<RunnerFile, String> {
    let Some(argv) = legacy_argv else {
        return Ok(f);
    };
    if f.server(LEGACY_SERVER).is_some() {
        return Err(format!(
            "METRO_MCP_ARGV is set and the runner config also defines an MCP server named \
             {LEGACY_SERVER:?}; remove one of them"
        ));
    }
    if f.mcp_servers.len() >= MAX_SERVERS {
        return Err(format!("more than {MAX_SERVERS} MCP servers"));
    }
    f.mcp_servers.push(McpServer {
        name: LEGACY_SERVER.into(),
        argv,
        timeout_secs: None,
        env: BTreeMap::new(),
    });
    f.mcp_servers.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<RunnerFile, String> {
        parse(s.as_bytes(), 90)
    }

    fn absolute_test_path(name: &str) -> PathBuf {
        Path::new(if cfg!(windows) { r"C:\srv" } else { "/srv" }).join(name)
    }

    #[test]
    fn parses_servers_and_skills() {
        let skills = absolute_test_path("skills");
        let f = p(&serde_json::json!({
            "mcp_servers": {
                "b": {"argv": ["x"]},
                "a-1_z": {"argv": ["y", "--z"], "timeout_secs": 30, "env": {"LOG": "1"}}
            },
            "skills_dir": skills,
        })
        .to_string())
        .unwrap();
        assert_eq!(f.mcp_servers.len(), 2);
        assert_eq!(f.mcp_servers[0].name, "a-1_z");
        assert_eq!(f.mcp_servers[0].timeout_secs, Some(30));
        assert_eq!(f.mcp_servers[0].env["LOG"], "1");
        assert_eq!(f.skills_dir, Some(skills));
        assert_eq!(p("{}").unwrap(), RunnerFile::default());
        // Round trip through the editor's writer.
        assert_eq!(parse(&to_json(&f), 90).unwrap(), f);
    }

    #[test]
    fn refuses_anything_ambiguous_or_unbounded() {
        for bad in [
            r#"{"mcp_server": {}}"#,
            r#"{"mcp_servers": {"A": {"argv": ["x"]}}}"#,
            r#"{"mcp_servers": {"a b": {"argv": ["x"]}}}"#,
            r#"{"mcp_servers": {"": {"argv": ["x"]}}}"#,
            r#"{"mcp_servers": {"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa": {"argv": ["x"]}}}"#,
            r#"{"mcp_servers": {"a": {"argv": []}}}"#,
            r#"{"mcp_servers": {"a": {"argv": [""]}}}"#,
            r#"{"mcp_servers": {"a": {"argv": "x y"}}}"#,
            r#"{"mcp_servers": {"a": {"argv": ["x"], "shell": true}}}"#,
            r#"{"mcp_servers": {"a": {"argv": ["x"], "timeout_secs": 0}}}"#,
            r#"{"mcp_servers": {"a": {"argv": ["x"], "timeout_secs": 91}}}"#,
            r#"{"mcp_servers": {"a": {"argv": ["x"], "env": {"METRO_RUNNER_TOKEN": "x"}}}}"#,
            r#"{"mcp_servers": {"a": {"argv": ["x"], "env": {"1X": "x"}}}}"#,
            r#"{"mcp_servers": {"a": {"argv": ["x"]}, "a": {"argv": ["y"]}}}"#,
            r#"{"mcp_servers": {"a": {"argv": ["x"], "env": {"K": "1", "K": "2"}}}}"#,
            r#"{"skills_dir": "relative/skills"}"#,
            r#"{"skills_dir": ""}"#,
            r#"[]"#,
            r#"{"#,
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        let many: String = (0..17)
            .map(|i| format!(r#""s{i}": {{"argv": ["x"]}}"#))
            .collect::<Vec<_>>()
            .join(",");
        assert!(p(&format!(r#"{{"mcp_servers": {{{many}}}}}"#)).is_err());
    }

    #[test]
    fn errors_never_show_values() {
        let e = p(r#"{"mcp_servers": {"a": {"argv": ["x"], "env": {"K": "sekrit\u0000"}}}}"#)
            .unwrap_err();
        assert!(!e.contains("sekrit"), "{e}");
        let e = p(r#"{"mcp_servers": {"a": {"argv": ["sekrit-exe"], "timeout_secs": 0}}}"#)
            .unwrap_err();
        assert!(!e.contains("sekrit"), "{e}");
        let e = p(r#"{"mcp_servers": {"a": {"argv": "sekrit cmd"}}}"#).unwrap_err();
        assert!(!e.contains("sekrit") && e.contains("expected"), "{e}");
        let e = p(r#"{"mcp_servers": {"a": {"argv": ["x"], "shell": 1}}}"#).unwrap_err();
        assert!(e.contains("`shell`"), "{e}");
        let f = p(
            r#"{"mcp_servers": {"a": {"argv": ["x", "--token=sekrit"], "env": {"K": "sekrit"}}}}"#,
        )
        .unwrap();
        assert!(!format!("{f:?}").contains("sekrit"));
    }

    #[test]
    fn legacy_argv_is_the_default_server() {
        let f = with_legacy(
            p(r#"{"mcp_servers": {"z": {"argv": ["z"]}}}"#).unwrap(),
            Some(vec!["m".into()]),
        )
        .unwrap();
        assert_eq!(
            f.mcp_servers
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["default", "z"]
        );
        assert!(
            with_legacy(
                p(r#"{"mcp_servers": {"default": {"argv": ["z"]}}}"#).unwrap(),
                Some(vec!["m".into()])
            )
            .is_err()
        );
        assert_eq!(
            with_legacy(RunnerFile::default(), None).unwrap(),
            RunnerFile::default()
        );
    }

    #[test]
    fn folder_roots_are_optional_absolute_and_never_empty() {
        assert_eq!(p("{}").unwrap().folder_roots, None);
        let roots = vec![absolute_test_path("a"), absolute_test_path("b")];
        let ok = p(&serde_json::json!({"folder_roots": roots}).to_string()).unwrap();
        assert_eq!(ok.folder_roots, Some(roots));
        // It round-trips through the editor's JSON.
        assert_eq!(parse(&to_json(&ok), 90).unwrap(), ok);
        for bad in [
            r#"{"folder_roots": []}"#,
            r#"{"folder_roots": ["rel/x"]}"#,
            r#"{"folder_roots": [""]}"#,
            r#"{"folder_roots": "/srv"}"#,
            r#"{"folder_roots": [1]}"#,
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        assert!(p(r#"{"folder_roots": []}"#).unwrap_err().contains("empty"));
    }

    #[test]
    fn the_chat_sandbox_waiver_is_a_plain_opt_in() {
        assert!(!p("{}").unwrap().chat_unsandboxed_shell);
        let on = p(r#"{"chat_unsandboxed_shell": true}"#).unwrap();
        assert!(on.chat_unsandboxed_shell);
        assert_eq!(parse(&to_json(&on), 90).unwrap(), on);
        // Off isn't written; anything but a bool is an error.
        assert!(
            !String::from_utf8(to_json(&RunnerFile::default()))
                .unwrap()
                .contains("chat_")
        );
        assert!(p(r#"{"chat_unsandboxed_shell": "yes"}"#).is_err());
    }
}
