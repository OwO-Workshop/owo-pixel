//! Canonical `owo-ctl` SemVer 2.0.0 wire framing, handshake negotiation, and
//! `AF_UNIX` client helpers backed by `.owo-spec/crates/owo-ctl`.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value};

pub use owo_ctl::{
    CAPABILITY_LIFECYCLE, ClientIdentity, CtlError, Envelope, ErrorCode, ErrorObject,
    EventLaggedParams, HANDSHAKE_TIMEOUT_MS, HelloParams, HelloResult, HelloSnapshot,
    LEGACY_V1_VERSION_STR, LIVENESS_TIMEOUT_MS, LifecycleCloseWindowsParams,
    LifecycleCloseWindowsResult, LifecycleQuitParams, LifecycleQuitResult, MAX_CONNECTIONS,
    MAX_FRAME_BYTES, MAX_JSON_DEPTH, MIN_PROTOCOL_VERSION, MIN_PROTOCOL_VERSION_STR,
    PING_INTERVAL_MS, PROTOCOL_NAME, PROTOCOL_VERSION, PROTOCOL_VERSION_STR, PeerRole,
    ProtocolCompat, ProtocolVersion, RESERVED_HEALTH_SLOTS, ServerConfig, ThemePreset,
    UnsupportedVersionData, UpdateDrainParams, UpdateDrainResult, UpdatePrepareParams,
    UpdatePrepareResult, WRITE_TIMEOUT_MS, is_valid_topic_pattern, negotiate, negotiate_hello,
};

use crate::error::DaemonError;
use crate::peer_auth::{VerifiedPeer, set_nosigpipe, verify_peer};

/// Validate a declared `u32 BE` frame length **before allocating** the payload buffer.
pub fn validate_frame_len(declared_len: u32, max_frame_bytes: usize) -> Result<usize, DaemonError> {
    Ok(owo_ctl::validate_frame_len(declared_len, max_frame_bytes)?)
}

/// Iterative `O(n)` JSON nesting-depth scanner rejecting payloads deeper than `max_depth`
/// before invoking `serde_json` (`SPEC.md` §3.1).
pub fn check_json_depth(bytes: &[u8], max_depth: usize) -> Result<(), DaemonError> {
    Ok(owo_ctl::check_json_depth(bytes, max_depth)?)
}

/// Read one `u32 BE` length-prefixed UTF-8 JSON [`Envelope`] fail-closed.
pub fn read_frame<R: Read>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> Result<Envelope, DaemonError> {
    Ok(owo_ctl::read_frame(reader, max_frame_bytes)?)
}

/// Write one `u32 BE` length-prefixed UTF-8 JSON [`Envelope`] fail-closed.
pub fn write_frame<W: Write>(
    writer: &mut W,
    env: &Envelope,
    max_frame_bytes: usize,
) -> Result<(), DaemonError> {
    Ok(owo_ctl::write_frame(writer, env, max_frame_bytes)?)
}

/// Validate raw `hello` request parameters and negotiate SemVer 2.0.0 fail-closed.
///
/// Rejects legacy integer `protocol_version: 1` with structured [`UnsupportedVersionData`],
/// rejects legacy `min_version` fields and malformed SemVer with [`CtlError::InvalidParams`],
/// and delegates range/major negotiation to canonical [`owo_ctl::negotiate_hello`].
pub fn negotiate_hello_params(
    params: Map<String, Value>,
    config: &ServerConfig,
    session_id: String,
    snapshot: HelloSnapshot,
) -> Result<HelloResult, CtlError> {
    if let Some(Value::Number(num)) = params.get("protocol_version") {
        let is_legacy_v1 = num.as_u64() == Some(1)
            && !params.contains_key("min_protocol_version")
            && params.get("protocol").and_then(Value::as_str) == Some(PROTOCOL_NAME)
            && params.get("min_version").and_then(Value::as_u64) == Some(1);
        if is_legacy_v1 {
            return Err(CtlError::UnsupportedVersion(UnsupportedVersionData::new(
                config.protocol_version.to_string(),
                config.min_protocol_version.to_string(),
                LEGACY_V1_VERSION_STR,
            )));
        }
        return Err(CtlError::InvalidParams(
            "protocol_version must be a SemVer MAJOR.MINOR.PATCH string".into(),
        ));
    }

    if params.contains_key("min_version") {
        return Err(CtlError::InvalidParams(
            "legacy 'min_version' is forbidden in SemVer 2.0.0 hello; use 'min_protocol_version'"
                .into(),
        ));
    }

    let hello: HelloParams = serde_json::from_value(Value::Object(params))
        .map_err(|err| CtlError::InvalidParams(format!("invalid hello params: {err}")))?;

    negotiate_hello(config, &hello, session_id, snapshot)
}

/// Synchronous `owo-ctl` SemVer 2.0.0 client (odd request IDs `1, 3, 5, ...`).
pub struct CtlClient {
    stream: UnixStream,
    _peer: VerifiedPeer,
    next_id: u64,
    max_frame_bytes: usize,
    handshaken: bool,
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
            handshaken: false,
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

    /// Perform mandatory frame #1 `hello` handshake and validate the server's negotiated SemVer.
    pub fn handshake(&mut self, hello: &HelloParams) -> Result<HelloResult, DaemonError> {
        hello.validate()?;
        let Value::Object(params) = serde_json::to_value(hello)
            .map_err(|err| DaemonError::InvalidParams(format!("encode hello: {err}")))?
        else {
            return Err(DaemonError::InvalidParams("hello not object".into()));
        };
        let res_map = self.call_raw("hello", params)?;
        let res: HelloResult = serde_json::from_value(Value::Object(res_map))
            .map_err(|err| DaemonError::InvalidFrame(format!("decode hello result: {err}")))?;
        res.validate()?;
        if res.negotiated_protocol_version.major != hello.protocol_version.major
            || res.negotiated_protocol_version < hello.min_protocol_version
            || res.negotiated_protocol_version > hello.protocol_version
        {
            return Err(CtlError::UnsupportedVersion(UnsupportedVersionData::new(
                res.server_protocol_version.to_string(),
                res.server_min_protocol_version.to_string(),
                hello.protocol_version.to_string(),
            ))
            .into());
        }
        self.max_frame_bytes =
            (res.max_frame_bytes.min(hello.max_frame_bytes) as usize).min(MAX_FRAME_BYTES);
        self.handshaken = true;
        Ok(res)
    }

    /// Send a `req` and wait for its correlated `res` (returning any remote error as `DaemonError`).
    pub fn call(
        &mut self,
        method: &str,
        params: Map<String, Value>,
    ) -> Result<Map<String, Value>, DaemonError> {
        if !self.handshaken {
            return Err(CtlError::HandshakeRequired.into());
        }
        self.call_raw(method, params)
    }

    fn call_raw(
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
                    return Err(DaemonError::InvalidFrame(format!(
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
