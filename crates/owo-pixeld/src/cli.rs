//! CLI argument parser and `owo-ctl` SemVer 2.0.0 client dispatcher for `bin/owo pixel <subcommand>`
//! (`owo-pixeld cli <subcommand> ...`) maintaining strict 1:1 parity with `owo_pixel_*` MCP tools.

use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::error::DaemonError;
use crate::parity::{ParityToolSpec, ToolTier, find_by_cli_subcommand};
use crate::paths::{default_control_socket_path, reject_traversal_or_control};

/// Parsed CLI invocation ready to dispatch over `owo-ctl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliInvocation {
    pub socket_path: Option<PathBuf>,
    pub ctl_command: String,
    pub arguments: Map<String, Value>,
    pub parity_id: Option<&'static str>,
}

/// Parse `owo pixel <subcommand> [flags...]` arguments into a canonical [`CliInvocation`].
pub fn parse_cli_invocation(args: &[String]) -> Result<CliInvocation, DaemonError> {
    let mut socket_path: Option<PathBuf> = None;
    let mut actor_override: Option<String> = None;
    let mut subcommand: Option<String> = None;
    let mut rest: Vec<String> = Vec::new();

    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if subcommand.is_none() {
            match arg.as_str() {
                "--socket" => {
                    let val = args.get(i + 1).ok_or_else(|| {
                        DaemonError::InvalidParams("--socket requires a path".into())
                    })?;
                    let p = PathBuf::from(val);
                    reject_traversal_or_control(&p)?;
                    socket_path = Some(p);
                    i += 2;
                    continue;
                }
                "--actor" => {
                    let val = args.get(i + 1).ok_or_else(|| {
                        DaemonError::InvalidParams("--actor requires a value".into())
                    })?;
                    actor_override = Some(val.clone());
                    i += 2;
                    continue;
                }
                s if s.starts_with('-') => {
                    return Err(DaemonError::InvalidParams(format!(
                        "unexpected flag '{s}' before subcommand"
                    )));
                }
                s => {
                    subcommand = Some(s.to_owned());
                    i += 1;
                    continue;
                }
            }
        } else {
            rest.push(arg.clone());
            i += 1;
        }
    }

    let Some(sub) = subcommand else {
        return Err(DaemonError::InvalidParams(
            "missing pixel subcommand (try: inspect, doc-list, read-region, list-presets, render-preview, layer-list, palette-get, history-list, lock-status, approval-list, new, open, save, resize, close, set-wrap, draw, draw-tool, cel-op, transform-cel, selection-op, layer-op, timeline-op, palette-op, procgen, undo-redo, export, baseline-overwrite, export-outside-workspace, config-write)".into(),
        ));
    };

    let (ctl_command, parity_spec): (String, Option<&'static ParityToolSpec>) = if let Some(spec) =
        find_by_cli_subcommand(&sub)
    {
        (spec.ctl_command.to_owned(), Some(spec))
    } else {
        match sub.as_str() {
            "approval-confirm" | "approval_confirm" => ("pixel.approval_confirm".to_owned(), None),
            "approval-deny" | "approval_deny" => ("pixel.approval_deny".to_owned(), None),
            "lock-engage" | "lock_engage" => ("pixel.lock_engage".to_owned(), None),
            "lock-release" | "lock_release" => ("pixel.lock_release".to_owned(), None),
            other => {
                return Err(DaemonError::MethodNotFound(format!(
                    "unknown pixel CLI subcommand '{other}'"
                )));
            }
        }
    };

    let mut arguments = parse_subcommand_flags(&rest, &mut socket_path, &mut actor_override)?;
    if let Some(actor) = actor_override
        && parity_spec.is_none_or(|spec| spec.tier != ToolTier::ReadOnly)
    {
        arguments.insert("actor".into(), Value::String(actor));
    }

    if let Some(spec) = parity_spec {
        validate_arguments_against_schema(spec, &arguments)?;
    }

    Ok(CliInvocation {
        socket_path,
        ctl_command,
        arguments,
        parity_id: parity_spec.map(|s| s.id),
    })
}

