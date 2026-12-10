//! JSON-RPC 2.0 MCP server for `owo mcp --service pixel` (`owo_pixel_*`).
//!
//! Enforces strict 1:1 parity with [`crate::parity::PARITY_TOOLS`], fail-closed
//! `services.pixel` policy (`crate::policy::McpPolicy`), anti-spoofing (MCP callers can
//! never claim `actor = "human"`), and Pillar 5 `prompt-user` Micro-Approval Cards.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::cli::{invoke_daemon_command, validate_arguments_against_schema};
use crate::control::DAEMON_VERSION;
use crate::ctl::{MAX_FRAME_BYTES, MAX_JSON_DEPTH, check_json_depth};
use crate::error::DaemonError;
use crate::parity::{PARITY_TOOLS, ToolTier, find_by_mcp_name};
use crate::policy::{McpPolicy, PolicyDecision};

/// MCP protocol version advertised during `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// JSON-RPC 2.0 MCP router forwarding authorized `owo_pixel_*` calls to `owo-pixeld`.
#[derive(Debug, Clone)]
pub struct McpServer {
    socket_path: PathBuf,
    policy: McpPolicy,
    profile: Option<String>,
}

impl McpServer {
    /// Create a new MCP server bound to `socket_path` and fail-closed `policy`.
    #[must_use]
    pub fn new(socket_path: PathBuf, policy: McpPolicy, profile: Option<String>) -> Self {
        Self {
            socket_path,
            policy,
            profile,
        }
    }

