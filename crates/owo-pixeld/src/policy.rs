//! Start-Free Default `services.pixel` MCP policy parser and evaluator aligned with
//! `.owo-spec/schemas/v1/mcp-policy.schema.json`.
//!
//! Absent `mcp-policy.toml` defaults to `PolicyTier::Allow` with opt-in Pillar 5 Micro-Approval Cards;
//! any existing malformed, symlinked, oversized, or group/world-accessible `mcp-policy.toml`
//! immediately fails closed to `PolicyTier::Off` across all `owo_pixel_*` tools.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::parity::{ToolTier, find_by_mcp_name};

/// Maximum `mcp-policy.toml` size read from disk (`64 KiB`).
pub const MAX_POLICY_FILE_BYTES: usize = 65_536;

/// Capability tier (`schemas/v1/mcp-policy.schema.json#/$defs/serviceTier`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PolicyTier {
    #[serde(alias = "deny")]
    Off,
    ReadOnly,
    PromptUser,
    Allow,
}

/// Live opt-in Pillar 5 Micro-Approval Card requirements derived from `mcp-policy.toml`.
/// Under the Start-Free Default (`allow`), all fields default to `false` (zero prompts).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequirements {
    pub baseline_overwrite: bool,
    pub export_outside_workspace: bool,
    pub config_write: bool,
}

impl ApprovalRequirements {
    /// Strict opt-in preset requiring Pillar 5 Micro-Approval Cards for all privileged actions.
    #[must_use]
    pub const fn all_required() -> Self {
        Self {
            baseline_overwrite: true,
            export_outside_workspace: true,
            config_write: true,
        }
    }

