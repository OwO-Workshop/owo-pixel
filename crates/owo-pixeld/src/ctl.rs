//! Normative `owo-ctl/v1` wire framing (`u32 BE` length-prefixed UTF-8 JSON),
//! envelope codec, JSON nesting-depth guard, and client/server session helpers.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::DaemonError;
use crate::peer_auth::{VerifiedPeer, set_nosigpipe, verify_peer};

/// Canonical protocol identifier negotiated during `hello`.
pub const PROTOCOL_NAME: &str = "owo-ctl";
/// Current `owo-ctl` wire protocol major version.
pub const PROTOCOL_VERSION: u32 = 1;
/// Maximum control-plane frame payload size in bytes (`256 KiB`, `SPEC.md` §3.1).
pub const MAX_FRAME_BYTES: usize = 262_144;
/// Maximum JSON nesting depth enforced before invoking `serde_json` (`SPEC.md` §3.1).
pub const MAX_JSON_DEPTH: usize = 64;
/// Mandatory frame #1 `hello` handshake deadline (`2 s`, `SPEC.md` §8).
pub const HANDSHAKE_TIMEOUT_MS: u64 = 2_000;
/// Per-frame write deadline (`2 s`, `SPEC.md` §8).
pub const WRITE_TIMEOUT_MS: u64 = 2_000;
/// Default keepalive ping interval (`15 s`, `SPEC.md` §8).
pub const PING_INTERVAL_MS: u64 = 15_000;
/// Default liveness timeout (`45 s`, `SPEC.md` §8).
pub const LIVENESS_TIMEOUT_MS: u64 = 45_000;
/// Maximum concurrent connections (`64` + `4` reserved health slots, `SPEC.md` §8).
pub const MAX_CONNECTIONS: usize = 64;
/// Reserved health-probe overflow slots (`SPEC.md` §8).
pub const RESERVED_HEALTH_SLOTS: usize = 4;

/// Normative `owo-ctl/v1` error codes (`schemas/error.schema.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    InvalidFrame,
    FrameTooLarge,
    JsonDepthExceeded,
    InvalidUtf8,
    HandshakeRequired,
    UnsupportedVersion,
    MethodNotFound,
    InvalidParams,
    Unauthorized,
    PtyAncestryDenied,
    PolicyDenied,
    ApprovalRequired,
    SecretRejected,
    RateLimited,
    TooManyInflight,
    SlowConsumer,
    Timeout,
    Unavailable,
    Conflict,
    InternalError,
}

/// Normative `owo-ctl/v1` error object (`schemas/error.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorObject {
    pub code: ErrorCode,
    pub message: String,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Map<String, Value>>,
}

impl ErrorObject {
    #[must_use]
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: false,
            approval_id: None,
            data: None,
        }
    }
}

/// 5-variant tagged `owo-ctl/v1` wire envelope (`schemas/envelope.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Envelope {
    Req {
        id: u64,
        method: String,
        params: Map<String, Value>,
    },
    ResOk {
        id: u64,
        result: Map<String, Value>,
    },
    ResErr {
        id: u64,
        error: ErrorObject,
    },
    Notify {
        method: String,
        seq: Option<u64>,
        ts_ms: Option<u64>,
        params: Map<String, Value>,
    },
    Ping {
        ts_ms: u64,
    },
    Pong {
        ts_ms: u64,
    },
}

impl Envelope {
    fn to_json_value(&self) -> Value {
        let mut obj = Map::new();
        match self {
            Self::Req { id, method, params } => {
                obj.insert("type".into(), Value::String("req".into()));
                obj.insert("id".into(), Value::from(*id));
                obj.insert("method".into(), Value::String(method.clone()));
                obj.insert("params".into(), Value::Object(params.clone()));
            }
            Self::ResOk { id, result } => {
                obj.insert("type".into(), Value::String("res".into()));
                obj.insert("id".into(), Value::from(*id));
                obj.insert("ok".into(), Value::Bool(true));
                obj.insert("result".into(), Value::Object(result.clone()));
            }
            Self::ResErr { id, error } => {
                obj.insert("type".into(), Value::String("res".into()));
                obj.insert("id".into(), Value::from(*id));
                obj.insert("ok".into(), Value::Bool(false));
                if let Ok(val) = serde_json::to_value(error) {
                    obj.insert("error".into(), val);
                }
            }
            Self::Notify {
                method,
                seq,
                ts_ms,
                params,
            } => {
                obj.insert("type".into(), Value::String("notify".into()));
                obj.insert("method".into(), Value::String(method.clone()));
                if let Some(s) = seq {
                    obj.insert("seq".into(), Value::from(*s));
                }
                if let Some(t) = ts_ms {
                    obj.insert("ts_ms".into(), Value::from(*t));
                }
                obj.insert("params".into(), Value::Object(params.clone()));
            }
            Self::Ping { ts_ms } => {
                obj.insert("type".into(), Value::String("ping".into()));
                obj.insert("ts_ms".into(), Value::from(*ts_ms));
            }
            Self::Pong { ts_ms } => {
                obj.insert("type".into(), Value::String("pong".into()));
                obj.insert("ts_ms".into(), Value::from(*ts_ms));
            }
        }
        Value::Object(obj)
    }

