//! Sans-IO MCP client core (JSON-RPC 2.0, newline-delimited stdio).
//!
//! One session per job: `initialize` -> `notifications/initialized` ->
//! `tools/list` (paginated) or `tools/call` -> close. Server-to-client
//! requests are answered: `ping` with `{}`, everything else (sampling,
//! roots, elicitation) with "method not found", since the client advertises
//! no capabilities. The caller owns the process and its deadline; this
//! module only builds and classifies messages.

use serde_json::{Map, Value, json};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Longest line read from a server.
pub const MAX_LINE: usize = 8 * 1024 * 1024;
pub const MAX_PAGES: usize = 50;
pub const MAX_TOOLS: usize = 2000;
/// Unrelated messages tolerated while waiting for one response.
pub const MAX_INTERLEAVED: usize = 10_000;

pub fn request(id: u64, method: &str, params: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
        .expect("json")
}

pub fn notification(method: &str, params: Option<Value>) -> Vec<u8> {
    let mut m = json!({"jsonrpc": "2.0", "method": method});
    if let Some(p) = params {
        m["params"] = p;
    }
    serde_json::to_vec(&m).expect("json")
}

pub fn initialize_params(client: &str, version: &str) -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": {"name": client, "version": version}
    })
}

/// The negotiated version and server info from an `initialize` result.
pub fn check_initialize(init: &Value) -> Result<(String, Value), String> {
    let v = init
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !SUPPORTED_VERSIONS.contains(&v) {
        return Err(format!(
            "server negotiated unsupported MCP protocol version {:?}",
            crate::clip(v, 64)
        ));
    }
    if init
        .get("capabilities")
        .and_then(|c| c.get("tools"))
        .is_none()
    {
        return Err("server does not advertise the 'tools' capability".into());
    }
    Ok((
        v.to_owned(),
        init.get("serverInfo").cloned().unwrap_or(Value::Null),
    ))
}

/// What one line from the server means while waiting for response `id`.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// A server request: send this answer, keep waiting.
    Reply(Vec<u8>),
    /// A notification or an unrelated response: keep waiting.
    Skip,
    /// The response: its result, or the server's JSON-RPC error.
    Response(Result<Value, String>),
    /// The stream is broken; end the session.
    Fatal(String),
}

pub fn classify(line: &str, id: u64, method: &str) -> Incoming {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return Incoming::Fatal(format!("MCP server sent invalid JSON: {e}")),
    };
    // Batches are not used by this client; servers must not send them unprompted.
    let Some(obj) = msg.as_object() else {
        return Incoming::Fatal("MCP server sent a non-object message".into());
    };
    if let Some(m) = obj.get("method").and_then(Value::as_str) {
        return match obj.get("id") {
            Some(req_id) => {
                let reply = if m == "ping" {
                    json!({"jsonrpc": "2.0", "id": req_id, "result": {}})
                } else {
                    json!({"jsonrpc": "2.0", "id": req_id,
                           "error": {"code": -32601, "message": "method not supported by metro-runner"}})
                };
                Incoming::Reply(serde_json::to_vec(&reply).expect("json"))
            }
            // Notifications (progress, logging, list_changed) are ignored.
            None => Incoming::Skip,
        };
    }
    if obj.get("id").and_then(Value::as_u64) != Some(id) {
        return Incoming::Skip;
    }
    if let Some(err) = obj.get("error") {
        let code = err.get("code").and_then(Value::as_i64).unwrap_or(0);
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("(no message)");
        return Incoming::Response(Err(format!("MCP {method} failed: [{code}] {message}")));
    }
    match obj.get("result") {
        Some(r) => Incoming::Response(Ok(r.clone())),
        None => Incoming::Fatal(format!(
            "MCP response to {method} has neither result nor error"
        )),
    }
}

/// Collects `tools/list` pages.
#[derive(Default)]
pub struct ToolPages {
    tools: Vec<Value>,
    cursor: Option<String>,
    pages: usize,
}

impl ToolPages {
    pub fn params(&self) -> Value {
        match &self.cursor {
            Some(c) => json!({"cursor": c}),
            None => json!({}),
        }
    }