fn parse_subcommand_flags(
    flags: &[String],
    socket_path: &mut Option<PathBuf>,
    actor_override: &mut Option<String>,
) -> Result<Map<String, Value>, DaemonError> {
    let mut map = Map::new();
    let mut i = 0usize;

    while i < flags.len() {
        let flag = flags[i].as_str();
        let next_val = |idx: usize, name: &str| -> Result<&str, DaemonError> {
            flags
                .get(idx + 1)
                .map(String::as_str)
                .ok_or_else(|| DaemonError::InvalidParams(format!("{name} requires a value")))
        };

        match flag {
            "--socket" => {
                let val = next_val(i, flag)?;
                let p = PathBuf::from(val);
                reject_traversal_or_control(&p)?;
                *socket_path = Some(p);
                i += 2;
            }
            "--actor" => {
                let val = next_val(i, flag)?;
                *actor_override = Some(val.to_owned());
                i += 2;
            }
            "--args-json" => {
                let raw = next_val(i, flag)?;
                let parsed = parse_bounded_json_flag("--args-json", raw)?;
                let Value::Object(obj) = parsed else {
                    return Err(DaemonError::InvalidParams(
                        "--args-json must be a JSON object".into(),
                    ));
                };
                for (k, v) in obj {
                    map.insert(k, v);
                }
                i += 2;
            }
            "--doc-id" | "--color-mode" | "--op" | "--name" | "--preset" | "--path"
            | "--format" | "--label" | "--config-toml" | "--approval-token" | "--approval-id"
            | "--reason" | "--id" | "--tag" | "--direction" | "--dither" | "--mirror-mode"
            | "--dither-mode" | "--mode" | "--blend-mode" | "--kind" | "--axis" | "--rotation"
            | "--shape-mode" => {
                let val = next_val(i, flag)?;
                let key = flag.trim_start_matches("--").replace('-', "_");
                map.insert(key, Value::String(val.to_owned()));
                i += 2;
            }
            "--x" | "--y" | "--x0" | "--y0" | "--x1" | "--y1" | "--dx" | "--dy" => {
                let raw = next_val(i, flag)?;
                let n: i64 = raw.parse().map_err(|_| {
                    DaemonError::InvalidParams(format!("{flag} must be an integer"))
                })?;
                let key = flag.trim_start_matches("--").replace('-', "_");
                map.insert(key, Value::from(n));
                i += 2;
            }
            "--width"
            | "--height"
            | "--w"
            | "--h"
            | "--layer-id"
            | "--frame-id"
            | "--src-frame-id"
            | "--dst-frame-id"
            | "--frame-index"
            | "--index"
            | "--from-index"
            | "--to-index"
            | "--index-a"
            | "--index-b"
            | "--batch-id"
            | "--duration-ms"
            | "--opacity"
            | "--seed"
            | "--fps"
            | "--from-frame"
            | "--to-frame"
            | "--clut-bits"
            | "--tolerance"
            | "--connectivity"
            | "--dither-density"
            | "--secondary-index"
            | "--parent-id"
            | "--max-opaque-colors"
            | "--poses"
            | "--frames-per-pose" => {
                let raw = next_val(i, flag)?;
                let n: u64 = raw.parse().map_err(|_| {
                    DaemonError::InvalidParams(format!("{flag} must be a non-negative integer"))
                })?;
                let key = flag.trim_start_matches("--").replace('-', "_");
                map.insert(key, Value::from(n));
                i += 2;
            }
            "--visible" | "--locked" | "--loop" | "--gif-preview" | "--wrap" | "--tile-wrap"
            | "--contiguous" | "--emit-clut-json" | "--preserve-pixels" | "--wrap-x"
            | "--wrap-y" | "--pixel-perfect" | "--remap-pixels" => {
                let raw = next_val(i, flag)?;
                let b: bool = raw.parse().map_err(|_| {
                    DaemonError::InvalidParams(format!("{flag} must be 'true' or 'false'"))
                })?;
                let key = flag.trim_start_matches("--").replace('-', "_");
                map.insert(key, Value::Bool(b));
                i += 2;
            }
            "--rgba" | "--secondary-rgba" => {
                let raw = next_val(i, flag)?;
                let rgba = parse_rgba_csv(raw)?;
                let key = flag.trim_start_matches("--").replace('-', "_");
                map.insert(
                    key,
                    Value::Array(rgba.into_iter().map(Value::from).collect()),
                );
                i += 2;
            }
            "--edits-json" | "--vertices-json" | "--points-json" | "--palette-json"
            | "--entries-json" | "--mapping-json" | "--pixels-json" => {
                let raw = next_val(i, flag)?;
                let parsed = parse_bounded_json_flag(flag, raw)?;
                if !parsed.is_array() {
                    return Err(DaemonError::InvalidParams(format!(
                        "{flag} must be a JSON array"
                    )));
                }
                let key = flag
                    .trim_start_matches("--")
                    .trim_end_matches("-json")
                    .replace('-', "_");
                map.insert(key, parsed);
                i += 2;
            }
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unknown CLI flag '{other}'"
                )));
            }
        }
    }
    Ok(map)
}