    fn from_json_value(value: Value) -> Result<Self, DaemonError> {
        let Value::Object(mut obj) = value else {
            return Err(DaemonError::InvalidParams(
                "wire frame must be a JSON object".into(),
            ));
        };
        let kind = obj
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| DaemonError::InvalidParams("missing envelope type".into()))?
            .to_owned();

        match kind.as_str() {
            "req" => {
                let id = obj
                    .get("id")
                    .and_then(Value::as_u64)
                    .filter(|&v| v >= 1)
                    .ok_or_else(|| DaemonError::InvalidParams("req.id must be >= 1".into()))?;
                let method = obj
                    .get("method")
                    .and_then(Value::as_str)
                    .ok_or_else(|| DaemonError::InvalidParams("req.method missing".into()))?
                    .to_owned();
                let params = match obj.remove("params") {
                    Some(Value::Object(m)) => m,
                    _ => {
                        return Err(DaemonError::InvalidParams(
                            "req.params must be object".into(),
                        ));
                    }
                };
                Ok(Self::Req { id, method, params })
            }
            "res" => {
                let id = obj
                    .get("id")
                    .and_then(Value::as_u64)
                    .filter(|&v| v >= 1)
                    .ok_or_else(|| DaemonError::InvalidParams("res.id must be >= 1".into()))?;
                let ok = obj
                    .get("ok")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| DaemonError::InvalidParams("res.ok missing".into()))?;
                if ok {
                    let result = match obj.remove("result") {
                        Some(Value::Object(m)) => m,
                        _ => {
                            return Err(DaemonError::InvalidParams(
                                "res.result must be object".into(),
                            ));
                        }
                    };
                    Ok(Self::ResOk { id, result })
                } else {
                    let err_val = obj
                        .remove("error")
                        .ok_or_else(|| DaemonError::InvalidParams("res.error missing".into()))?;
                    let error: ErrorObject = serde_json::from_value(err_val)
                        .map_err(|e| DaemonError::InvalidParams(format!("res.error: {e}")))?;
                    Ok(Self::ResErr { id, error })
                }
            }
            "notify" => {
                let method = obj
                    .get("method")
                    .and_then(Value::as_str)
                    .ok_or_else(|| DaemonError::InvalidParams("notify.method missing".into()))?
                    .to_owned();
                let seq = obj.get("seq").and_then(Value::as_u64);
                let ts_ms = obj.get("ts_ms").and_then(Value::as_u64);
                let params = match obj.remove("params") {
                    Some(Value::Object(m)) => m,
                    _ => {
                        return Err(DaemonError::InvalidParams(
                            "notify.params must be object".into(),
                        ));
                    }
                };
                Ok(Self::Notify {
                    method,
                    seq,
                    ts_ms,
                    params,
                })
            }
            "ping" => {
                let ts_ms = obj
                    .get("ts_ms")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| DaemonError::InvalidParams("ping.ts_ms missing".into()))?;
                Ok(Self::Ping { ts_ms })
            }
            "pong" => {
                let ts_ms = obj
                    .get("ts_ms")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| DaemonError::InvalidParams("pong.ts_ms missing".into()))?;
                Ok(Self::Pong { ts_ms })
            }
            other => Err(DaemonError::InvalidParams(format!(
                "unknown envelope type '{other}'"
            ))),
        }
    }
}

