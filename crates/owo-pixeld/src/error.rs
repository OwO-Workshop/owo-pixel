//! Fail-closed error types for `libexec/owo-pixeld`.

use std::fmt;

use owo_pixel_core::CoreError;
use owo_pixel_io::IoError;
use owo_pixel_procgen::ProcgenError;

/// Structured daemon error mapped onto `owo-ctl` SemVer 2.0.0 error objects.
#[derive(Debug)]
pub enum DaemonError {
    /// Agent write rejected while Instant Human Takeover Lock is held.
    HumanTakeoverActive { owner: String, engaged_at_ms: u64 },
    /// Agent attempted to engage, override, or release the Instant Human Takeover Lock.
    AgentLockReleaseDenied,
    /// Fail-closed MCP policy or Pillar 5 security gate denied the action.
    PolicyDenied {
        reason: &'static str,
        detail: String,
    },
    /// Privileged trust-boundary action staged a Pillar 5 Micro-Approval Card and requires human confirmation.
    ApprovalRequired {
        approval_id: String,
        action: String,
        card: Box<serde_json::Value>,
    },
    /// Workspace or socket path violated confinement or syntax invariants.
    PathRejected { reason: &'static str },
    /// Configuration violated `schemas/v1/pixel.schema.json` fail-closed invariants.
    ConfigInvalid(String),
    /// Requested document ID does not exist.
    DocumentNotFound(String),
    /// Configured capacity ceiling exceeded before allocation.
    LimitExceeded {
        kind: &'static str,
        limit: usize,
        requested: usize,
    },
    /// Malformed or missing RPC parameters.
    InvalidParams(String),
    /// Unknown RPC command or method.
    MethodNotFound(String),
    /// Payload exceeded the control-plane (`256 KiB`) or event (`4 KiB`) cap.
    FrameTooLarge { limit: usize, actual: usize },
    /// Malformed wire frame (`len == 0`, bad JSON, or invalid envelope structure).
    InvalidFrame(String),
    /// Wire frame payload is not valid UTF-8.
    InvalidUtf8,
    /// Wire frame JSON nesting depth exceeded `64`.
    JsonDepthExceeded { max_depth: usize },
    /// Remote `owo-ctl` error returned by a daemon/peer.
    #[cfg(unix)]
    Remote(crate::ctl::ErrorObject),
    /// Core document/command bus error.
    Core(CoreError),
    /// File codec or atomic write error.
    IoCodec(IoError),
    /// Procedural noise generator error.
    Procgen(ProcgenError),
    /// Raw OS I/O error.
    Io(std::io::Error),
}

impl DaemonError {
    /// Stable machine-readable error code for logs, CLI output, and `owo-ctl` responses.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::HumanTakeoverActive { .. } => "HUMAN_TAKEOVER_ACTIVE",
            Self::AgentLockReleaseDenied => "AGENT_LOCK_RELEASE_DENIED",
            Self::PolicyDenied { .. } => "POLICY_DENIED",
            Self::ApprovalRequired { .. } => "APPROVAL_REQUIRED",
            Self::PathRejected { .. } => "PATH_REJECTED",
            Self::ConfigInvalid(_) => "CONFIG_INVALID",
            Self::DocumentNotFound(_) => "DOCUMENT_NOT_FOUND",
            Self::LimitExceeded { .. } => "LIMIT_EXCEEDED",
            Self::InvalidParams(_) => "INVALID_PARAMS",
            Self::MethodNotFound(_) => "METHOD_NOT_FOUND",
            Self::FrameTooLarge { .. } => "FRAME_TOO_LARGE",
            Self::InvalidFrame(_) => "INVALID_FRAME",
            Self::InvalidUtf8 => "INVALID_UTF8",
            Self::JsonDepthExceeded { .. } => "JSON_DEPTH_EXCEEDED",
            #[cfg(unix)]
            Self::Remote(_) => "REMOTE_ERROR",
            Self::Core(_) => "CORE_ERROR",
            Self::IoCodec(_) => "IO_CODEC_ERROR",
            Self::Procgen(_) => "PROCGEN_ERROR",
            Self::Io(_) => "INTERNAL_ERROR",
        }
    }

    /// Map into a normative `owo-ctl` [`crate::ctl::ErrorObject`].
    #[cfg(unix)]
    #[must_use]
    pub fn to_error_object(&self) -> crate::ctl::ErrorObject {
        use crate::ctl::{ErrorCode, ErrorObject};
        use serde_json::{Map, Value};

        match self {
            Self::HumanTakeoverActive {
                owner,
                engaged_at_ms,
            } => {
                let mut data = Map::new();
                data.insert("reason".into(), Value::String("HumanTakeoverActive".into()));
                data.insert("owner".into(), Value::String(owner.clone()));
                data.insert("engaged_at_ms".into(), Value::from(*engaged_at_ms));
                ErrorObject {
                    code: ErrorCode::Conflict,
                    message: format!(
                        "HumanTakeoverActive: agent write rejected while human takeover lock is held by {owner}"
                    ),
                    retryable: true,
                    approval_id: None,
                    data: Some(data),
                }
            }
            Self::AgentLockReleaseDenied => {
                let mut data = Map::new();
                data.insert(
                    "reason".into(),
                    Value::String("allow_agent_release_false".into()),
                );
                ErrorObject {
                    code: ErrorCode::PolicyDenied,
                    message:
                        "agent callers cannot engage, override, or release the human takeover lock"
                            .into(),
                    retryable: false,
                    approval_id: None,
                    data: Some(data),
                }
            }
            Self::PolicyDenied { reason, detail } => {
                let mut data = Map::new();
                data.insert("reason".into(), Value::String((*reason).into()));
                ErrorObject {
                    code: ErrorCode::PolicyDenied,
                    message: detail.clone(),
                    retryable: false,
                    approval_id: None,
                    data: Some(data),
                }
            }
            Self::ApprovalRequired {
                approval_id,
                action,
                card,
            } => {
                let mut data = Map::new();
                data.insert("action".into(), Value::String(action.clone()));
                data.insert("card".into(), (**card).clone());
                ErrorObject {
                    code: ErrorCode::ApprovalRequired,
                    message: format!(
                        "Pillar 5 Micro-Approval Card '{approval_id}' staged for '{action}'; human confirmation required"
                    ),
                    retryable: true,
                    approval_id: Some(approval_id.clone()),
                    data: Some(data),
                }
            }
            Self::PathRejected { reason } => {
                let mut data = Map::new();
                data.insert("reason".into(), Value::String((*reason).into()));
                ErrorObject {
                    code: ErrorCode::InvalidParams,
                    message: format!("workspace path rejected: {reason}"),
                    retryable: false,
                    approval_id: None,
                    data: Some(data),
                }
            }
            Self::MethodNotFound(m) => {
                ErrorObject::new(ErrorCode::MethodNotFound, format!("unknown method: {m}"))
            }
            Self::FrameTooLarge { limit, actual } => ErrorObject::new(
                ErrorCode::FrameTooLarge,
                format!("frame size {actual} exceeds limit {limit}"),
            ),
            Self::InvalidFrame(msg) => ErrorObject::new(ErrorCode::InvalidFrame, msg.clone()),
            Self::InvalidUtf8 => {
                ErrorObject::new(ErrorCode::InvalidUtf8, "frame payload is not valid UTF-8")
            }
            Self::JsonDepthExceeded { max_depth } => ErrorObject::new(
                ErrorCode::JsonDepthExceeded,
                format!("JSON nesting depth exceeds max {max_depth}"),
            ),
            Self::Remote(obj) => obj.clone(),
            Self::ConfigInvalid(msg) | Self::DocumentNotFound(msg) | Self::InvalidParams(msg) => {
                ErrorObject::new(ErrorCode::InvalidParams, msg.clone())
            }
            Self::LimitExceeded {
                kind,
                limit,
                requested,
            } => ErrorObject::new(
                ErrorCode::InvalidParams,
                format!("limit exceeded for {kind}: requested {requested}, max {limit}"),
            ),
            Self::Core(err) => ErrorObject::new(ErrorCode::InvalidParams, format!("core: {err:?}")),
            Self::IoCodec(err) => {
                ErrorObject::new(ErrorCode::InvalidParams, format!("io codec: {err:?}"))
            }
            Self::Procgen(err) => {
                ErrorObject::new(ErrorCode::InvalidParams, format!("procgen: {err:?}"))
            }
            Self::Io(err) => ErrorObject::new(ErrorCode::InternalError, format!("io: {err}")),
        }
    }
}