fn parse_bounded_json_flag(flag: &str, raw: &str) -> Result<Value, DaemonError> {
    const MAX_JSON_BYTES: usize = 262_144;
    if raw.len() > MAX_JSON_BYTES {
        return Err(DaemonError::FrameTooLarge {
            limit: MAX_JSON_BYTES,
            actual: raw.len(),
        });
    }
    #[cfg(unix)]
    crate::ctl::check_json_depth(raw.as_bytes(), crate::ctl::MAX_JSON_DEPTH)?;
    serde_json::from_str(raw).map_err(|err| DaemonError::InvalidParams(format!("{flag}: {err}")))
}

fn parse_rgba_csv(raw: &str) -> Result<[u8; 4], DaemonError> {
    let parts: Vec<&str> = raw.split(',').collect();
    if parts.len() != 4 {
        return Err(DaemonError::InvalidParams(
            "--rgba must be 'r,g,b,a' (4 comma-separated 0..=255 integers)".into(),
        ));
    }
    let mut out = [0u8; 4];
    for (idx, part) in parts.iter().enumerate() {
        out[idx] = part.trim().parse::<u8>().map_err(|_| {
            DaemonError::InvalidParams(format!("invalid --rgba component '{part}'"))
        })?;
    }
    Ok(out)
}

/// Validate `arguments` against the shared JSON Schema for `spec` (unknown keys & required fields).
pub fn validate_arguments_against_schema(
    spec: &ParityToolSpec,
    arguments: &Map<String, Value>,
) -> Result<(), DaemonError> {
    let schema = spec.input_schema();
    if let Some(Value::Object(props)) = schema.get("properties") {
        for key in arguments.keys() {
            if !props.contains_key(key) {
                return Err(DaemonError::InvalidParams(format!(
                    "unknown argument '{key}' for tool '{}'",
                    spec.id
                )));
            }
        }
    }
    if let Some(Value::Array(req)) = schema.get("required") {
        for item in req {
            if let Some(key) = item.as_str()
                && !arguments.contains_key(key)
            {
                return Err(DaemonError::InvalidParams(format!(
                    "missing required argument '{key}' for tool '{}'",
                    spec.id
                )));
            }
        }
    }
    Ok(())
}

/// Invoke a `pixel.<action>` command over a `0600` `AF_UNIX` `control.sock`.
#[cfg(unix)]
pub fn invoke_daemon_command(
    socket_path: &std::path::Path,
    instance_id: &str,
    command: &str,
    arguments: Map<String, Value>,
) -> Result<Value, DaemonError> {
    use std::time::Duration;

    use crate::control::DAEMON_VERSION;
    use crate::ctl::{
        ClientIdentity, CtlClient, HANDSHAKE_TIMEOUT_MS, HelloParams, MAX_FRAME_BYTES,
        MIN_PROTOCOL_VERSION, PROTOCOL_NAME, PROTOCOL_VERSION, PeerRole,
    };

    let mut client = CtlClient::connect(socket_path, Duration::from_millis(HANDSHAKE_TIMEOUT_MS))?;
    let hello = HelloParams {
        protocol: PROTOCOL_NAME.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        min_protocol_version: MIN_PROTOCOL_VERSION,
        spec_version: None,
        role: PeerRole::Client,
        client: ClientIdentity {
            service_id: Some("pixel".to_owned()),
            version: DAEMON_VERSION.to_owned(),
            pid: std::process::id(),
            instance_id: instance_id.to_owned(),
        },
        max_frame_bytes: MAX_FRAME_BYTES as u32,
        capabilities: vec!["commands".to_owned()],
    };
    let _ = client.handshake(&hello)?;

    let mut params = Map::new();
    params.insert("command".into(), Value::String(command.to_owned()));
    params.insert("arguments".into(), Value::Object(arguments));

    let mut res = client.call("command.invoke", params)?;
    Ok(res.remove("output").unwrap_or(Value::Object(res)))
}

/// Execute a parsed [`CliInvocation`] against a live `owo-pixeld` `control.sock`.
#[cfg(unix)]
pub fn execute_cli(inv: &CliInvocation) -> Result<Value, DaemonError> {
    let sock = match &inv.socket_path {
        Some(p) => p.clone(),
        None => default_control_socket_path()?,
    };
    invoke_daemon_command(
        &sock,
        "owo-pixel-cli",
        &inv.ctl_command,
        inv.arguments.clone(),
    )
}