/// Validate a declared `u32 BE` frame length **before allocating** the payload buffer.
pub fn validate_frame_len(declared_len: u32, max_frame_bytes: usize) -> Result<usize, DaemonError> {
    let len = declared_len as usize;
    if len == 0 {
        return Err(DaemonError::InvalidFrame(
            "zero-length frame rejected".into(),
        ));
    }
    if len > max_frame_bytes {
        return Err(DaemonError::FrameTooLarge {
            limit: max_frame_bytes,
            actual: len,
        });
    }
    Ok(len)
}

/// Iterative `O(n)` JSON nesting-depth scanner rejecting payloads deeper than `max_depth`
/// before invoking `serde_json` (`SPEC.md` §3.1).
pub fn check_json_depth(bytes: &[u8], max_depth: usize) -> Result<(), DaemonError> {
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;

    for &b in bytes {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > max_depth {
                    return Err(DaemonError::JsonDepthExceeded { max_depth });
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Read one `u32 BE` length-prefixed UTF-8 JSON [`Envelope`] fail-closed.
pub fn read_frame<R: Read>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> Result<Envelope, DaemonError> {
    let mut hdr = [0u8; 4];
    reader.read_exact(&mut hdr)?;
    let declared = u32::from_be_bytes(hdr);
    let len = validate_frame_len(declared, max_frame_bytes)?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let text = std::str::from_utf8(&buf).map_err(|_| DaemonError::InvalidUtf8)?;
    check_json_depth(text.as_bytes(), MAX_JSON_DEPTH)?;
    let val: Value = serde_json::from_str(text)
        .map_err(|err| DaemonError::InvalidFrame(format!("invalid JSON frame: {err}")))?;
    Envelope::from_json_value(val)
}

/// Write one `u32 BE` length-prefixed UTF-8 JSON [`Envelope`] fail-closed.
pub fn write_frame<W: Write>(
    writer: &mut W,
    env: &Envelope,
    max_frame_bytes: usize,
) -> Result<(), DaemonError> {
    let bytes = serde_json::to_vec(&env.to_json_value())
        .map_err(|err| DaemonError::InvalidParams(format!("encode frame: {err}")))?;
    if bytes.is_empty() || bytes.len() > max_frame_bytes {
        return Err(DaemonError::FrameTooLarge {
            limit: max_frame_bytes,
            actual: bytes.len(),
        });
    }
    let len_u32 = u32::try_from(bytes.len()).map_err(|_| DaemonError::FrameTooLarge {
        limit: max_frame_bytes,
        actual: bytes.len(),
    })?;
    writer.write_all(&len_u32.to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

/// Validate an open-world dot-delimited event topic pattern (`pixel.*` or `pixel.dirty_rect`,
/// `<= 64` chars, `2..=4` concrete segments or `<seg>.*` per `event.schema.json`).
#[must_use]
pub fn is_valid_topic_pattern(pat: &str) -> bool {
    if pat.is_empty() || pat.len() > 64 {
        return false;
    }
    let valid_seg = |seg: &str| {
        let b = seg.as_bytes();
        !b.is_empty()
            && b[0].is_ascii_lowercase()
            && b[1..]
                .iter()
                .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    };
    if let Some(prefix) = pat.strip_suffix(".*") {
        let segs: Vec<&str> = prefix.split('.').collect();
        return (1..=3).contains(&segs.len()) && segs.into_iter().all(valid_seg);
    }
    let segs: Vec<&str> = pat.split('.').collect();
    (2..=4).contains(&segs.len()) && segs.into_iter().all(valid_seg)
}

fn default_max_frame_bytes() -> u32 {
    MAX_FRAME_BYTES as u32
}

/// Authoritative snapshot returned inside `hello` responses (`hello.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloSnapshot {
    pub theme_preset: String,
    pub config_rev: u64,
}

/// Peer role declared in `hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerRole {
    Product,
    Client,
}

/// Client identity metadata in `hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_id: Option<String>,
    pub version: String,
    pub pid: u32,
    pub instance_id: String,
}

/// Normative `hello` request params (`schemas/hello.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HelloParams {
    pub protocol: String,
    pub protocol_version: u32,
    pub min_version: u32,
    pub role: PeerRole,
    pub client: ClientIdentity,
    #[serde(default = "default_max_frame_bytes")]
    pub max_frame_bytes: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// Normative `hello` response payload (`schemas/hello.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloResult {
    pub protocol: String,
    pub negotiated_version: u32,
    pub daemon_version: String,
    pub session_id: String,
    pub max_frame_bytes: u32,
    pub ping_interval_ms: u64,
    pub idle_timeout_ms: u64,
    pub capabilities: Vec<String>,
    pub snapshot: HelloSnapshot,
}

/// Synchronous `owo-ctl/v1` client (odd request IDs `1, 3, 5, ...`).
pub struct CtlClient {
    stream: UnixStream,
    _peer: VerifiedPeer,
    next_id: u64,
    max_frame_bytes: usize,
}

impl CtlClient {
    /// Connect to a `0600` `AF_UNIX` socket and verify peer credentials fail-closed.
    pub fn connect(path: &Path, timeout: Duration) -> Result<Self, DaemonError> {
        let stream = UnixStream::connect(path)?;
        let _ = set_nosigpipe(&stream);
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let peer = verify_peer(&stream)?;
        Ok(Self {
            stream,
            _peer: peer,
            next_id: 1,
            max_frame_bytes: MAX_FRAME_BYTES,
        })
    }

    /// Update read timeout on the underlying socket (e.g. for non-blocking poll loops).
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<(), DaemonError> {
        Ok(self.stream.set_read_timeout(timeout)?)
    }

    /// Send a raw [`Envelope`] on the connection (e.g. `Pong` or `ResOk` from product bridge).
    pub fn send_envelope(&mut self, env: &Envelope) -> Result<(), DaemonError> {
        write_frame(&mut self.stream, env, self.max_frame_bytes)
    }

    /// Perform mandatory frame #1 `hello` handshake.
    pub fn handshake(&mut self, hello: &HelloParams) -> Result<HelloResult, DaemonError> {
        let Value::Object(params) = serde_json::to_value(hello)
            .map_err(|err| DaemonError::InvalidParams(format!("encode hello: {err}")))?
        else {
            return Err(DaemonError::InvalidParams("hello not object".into()));
        };
        let res_map = self.call("hello", params)?;
        let res: HelloResult = serde_json::from_value(Value::Object(res_map))
            .map_err(|err| DaemonError::InvalidParams(format!("decode hello result: {err}")))?;
        self.max_frame_bytes = (res.max_frame_bytes as usize).min(MAX_FRAME_BYTES);
        Ok(res)
    }

    /// Send a `req` and wait for its correlated `res` (returning any remote error as `DaemonError`).
    pub fn call(
        &mut self,
        method: &str,
        params: Map<String, Value>,
    ) -> Result<Map<String, Value>, DaemonError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(2);
        write_frame(
            &mut self.stream,
            &Envelope::Req {
                id,
                method: method.to_owned(),
                params,
            },
            self.max_frame_bytes,
        )?;
        loop {
            match read_frame(&mut self.stream, self.max_frame_bytes)? {
                Envelope::ResOk { id: rid, result } if rid == id => return Ok(result),
                Envelope::ResErr { id: rid, error } if rid == id => {
                    return Err(DaemonError::Remote(error));
                }
                Envelope::Notify { .. } | Envelope::Pong { .. } => continue,
                Envelope::Ping { ts_ms } => {
                    write_frame(
                        &mut self.stream,
                        &Envelope::Pong { ts_ms },
                        self.max_frame_bytes,
                    )?;
                }
                other => {
                    return Err(DaemonError::InvalidParams(format!(
                        "unexpected envelope while waiting for res #{id}: {other:?}"
                    )));
                }
            }
        }
    }

    /// Send a one-way `notify` envelope.
    pub fn send_notify(
        &mut self,
        method: &str,
        seq: Option<u64>,
        ts_ms: Option<u64>,
        params: Map<String, Value>,
    ) -> Result<(), DaemonError> {
        write_frame(
            &mut self.stream,
            &Envelope::Notify {
                method: method.to_owned(),
                seq,
                ts_ms,
                params,
            },
            self.max_frame_bytes,
        )
    }

    /// Receive the next [`Envelope`] from the stream (e.g. subscribed `event.emit` notifications).
    pub fn recv_envelope(&mut self) -> Result<Envelope, DaemonError> {
        read_frame(&mut self.stream, self.max_frame_bytes)
    }
}