impl fmt::Display for DaemonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HumanTakeoverActive {
                owner,
                engaged_at_ms,
            } => write!(
                f,
                "HumanTakeoverActive: held by {owner} since {engaged_at_ms}ms"
            ),
            Self::AgentLockReleaseDenied => {
                write!(
                    f,
                    "agent cannot engage, override, or release human takeover lock"
                )
            }
            Self::PolicyDenied { reason, detail } => {
                write!(f, "policy denied ({reason}): {detail}")
            }
            Self::ApprovalRequired {
                approval_id,
                action,
                ..
            } => write!(
                f,
                "approval required ({approval_id}) for privileged action '{action}'"
            ),
            Self::PathRejected { reason } => write!(f, "path rejected: {reason}"),
            Self::ConfigInvalid(msg) => write!(f, "invalid config: {msg}"),
            Self::DocumentNotFound(id) => write!(f, "document not found: {id}"),
            Self::LimitExceeded {
                kind,
                limit,
                requested,
            } => write!(f, "limit exceeded for {kind}: {requested} > {limit}"),
            Self::InvalidParams(msg) => write!(f, "invalid params: {msg}"),
            Self::MethodNotFound(m) => write!(f, "method not found: {m}"),
            Self::FrameTooLarge { limit, actual } => {
                write!(f, "frame too large: {actual} > {limit}")
            }
            Self::InvalidFrame(msg) => write!(f, "invalid frame: {msg}"),
            Self::InvalidUtf8 => write!(f, "frame payload is not valid UTF-8"),
            Self::JsonDepthExceeded { max_depth } => {
                write!(f, "JSON nesting depth exceeds max {max_depth}")
            }
            #[cfg(unix)]
            Self::Remote(obj) => write!(f, "remote error [{:?}]: {}", obj.code, obj.message),
            Self::Core(err) => write!(f, "core error: {err:?}"),
            Self::IoCodec(err) => write!(f, "io codec error: {err:?}"),
            Self::Procgen(err) => write!(f, "procgen error: {err:?}"),
            Self::Io(err) => write!(f, "io error: {err}"),
        }
    }
}