    /// Return whether canonical action name requires a Pillar 5 Micro-Approval Card.
    #[must_use]
    pub fn required_for(&self, action: &str) -> bool {
        match action {
            "baseline_overwrite" => self.baseline_overwrite,
            "export_outside_workspace" => self.export_outside_workspace,
            "config_write" => self.config_write,
            _ => false,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_allow_tier() -> PolicyTier {
    PolicyTier::Allow
}

/// `services.pixel` policy section (`additionalProperties: false`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelServicePolicy {
    #[serde(default = "default_allow_tier")]
    pub mode: PolicyTier,
    #[serde(default = "default_true")]
    pub allow_unapproved_baseline_overwrite: bool,
    #[serde(default = "default_true")]
    pub allow_unapproved_outside_workspace_export: bool,
    #[serde(default = "default_true")]
    pub allow_unapproved_config_write: bool,
    #[serde(default)]
    pub allow_network_access: bool,
}

impl Default for PixelServicePolicy {
    fn default() -> Self {
        Self {
            mode: PolicyTier::Allow,
            allow_unapproved_baseline_overwrite: true,
            allow_unapproved_outside_workspace_export: true,
            allow_unapproved_config_write: true,
            allow_network_access: false,
        }
    }
}

/// Named MCP client profile (`profiles.<name>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfilePolicy {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub services: BTreeMap<String, PolicyTier>,
    #[serde(default)]
    pub tool_allowlist: Option<Vec<String>>,
    #[serde(default)]
    pub tool_denylist: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMcpPolicy {
    schema_version: u32,
    #[serde(default = "default_allow_tier")]
    default_action: PolicyTier,
    #[serde(default = "default_true")]
    fail_closed_on_invalid: bool,
    #[serde(default = "default_true")]
    immutable_via_mcp: bool,
    #[serde(default)]
    services: BTreeMap<String, toml::Value>,
    #[serde(default)]
    profiles: BTreeMap<String, ProfilePolicy>,
    #[serde(default)]
    audit: Option<toml::Value>,
}

/// Decision returned by [`McpPolicy::evaluate_tool`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    /// Tool may execute directly (subject to daemon Instant Human Takeover Lock).
    Allow,
    /// Tool MUST stage/verify a Pillar 5 human Micro-Approval Card before executing.
    RequireApproval { reason: &'static str },
    /// Tool is rejected fail-closed.
    Deny { code: &'static str, reason: String },
}

/// Validated fail-closed MCP policy for `services.pixel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPolicy {
    pub default_action: PolicyTier,
    pub pixel: Option<PixelServicePolicy>,
    pub profiles: BTreeMap<String, ProfilePolicy>,
    pub degraded_reason: Option<String>,
}

impl McpPolicy {
    /// Start-Free Default policy (`mode = "allow"`, `default_action = "allow"`, opt-in approvals off).
    #[must_use]
    pub fn default_open() -> Self {
        Self {
            default_action: PolicyTier::Allow,
            pixel: Some(PixelServicePolicy::default()),
            profiles: BTreeMap::new(),
            degraded_reason: None,
        }
    }

    /// Explicit read-only policy for `services.pixel` (`mode = "read-only"`, `default_action = "off"`).
    #[must_use]
    pub fn default_pixel_read_only() -> Self {
        Self {
            default_action: PolicyTier::Off,
            pixel: Some(PixelServicePolicy {
                mode: PolicyTier::ReadOnly,
                ..PixelServicePolicy::default()
            }),
            profiles: BTreeMap::new(),
            degraded_reason: None,
        }
    }

    /// Construct an explicit policy for `services.pixel` at `mode`.
    #[must_use]
    pub fn for_pixel_mode(mode: PolicyTier) -> Self {
        Self {
            default_action: PolicyTier::Off,
            pixel: Some(PixelServicePolicy {
                mode,
                ..PixelServicePolicy::default()
            }),
            profiles: BTreeMap::new(),
            degraded_reason: None,
        }
    }

    /// Fail-closed degraded policy (`off`) with diagnostic reason.
    #[must_use]
    pub fn fail_closed_off(reason: impl Into<String>) -> Self {
        Self {
            default_action: PolicyTier::Off,
            pixel: Some(PixelServicePolicy {
                mode: PolicyTier::Off,
                allow_unapproved_baseline_overwrite: false,
                allow_unapproved_outside_workspace_export: false,
                allow_unapproved_config_write: false,
                allow_network_access: false,
            }),
            profiles: BTreeMap::new(),
            degraded_reason: Some(reason.into()),
        }
    }

    /// Parse and strictly validate `mcp-policy.toml` text.
    /// Returns `Err(reason)` on any schema or `const` invariant violation.
    pub fn parse_toml_strict(raw: &str) -> Result<Self, String> {
        if raw.len() > MAX_POLICY_FILE_BYTES {
            return Err(format!(
                "policy file size {} exceeds max {MAX_POLICY_FILE_BYTES}",
                raw.len()
            ));
        }
        let parsed: RawMcpPolicy =
            toml::from_str(raw).map_err(|err| format!("toml parse error: {err}"))?;
        let _ = &parsed.audit;

        if parsed.schema_version != 1 {
            return Err(format!(
                "schema_version must be 1, got {}",
                parsed.schema_version
            ));
        }
        if !parsed.fail_closed_on_invalid {
            return Err("fail_closed_on_invalid must be true".into());
        }
        if !parsed.immutable_via_mcp {
            return Err("immutable_via_mcp must be true".into());
        }

        let pixel = match parsed.services.get("pixel") {
            Some(val) => {
                let svc: PixelServicePolicy = val
                    .clone()
                    .try_into()
                    .map_err(|err| format!("invalid services.pixel table: {err}"))?;
                if svc.allow_network_access {
                    return Err("services.pixel.allow_network_access must be false".into());
                }
                Some(svc)
            }
            None => None,
        };

        Ok(Self {
            default_action: parsed.default_action,
            pixel,
            profiles: parsed.profiles,
            degraded_reason: None,
        })
    }

    /// Parse `mcp-policy.toml` text, failing closed to `PolicyTier::Off` on any error.
    #[must_use]
    pub fn parse_toml_fail_closed(raw: &str) -> Self {
        match Self::parse_toml_strict(raw) {
            Ok(p) => p,
            Err(reason) => Self::fail_closed_off(reason),
        }
    }

    /// Load `mcp-policy.toml` from `path` with strict `0600` + non-symlink enforcement.
    /// Any I/O, missing file, permission, symlink, or schema violation degrades immediately to `PolicyTier::Off`.
    #[must_use]
    pub fn load_fail_closed(path: &Path) -> Self {
        match Self::load_strict(path) {
            Ok(p) => p,
            Err(reason) => Self::fail_closed_off(reason),
        }
    }

    /// Load `mcp-policy.toml` if present, defaulting to `McpPolicy::default_open()` ONLY when
    /// the file does not exist (`ErrorKind::NotFound`). Any existing symlink (`ELOOP`), bad
    /// permissions (`mode & 0o077 != 0`), oversized file, or invalid TOML/schema fails closed to `PolicyTier::Off`.
    #[must_use]
    pub fn load_or_default_open(path: &Path) -> Self {
        match Self::load_strict_inner(path) {
            Ok(p) => p,
            Err(PolicyLoadError::NotFound) => Self::default_open(),
            Err(PolicyLoadError::Invalid(reason)) => Self::fail_closed_off(reason),
        }
    }

    /// Load `mcp-policy.toml` strictly via `O_NOFOLLOW` + `fstat` + bounded `.take()`,
    /// eliminating symlink/size TOCTOU races.
    pub fn load_strict(path: &Path) -> Result<Self, String> {
        match Self::load_strict_inner(path) {
            Ok(p) => Ok(p),
            Err(PolicyLoadError::NotFound) => Err("open policy: No such file or directory".into()),
            Err(PolicyLoadError::Invalid(reason)) => Err(reason),
        }
    }

    fn load_strict_inner(path: &Path) -> Result<Self, PolicyLoadError> {
        let mut opts = OpenOptions::new();
        opts.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc::O_NOFOLLOW);
        }
        let file = opts.open(path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                PolicyLoadError::NotFound
            } else {
                PolicyLoadError::Invalid(format!("open policy: {err}"))
            }
        })?;
        let meta = file
            .metadata()
            .map_err(|err| PolicyLoadError::Invalid(format!("fstat policy: {err}")))?;
        if !meta.is_file() {
            return Err(PolicyLoadError::Invalid(
                "mcp-policy.toml must be a regular file".into(),
            ));
        }
        if meta.len() > MAX_POLICY_FILE_BYTES as u64 {
            return Err(PolicyLoadError::Invalid(format!(
                "mcp-policy.toml size {} exceeds max {MAX_POLICY_FILE_BYTES}",
                meta.len()
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                return Err(PolicyLoadError::Invalid(format!(
                    "mcp-policy.toml permissions 0{mode:03o} must not be group/world accessible (expected 0600)"
                )));
            }
        }
        let mut buf = Vec::new();
        file.take((MAX_POLICY_FILE_BYTES as u64) + 1)
            .read_to_end(&mut buf)
            .map_err(|err| PolicyLoadError::Invalid(format!("read policy: {err}")))?;
        if buf.len() > MAX_POLICY_FILE_BYTES {
            return Err(PolicyLoadError::Invalid(format!(
                "mcp-policy.toml size {} exceeds max {MAX_POLICY_FILE_BYTES}",
                buf.len()
            )));
        }
        let raw = String::from_utf8(buf).map_err(|err| {
            PolicyLoadError::Invalid(format!("mcp-policy.toml invalid UTF-8: {err}"))
        })?;
        Self::parse_toml_strict(&raw).map_err(PolicyLoadError::Invalid)
    }

    /// Derive opt-in Pillar 5 [`ApprovalRequirements`] from the active policy and optional profile.
    #[must_use]
    pub fn approval_requirements(&self, profile: Option<&str>) -> ApprovalRequirements {
        let tier = self.effective_pixel_tier(profile);
        if self.degraded_reason.is_some()
            || matches!(
                tier,
                PolicyTier::Off | PolicyTier::ReadOnly | PolicyTier::PromptUser
            )
        {
            return ApprovalRequirements::all_required();
        }
        let (allow_base, allow_ext, allow_cfg) =
            self.pixel.as_ref().map_or((true, true, true), |svc| {
                (
                    svc.allow_unapproved_baseline_overwrite,
                    svc.allow_unapproved_outside_workspace_export,
                    svc.allow_unapproved_config_write,
                )
            });
        ApprovalRequirements {
            baseline_overwrite: !allow_base,
            export_outside_workspace: !allow_ext,
            config_write: !allow_cfg,
        }
    }

    /// Effective `PolicyTier` for `services.pixel`, applying any named profile override.
    #[must_use]
    pub fn effective_pixel_tier(&self, profile: Option<&str>) -> PolicyTier {
        if self.degraded_reason.is_some() {
            return PolicyTier::Off;
        }
        if let Some(prof_name) = profile {
            match self.profiles.get(prof_name) {
                Some(prof) => {
                    if let Some(tier) = prof.services.get("pixel") {
                        return *tier;
                    }
                }
                // Unknown profile fails closed to `off`.
                None => return PolicyTier::Off,
            }
        }
        self.pixel
            .as_ref()
            .map_or(self.default_action, |svc| svc.mode)
    }

    /// Evaluate whether `mcp_tool_name` (`owo_pixel_*`) is allowed, requires approval, or denied.
    #[must_use]
    pub fn evaluate_tool(&self, mcp_tool_name: &str, profile: Option<&str>) -> PolicyDecision {
        let Some(spec) = find_by_mcp_name(mcp_tool_name) else {
            return PolicyDecision::Deny {
                code: "UNKNOWN_TOOL",
                reason: format!("unknown MCP tool '{mcp_tool_name}' rejected fail-closed"),
            };
        };

        if let Some(ref reason) = self.degraded_reason {
            return PolicyDecision::Deny {
                code: "POLICY_FAIL_CLOSED",
                reason: format!("policy degraded to off: {reason}"),
            };
        }

        if let Some(prof_name) = profile {
            let Some(prof) = self.profiles.get(prof_name) else {
                return PolicyDecision::Deny {
                    code: "UNKNOWN_PROFILE",
                    reason: format!("unknown MCP profile '{prof_name}' rejected fail-closed"),
                };
            };
            if prof
                .tool_denylist
                .as_ref()
                .is_some_and(|deny| deny.iter().any(|t| t == mcp_tool_name))
            {
                return PolicyDecision::Deny {
                    code: "PROFILE_DENYLIST",
                    reason: format!("tool '{mcp_tool_name}' blocked by profile denylist"),
                };
            }
            if prof
                .tool_allowlist
                .as_ref()
                .is_some_and(|allow| !allow.iter().any(|t| t == mcp_tool_name))
            {
                return PolicyDecision::Deny {
                    code: "PROFILE_ALLOWLIST",
                    reason: format!("tool '{mcp_tool_name}' not in profile allowlist"),
                };
            }
        }

        let tier = self.effective_pixel_tier(profile);
        match tier {
            PolicyTier::Off => PolicyDecision::Deny {
                code: "POLICY_OFF",
                reason: format!("services.pixel is 'off'; '{mcp_tool_name}' denied"),
            },
            PolicyTier::ReadOnly => match spec.tier {
                ToolTier::ReadOnly => PolicyDecision::Allow,
                ToolTier::WorkspaceWrite | ToolTier::PromptUser => PolicyDecision::Deny {
                    code: "POLICY_READ_ONLY",
                    reason: format!(
                        "services.pixel is 'read-only'; write/privileged tool '{mcp_tool_name}' denied"
                    ),
                },
            },
            PolicyTier::PromptUser => match spec.tier {
                ToolTier::ReadOnly => PolicyDecision::Allow,
                ToolTier::WorkspaceWrite | ToolTier::PromptUser => {
                    PolicyDecision::RequireApproval {
                        reason: "policy_prompt_user",
                    }
                }
            },
            PolicyTier::Allow => match spec.tier {
                ToolTier::ReadOnly | ToolTier::WorkspaceWrite => PolicyDecision::Allow,
                ToolTier::PromptUser => {
                    if self.approval_requirements(profile).required_for(spec.id) {
                        PolicyDecision::RequireApproval {
                            reason: "policy_opt_in_prompt_user",
                        }
                    } else {
                        PolicyDecision::Allow
                    }
                }
            },
        }
    }
}

enum PolicyLoadError {
    NotFound,
    Invalid(String),
}