    /// Process a single JSON-RPC 2.0 request line, returning an optional serialized response.
    /// Notifications (`id` absent) return `None`.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let resp = self.handle_raw_bytes(trimmed.as_bytes())?;
        let id = resp.get("id").cloned().unwrap_or(Value::Null);
        Some(serialize_jsonrpc_value(id, &resp))
    }

    /// Process a raw JSON-RPC 2.0 payload with strict size (`256 KiB`) and depth (`64`) bounds.
    pub fn handle_raw_bytes(&self, raw: &[u8]) -> Option<Value> {
        if raw.len() > MAX_FRAME_BYTES {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                "FRAME_TOO_LARGE",
                format!("payload size {} exceeds max {MAX_FRAME_BYTES}", raw.len()),
            ));
        }
        if let Err(err) = check_json_depth(raw, MAX_JSON_DEPTH) {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                err.code(),
                err.to_string(),
            ));
        }
        let parsed: Value = match serde_json::from_slice(raw) {
            Ok(v) => v,
            Err(err) => {
                return Some(jsonrpc_error(
                    Value::Null,
                    -32700,
                    "PARSE_ERROR",
                    format!("malformed JSON-RPC payload: {err}"),
                ));
            }
        };
        self.handle_value(parsed)
    }

    /// Dispatch a parsed JSON-RPC 2.0 request [`Value`].
    pub fn handle_value(&self, value: Value) -> Option<Value> {
        let Some(obj) = value.as_object() else {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                "INVALID_REQUEST",
                "JSON-RPC request must be an object".into(),
            ));
        };
        let id = obj.get("id").cloned();
        if let Some(ref req_id) = id
            && !matches!(req_id, Value::String(_) | Value::Number(_) | Value::Null)
        {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                "INVALID_REQUEST",
                "JSON-RPC id must be string, number, or null".into(),
            ));
        }
        let jsonrpc = obj.get("jsonrpc").and_then(Value::as_str);
        if jsonrpc != Some("2.0") {
            return Some(jsonrpc_error(
                id.unwrap_or(Value::Null),
                -32600,
                "INVALID_REQUEST",
                "jsonrpc must be '2.0'".into(),
            ));
        }
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return Some(jsonrpc_error(
                id.unwrap_or(Value::Null),
                -32600,
                "INVALID_REQUEST",
                "missing JSON-RPC method".into(),
            ));
        };

        // Notifications (no `id`) receive no response per JSON-RPC 2.0.
        let req_id = id?;
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        match method {
            "initialize" => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "serverInfo": {
                        "name": "owo-pixel",
                        "version": DAEMON_VERSION,
                    },
                    "capabilities": {
                        "tools": {}
                    }
                }
            })),
            "ping" => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            })),
            "tools/list" => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "tools": self.list_permitted_tools()
                }
            })),
            "tools/call" => Some(self.handle_tool_call(req_id, &params)),
            other => Some(jsonrpc_error(
                req_id,
                -32601,
                "METHOD_NOT_FOUND",
                format!("unknown MCP method '{other}'"),
            )),
        }
    }

    /// Return MCP tool descriptors for every tool permitted by the active policy/profile.
    #[must_use]
    pub fn list_permitted_tools(&self) -> Vec<Value> {
        PARITY_TOOLS
            .iter()
            .filter(|spec| {
                !matches!(
                    self.policy
                        .evaluate_tool(spec.mcp_tool, self.profile.as_deref()),
                    PolicyDecision::Deny { .. }
                )
            })
            .map(|spec| {
                json!({
                    "name": spec.mcp_tool,
                    "description": spec.description,
                    "inputSchema": Value::Object(spec.input_schema()),
                })
            })
            .collect()
    }

    fn handle_tool_call(&self, id: Value, params: &Value) -> Value {
        let Some(params_obj) = params.as_object() else {
            return mcp_tool_error(
                id,
                "INVALID_PARAMS",
                "tools/call params must be an object",
                None,
            );
        };
        let Some(tool_name) = params_obj.get("name").and_then(Value::as_str) else {
            return mcp_tool_error(
                id,
                "INVALID_PARAMS",
                "tools/call requires string 'name'",
                None,
            );
        };

        let mut args = match params_obj.get("arguments") {
            None => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                return mcp_tool_error(
                    id,
                    "INVALID_PARAMS",
                    "tools/call 'arguments' must be a JSON object",
                    None,
                );
            }
        };

        // Fail-closed policy evaluation FIRST (rejects unknown tools, off, read-only writes, denylists).
        let decision = self
            .policy
            .evaluate_tool(tool_name, self.profile.as_deref());
        let Some(spec) = find_by_mcp_name(tool_name) else {
            return mcp_tool_error(
                id,
                "UNKNOWN_TOOL",
                &format!("unknown MCP tool '{tool_name}' rejected fail-closed"),
                None,
            );
        };

        if let PolicyDecision::Deny { code, reason } = decision {
            return mcp_tool_error(id, code, &reason, None);
        }

        // Anti-spoofing invariant: MCP callers can NEVER impersonate `actor = "human"`.
        match args.get("actor") {
            None => {
                if spec.tier != ToolTier::ReadOnly {
                    args.insert("actor".into(), Value::String("agent:mcp".into()));
                }
            }
            Some(Value::String(raw)) => {
                if raw == "human" || raw.eq_ignore_ascii_case("human") {
                    return mcp_tool_error(
                        id,
                        "POLICY_DENIED",
                        "MCP callers cannot impersonate actor 'human'",
                        None,
                    );
                }
            }
            Some(_) => {
                return mcp_tool_error(
                    id,
                    "INVALID_PARAMS",
                    "actor must be a string ('agent:<id>')",
                    None,
                );
            }
        }

        if let Err(err) = validate_arguments_against_schema(spec, &args) {
            return mcp_tool_error(id, err.code(), &err.to_string(), None);
        }

        // Whenever policy requires approval (under `mode = "prompt-user"` or opt-in
        // `allow_unapproved_* = false`), route through `pixel.approved_invoke` so the daemon
        // stages/verifies a Pillar 5 Micro-Approval Card even if the daemon itself started default-open.
        let dispatch_res = if matches!(decision, PolicyDecision::RequireApproval { .. })
            && matches!(spec.tier, ToolTier::WorkspaceWrite | ToolTier::PromptUser)
        {
            let mut wrapper = Map::new();
            wrapper.insert("command".into(), Value::String(spec.ctl_command.to_owned()));
            wrapper.insert("action".into(), Value::String(spec.id.to_owned()));
            wrapper.insert("arguments".into(), Value::Object(args));
            self.invoke_daemon("pixel.approved_invoke", wrapper)
        } else {
            self.invoke_daemon(spec.ctl_command, args)
        };

        // Forward to live `owo-pixeld` over `0600` `AF_UNIX` `control.sock`.
        match dispatch_res {
            Ok(output) => {
                let text = serde_json::to_string(&output).unwrap_or_else(|_| "{}".to_owned());
                let mut content = vec![json!({ "type": "text", "text": text })];
                if spec.id == "render_preview"
                    && let Some(b64) = output.get("png_base64").and_then(Value::as_str)
                {
                    content.push(json!({
                        "type": "image",
                        "data": b64,
                        "mimeType": "image/png",
                    }));
                }
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": content,
                        "structuredContent": output,
                        "isError": false,
                    }
                })
            }
            Err(DaemonError::Remote(err_obj)) => {
                let code_str = serde_json::to_value(err_obj.code)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "REMOTE_ERROR".to_owned());
                let extra = json!({
                    "approval_id": err_obj.approval_id,
                    "data": err_obj.data,
                });
                mcp_tool_error(id, &code_str, &err_obj.message, Some(extra))
            }
            Err(err) => mcp_tool_error(id, err.code(), &err.to_string(), None),
        }
    }

    fn invoke_daemon(
        &self,
        command: &str,
        arguments: Map<String, Value>,
    ) -> Result<Value, DaemonError> {
        invoke_daemon_command(&self.socket_path, "owo-pixel-mcp", command, arguments)
    }

    /// Run synchronous bounded line-delimited JSON-RPC 2.0 MCP loop over `reader` / `writer`.
    pub fn serve_io<R: BufRead, W: Write>(
        &self,
        mut reader: R,
        mut writer: W,
    ) -> Result<(), DaemonError> {
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let mut oversized = false;
            loop {
                let avail = reader.fill_buf()?;
                if avail.is_empty() {
                    break;
                }
                if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
                    if !oversized && buf.len() + pos <= MAX_FRAME_BYTES {
                        buf.extend_from_slice(&avail[..pos]);
                    } else {
                        oversized = true;
                    }
                    reader.consume(pos + 1);
                    break;
                }
                if !oversized && buf.len() + avail.len() <= MAX_FRAME_BYTES {
                    buf.extend_from_slice(avail);
                } else {
                    oversized = true;
                }
                let consumed = avail.len();
                reader.consume(consumed);
            }
            if buf.is_empty() && !oversized {
                break;
            }
            let resp = if oversized {
                Some(jsonrpc_error(
                    Value::Null,
                    -32600,
                    "FRAME_TOO_LARGE",
                    format!("line exceeds max {MAX_FRAME_BYTES} bytes"),
                ))
            } else {
                let trimmed = trim_ascii_whitespace(&buf);
                if trimmed.is_empty() {
                    None
                } else if std::str::from_utf8(trimmed).is_err() {
                    Some(jsonrpc_error(
                        Value::Null,
                        -32700,
                        "PARSE_ERROR",
                        "MCP payload is not valid UTF-8".into(),
                    ))
                } else {
                    self.handle_raw_bytes(trimmed)
                }
            };
            if let Some(val) = resp {
                let id = val.get("id").cloned().unwrap_or(Value::Null);
                let serialized = serialize_jsonrpc_value(id, &val);
                writer.write_all(serialized.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}

fn trim_ascii_whitespace(mut bytes: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = bytes.split_last() {
        if last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

/// Serialize a JSON-RPC 2.0 response, falling back to a structured `-32603` `INTERNAL_ERROR`
/// frame instead of silently dropping the response if serialization fails.
#[must_use]
pub fn serialize_jsonrpc_value<T: serde::Serialize>(id: Value, value: &T) -> String {
    match serde_json::to_string(value) {
        Ok(serialized) => serialized,
        Err(err) => {
            let fallback = jsonrpc_error(
                id,
                -32603,
                "INTERNAL_ERROR",
                format!("failed to serialize JSON-RPC response: {err}"),
            );
            serde_json::to_string(&fallback).unwrap_or_else(|_| {
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"failed to serialize JSON-RPC response","data":{"error_code":"INTERNAL_ERROR"}}}"#.to_owned()
            })
        }
    }
}

fn jsonrpc_error(id: Value, code: i32, error_code: &str, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
            "data": { "error_code": error_code }
        }
    })
}

fn mcp_tool_error(id: Value, code: &str, message: &str, extra: Option<Value>) -> Value {
    let mut err_obj = Map::new();
    err_obj.insert("code".into(), Value::String(code.to_owned()));
    err_obj.insert("message".into(), Value::String(message.to_owned()));
    if let Some(ex) = extra {
        err_obj.insert("details".into(), ex);
    }
    let payload = Value::Object(err_obj);
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| message.to_owned());
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{ "type": "text", "text": text }],
            "structuredContent": payload,
            "isError": true,
        }
    })
}