impl std::error::Error for DaemonError {}

impl From<CoreError> for DaemonError {
    fn from(value: CoreError) -> Self {
        Self::Core(value)
    }
}

impl From<IoError> for DaemonError {
    fn from(value: IoError) -> Self {
        match value {
            IoError::PathRejected { reason } => Self::PathRejected { reason },
            other => Self::IoCodec(other),
        }
    }
}

impl From<ProcgenError> for DaemonError {
    fn from(value: ProcgenError) -> Self {
        Self::Procgen(value)
    }
}

impl From<std::io::Error> for DaemonError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

#[cfg(unix)]
impl From<owo_ctl::CtlError> for DaemonError {
    fn from(value: owo_ctl::CtlError) -> Self {
        match value {
            owo_ctl::CtlError::InvalidFrame(msg) => Self::InvalidFrame(msg),
            owo_ctl::CtlError::FrameTooLarge { len, max } => Self::FrameTooLarge {
                limit: max,
                actual: len,
            },
            owo_ctl::CtlError::JsonDepthExceeded { max_depth } => {
                Self::JsonDepthExceeded { max_depth }
            }
            owo_ctl::CtlError::InvalidUtf8(_) => Self::InvalidUtf8,
            owo_ctl::CtlError::InvalidParams(msg) => Self::InvalidParams(msg),
            owo_ctl::CtlError::Remote(obj) => Self::Remote(obj),
            owo_ctl::CtlError::Io { source, .. } => Self::Io(source),
            owo_ctl::CtlError::Timeout(msg) => {
                Self::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, msg))
            }
            other => Self::Remote(other.to_error_object()),
        }
    }
}