    /// Add one page; true while another page should be fetched.
    pub fn add(&mut self, r: &Value) -> Result<bool, String> {
        self.pages += 1;
        let page = r
            .get("tools")
            .and_then(Value::as_array)
            .ok_or("tools/list result has no 'tools' array")?;
        for t in page {
            if self.tools.len() >= MAX_TOOLS {
                return Ok(false);
            }
            let mut o = Map::new();
            for k in ["name", "title", "description", "inputSchema"] {
                if let Some(v) = t.get(k) {
                    o.insert(k.into(), v.clone());
                }
            }
            self.tools.push(Value::Object(o));
        }
        match r.get("nextCursor").and_then(Value::as_str) {
            Some(c)
                if !c.is_empty() && Some(c) != self.cursor.as_deref() && self.pages < MAX_PAGES =>
            {
                self.cursor = Some(c.to_string());
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub fn finish(self) -> Vec<Value> {
        self.tools
    }
}

pub fn call_params(name: &str, arguments: Value) -> Value {
    json!({"name": name, "arguments": arguments})
}

/// The tool names of a listing, for the capability report.
pub fn tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .filter(|n| {
            !n.is_empty()
                && n.len() <= crate::report::MAX_TOOL_NAME
                && !n.chars().any(char::is_control)
        })
        .take(crate::report::MAX_TOOL_NAMES)
        .map(str::to_owned)
        .collect()
}

/// Render a `tools/call` result to (ok, text).
pub fn render_call_result(r: &Value) -> (bool, String) {
    let is_error = r.get("isError").and_then(Value::as_bool).unwrap_or(false);
    let mut parts = Vec::new();
    if let Some(content) = r.get("content").and_then(Value::as_array) {
        for c in content {
            match (
                c.get("type").and_then(Value::as_str),
                c.get("text").and_then(Value::as_str),
            ) {
                (Some("text"), Some(t)) => parts.push(t.to_string()),
                (Some(kind @ ("image" | "audio")), _) => {
                    let mime = c.get("mimeType").and_then(Value::as_str).unwrap_or("?");
                    let len = c
                        .get("data")
                        .and_then(Value::as_str)
                        .map(str::len)
                        .unwrap_or(0);
                    parts.push(format!(
                        "[{kind} content omitted: {mime}, {len} base64 chars]"
                    ));
                }
                _ => parts.push(c.to_string()),
            }
        }
    }
    if parts.is_empty()
        && let Some(s) = r.get("structuredContent")
    {
        parts.push(s.to_string());
    }
    (!is_error, parts.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_content() {
        let (ok, t) = render_call_result(
            &json!({"content":[{"type":"text","text":"a"},{"type":"image","data":"AAAA","mimeType":"image/png"}]}),
        );
        assert!(ok);
        assert_eq!(t, "a\n[image content omitted: image/png, 4 base64 chars]");
        let (ok, t) =
            render_call_result(&json!({"content":[], "structuredContent":{"x":1}, "isError":true}));
        assert!(!ok);
        assert_eq!(t, r#"{"x":1}"#);
    }

    #[test]
    fn classifies_lines() {
        assert_eq!(
            classify(
                r#"{"jsonrpc":"2.0","method":"notifications/progress"}"#,
                1,
                "x"
            ),
            Incoming::Skip
        );
        assert_eq!(
            classify(r#"{"jsonrpc":"2.0","id":7,"result":{}}"#, 1, "x"),
            Incoming::Skip
        );
        assert!(matches!(
            classify(r#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#, 1, "x"),
            Incoming::Reply(_)
        ));
        assert_eq!(
            classify(r#"{"jsonrpc":"2.0","id":1,"result":{"a":1}}"#, 1, "x"),
            Incoming::Response(Ok(json!({"a":1})))
        );
        assert!(matches!(
            classify(r#"{"id":1,"error":{"code":-1,"message":"no"}}"#, 1, "x"),
            Incoming::Response(Err(_))
        ));
        assert!(matches!(classify("nope", 1, "x"), Incoming::Fatal(_)));
        assert!(matches!(classify("[1]", 1, "x"), Incoming::Fatal(_)));
        assert!(matches!(
            classify(r#"{"id":1}"#, 1, "x"),
            Incoming::Fatal(_)
        ));
    }

    #[test]
    fn pages_and_names() {
        let mut p = ToolPages::default();
        assert!(
            p.add(&json!({"tools":[{"name":"a","extra":1}],"nextCursor":"c"}))
                .unwrap()
        );
        assert_eq!(p.params(), json!({"cursor":"c"}));
        assert!(
            !p.add(&json!({"tools":[{"name":"b"}],"nextCursor":"c"}))
                .unwrap()
        );
        let tools = p.finish();
        assert_eq!(tools[0], json!({"name":"a"}));
        assert_eq!(tool_names(&tools), ["a", "b"]);
        assert!(ToolPages::default().add(&json!({})).is_err());
        assert!(
            check_initialize(&json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}))
                .is_ok()
        );
        assert!(
            check_initialize(&json!({"protocolVersion":"1999","capabilities":{"tools":{}}}))
                .is_err()
        );
        assert!(
            check_initialize(&json!({"protocolVersion":"2025-06-18","capabilities":{}})).is_err()
        );
    }
}
