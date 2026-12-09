//! Fail-closed `services.pixel` MCP policy parser and evaluator aligned with
//! `.owo-spec/schemas/v1/mcp-policy.schema.json`.
//!
//! Any missing, malformed, symlinked, oversized, or world/group-writable `mcp-policy.toml`
//! immediately fails closed to `PolicyTier::Off` across all `owo_pixel_*` tools.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::parity::{ToolTier, find_by_mcp_name};

/// Maximum `mcp-policy.toml` size read from disk (`64 KiB`).
pub const MAX_POLICY_FILE_BYTES: usize = 65_536;

/// Fail-closed capability tier (`schemas/v1/mcp-policy.schema.json#/$defs/policyTier`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PolicyTier {
    Off,
    ReadOnly,
    PromptUser,
    Allow,
}

fn default_true() -> bool {
    true
}

/// Hardened `services.pixel` policy section (`additionalProperties: false`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelServicePolicy {
    pub mode: PolicyTier,
    #[serde(default)]
    pub allow_unapproved_baseline_overwrite: bool,
    #[serde(default)]
    pub allow_unapproved_outside_workspace_export: bool,
    #[serde(default)]
    pub allow_unapproved_config_write: bool,
    #[serde(default)]
    pub allow_network_access: bool,
}

impl Default for PixelServicePolicy {
    fn default() -> Self {
        Self {
            mode: PolicyTier::ReadOnly,
            allow_unapproved_baseline_overwrite: false,
            allow_unapproved_outside_workspace_export: false,
            allow_unapproved_config_write: false,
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
    /// Default canonical `services.pixel` policy (`mode = "read-only"`, `default_action = "off"`).
    #[must_use]
    pub fn default_pixel_read_only() -> Self {
        Self {
            default_action: PolicyTier::Off,
            pixel: Some(PixelServicePolicy::default()),
            profiles: BTreeMap::new(),
            degraded_reason: None,
        }
    }

    /// Construct an explicit policy for `services.pixel` at `mode` with all `const: false` locks held.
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
                ..PixelServicePolicy::default()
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
                if svc.allow_unapproved_baseline_overwrite {
                    return Err(
                        "services.pixel.allow_unapproved_baseline_overwrite must be false".into(),
                    );
                }
                if svc.allow_unapproved_outside_workspace_export {
                    return Err(
                        "services.pixel.allow_unapproved_outside_workspace_export must be false"
                            .into(),
                    );
                }
                if svc.allow_unapproved_config_write {
                    return Err("services.pixel.allow_unapproved_config_write must be false".into());
                }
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
    /// Any I/O, permission, symlink, or schema violation degrades immediately to `PolicyTier::Off`.
    #[must_use]
    pub fn load_fail_closed(path: &Path) -> Self {
        match Self::load_strict(path) {
            Ok(p) => p,
            Err(reason) => Self::fail_closed_off(reason),
        }
    }

    /// Load `mcp-policy.toml` strictly via `O_NOFOLLOW` + `fstat` + bounded `.take()`,
    /// eliminating symlink/size TOCTOU races.
    pub fn load_strict(path: &Path) -> Result<Self, String> {
        let mut opts = OpenOptions::new();
        opts.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc::O_NOFOLLOW);
        }
        let file = opts
            .open(path)
            .map_err(|err| format!("open policy: {err}"))?;
        let meta = file
            .metadata()
            .map_err(|err| format!("fstat policy: {err}"))?;
        if !meta.is_file() {
            return Err("mcp-policy.toml must be a regular file".into());
        }
        if meta.len() > MAX_POLICY_FILE_BYTES as u64 {
            return Err(format!(
                "mcp-policy.toml size {} exceeds max {MAX_POLICY_FILE_BYTES}",
                meta.len()
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                return Err(format!(
                    "mcp-policy.toml permissions 0{mode:03o} must not be group/world accessible (expected 0600)"
                ));
            }
        }
        let mut buf = Vec::new();
        file.take((MAX_POLICY_FILE_BYTES as u64) + 1)
            .read_to_end(&mut buf)
            .map_err(|err| format!("read policy: {err}"))?;
        if buf.len() > MAX_POLICY_FILE_BYTES {
            return Err(format!(
                "mcp-policy.toml size {} exceeds max {MAX_POLICY_FILE_BYTES}",
                buf.len()
            ));
        }
        let raw = String::from_utf8(buf)
            .map_err(|err| format!("mcp-policy.toml invalid UTF-8: {err}"))?;
        Self::parse_toml_strict(&raw)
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
                ToolTier::PromptUser => PolicyDecision::RequireApproval {
                    reason: "pillar5_prompt_user_invariant",
                },
            },
        }
    }
}
