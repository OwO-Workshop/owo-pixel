//! Pillar 5 `prompt-user` Micro-Approval Cards for `libexec/owo-pixeld`.
//!
//! Governs privileged trust-boundary mutations (`baseline_overwrite`,
//! `export_outside_workspace`, `config_write`):
//! - Unapproved calls stage an immutable, request-bound `ApprovalCard` and fail closed
//!   with `APPROVAL_REQUIRED`.
//! - Only `ActorId::Human` may confirm or deny a card; agent self-approval is rejected.
//! - Approved tokens are single-use, time-bounded, and cryptographically bound via BLAKE3
//!   to the exact `(action, arguments)` payload so argument-swap and replay attacks fail closed.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use owo_pixel_core::ActorId;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::abilities::PIXEL_SERVICE_ID;
use crate::error::DaemonError;
use crate::paths::{ensure_state_dir, reject_traversal_or_control};

/// Maximum simultaneously pending/active Micro-Approval Cards in memory.
pub const MAX_PENDING_CARDS: usize = 64;
/// Default Micro-Approval Card TTL (`5 minutes`).
pub const APPROVAL_TTL_MS: u64 = 300_000;

/// Lifecycle state of a Pillar 5 Micro-Approval Card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    Consumed,
    Expired,
}

/// Persisted and wire-visible Pillar 5 Micro-Approval Card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalCard {
    pub approval_id: String,
    pub service_id: String,
    pub action: String,
    pub status: ApprovalStatus,
    pub request_blake3: String,
    pub diff_preview: Value,
    pub requested_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_token: Option<String>,
}

/// Authoritative Pillar 5 Micro-Approval Card store inside `libexec/owo-pixeld`.
#[derive(Debug)]
pub struct ApprovalStore {
    cards: BTreeMap<String, ApprovalCard>,
    next_seq: u64,
    persist_dir: Option<PathBuf>,
}

impl Default for ApprovalStore {
    fn default() -> Self {
        Self::in_memory()
    }
}

impl ApprovalStore {
    /// Create an in-memory approval store (used in pure unit/sim tests).
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            cards: BTreeMap::new(),
            next_seq: 1,
            persist_dir: None,
        }
    }

    /// Create an approval store persisting `0600` cards under `<state_dir>/approvals`.
    pub fn with_state_dir(state_dir: &Path) -> Result<Self, DaemonError> {
        let dir = state_dir.join("approvals");
        let canon = ensure_state_dir(&dir)?;
        Ok(Self {
            cards: BTreeMap::new(),
            next_seq: 1,
            persist_dir: Some(canon),
        })
    }

    /// Compute canonical BLAKE3 request digest binding `action` and all arguments
    /// (excluding `approval_token`).
    pub fn canonical_request_blake3(
        action: &str,
        args: &Map<String, Value>,
    ) -> Result<String, DaemonError> {
        let mut filtered = Map::new();
        for (k, v) in args {
            if k != "approval_token" {
                filtered.insert(k.clone(), v.clone());
            }
        }
        let encoded = serde_json::to_vec(&Value::Object(filtered))
            .map_err(|err| DaemonError::InvalidParams(format!("canonicalize args: {err}")))?;
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"owo-pixel-approval-v1\0");
        hasher.update(action.as_bytes());
        hasher.update(b"\0");
        hasher.update(&encoded);
        Ok(hasher.finalize().to_hex().to_string())
    }

    /// Stage a new `Pending` Micro-Approval Card for `action` and `args`.
    pub fn stage(
        &mut self,
        action: &str,
        args: &Map<String, Value>,
        diff_preview: Value,
        requested_by: &str,
        now_ms: u64,
    ) -> Result<ApprovalCard, DaemonError> {
        self.expire_stale(now_ms);

        let active_count = self
            .cards
            .values()
            .filter(|c| matches!(c.status, ApprovalStatus::Pending | ApprovalStatus::Approved))
            .count();
        if active_count >= MAX_PENDING_CARDS {
            return Err(DaemonError::LimitExceeded {
                kind: "pending_approval_cards",
                limit: MAX_PENDING_CARDS,
                requested: active_count + 1,
            });
        }

        let request_blake3 = Self::canonical_request_blake3(action, args)?;
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);

        let mut id_hasher = blake3::Hasher::new();
        id_hasher.update(b"apr-id-v1\0");
        id_hasher.update(&seq.to_le_bytes());
        id_hasher.update(&now_ms.to_le_bytes());
        id_hasher.update(request_blake3.as_bytes());
        let id_hex = id_hasher.finalize().to_hex().to_string();
        let approval_id = format!("apr_{}", &id_hex[..16]);

        let card = ApprovalCard {
            approval_id: approval_id.clone(),
            service_id: PIXEL_SERVICE_ID.to_owned(),
            action: action.to_owned(),
            status: ApprovalStatus::Pending,
            request_blake3,
            diff_preview,
            requested_by: requested_by.to_owned(),
            decided_by: None,
            created_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(APPROVAL_TTL_MS),
            approval_token: None,
        };

        self.persist_card(&card)?;
        self.cards.insert(approval_id, card.clone());
        Ok(card)
    }

    /// Confirm a pending card as `ActorId::Human`, issuing a single-use `approval_token`.
    /// Agents are rejected fail-closed.
    pub fn confirm_human(
        &mut self,
        approval_id: &str,
        actor: &ActorId,
        now_ms: u64,
    ) -> Result<ApprovalCard, DaemonError> {
        if *actor != ActorId::Human {
            return Err(DaemonError::PolicyDenied {
                reason: "agent_self_approval_denied",
                detail: "only a human actor may confirm a Pillar 5 Micro-Approval Card".into(),
            });
        }
        self.expire_stale(now_ms);
        let Some(card) = self.cards.get_mut(approval_id) else {
            return Err(DaemonError::InvalidParams(format!(
                "unknown approval_id '{approval_id}'"
            )));
        };
        if card.status != ApprovalStatus::Pending {
            return Err(DaemonError::PolicyDenied {
                reason: "approval_not_pending",
                detail: format!(
                    "approval '{approval_id}' is in state {:?}, cannot confirm",
                    card.status
                ),
            });
        }
        if now_ms > card.expires_at_ms {
            card.status = ApprovalStatus::Expired;
            let snapshot = card.clone();
            let _ = self.persist_card(&snapshot);
            return Err(DaemonError::PolicyDenied {
                reason: "approval_expired",
                detail: format!("approval '{approval_id}' expired"),
            });
        }

        let mut tok_hasher = blake3::Hasher::new();
        tok_hasher.update(b"owo-pixel-apr-tok-v1\0");
        tok_hasher.update(card.approval_id.as_bytes());
        tok_hasher.update(b"\0");
        tok_hasher.update(card.request_blake3.as_bytes());
        tok_hasher.update(&now_ms.to_le_bytes());
        let token = format!("tok_{}", &tok_hasher.finalize().to_hex()[..32]);

        card.status = ApprovalStatus::Approved;
        card.decided_by = Some("human".to_owned());
        card.approval_token = Some(token);
        let snapshot = card.clone();
        self.persist_card(&snapshot)?;
        Ok(snapshot)
    }

    /// Deny a pending card as `ActorId::Human`. Agents are rejected fail-closed.
    pub fn deny_human(
        &mut self,
        approval_id: &str,
        actor: &ActorId,
        now_ms: u64,
    ) -> Result<ApprovalCard, DaemonError> {
        if *actor != ActorId::Human {
            return Err(DaemonError::PolicyDenied {
                reason: "agent_approval_mutation_denied",
                detail: "only a human actor may deny a Pillar 5 Micro-Approval Card".into(),
            });
        }
        self.expire_stale(now_ms);
        let Some(card) = self.cards.get_mut(approval_id) else {
            return Err(DaemonError::InvalidParams(format!(
                "unknown approval_id '{approval_id}'"
            )));
        };
        if card.status != ApprovalStatus::Pending {
            return Err(DaemonError::PolicyDenied {
                reason: "approval_not_pending",
                detail: format!(
                    "approval '{approval_id}' is in state {:?}, cannot deny",
                    card.status
                ),
            });
        }
        card.status = ApprovalStatus::Denied;
        card.decided_by = Some("human".to_owned());
        card.approval_token = None;
        let snapshot = card.clone();
        self.persist_card(&snapshot)?;
        Ok(snapshot)
    }

    /// Verify and atomically consume a single-use `approval_token` for `(action, args)`.
    /// Rejects forged, expired, already-consumed, wrong-action, or argument-swapped tokens.
    pub fn verify_and_consume(
        &mut self,
        action: &str,
        args: &Map<String, Value>,
        token: &str,
        now_ms: u64,
    ) -> Result<ApprovalCard, DaemonError> {
        if token.is_empty() || token.len() > 128 {
            return Err(DaemonError::PolicyDenied {
                reason: "invalid_approval_token",
                detail: "approval_token is empty or malformed".into(),
            });
        }
        self.expire_stale(now_ms);
        let expected_digest = Self::canonical_request_blake3(action, args)?;

        let matched_id = self
            .cards
            .iter()
            .find(|(_, c)| c.approval_token.as_deref() == Some(token))
            .map(|(id, _)| id.clone());

        let Some(approval_id) = matched_id else {
            return Err(DaemonError::PolicyDenied {
                reason: "invalid_approval_token",
                detail: "unknown, forged, or already-consumed approval_token".into(),
            });
        };

        let Some(card) = self.cards.get_mut(&approval_id) else {
            return Err(DaemonError::PolicyDenied {
                reason: "invalid_approval_token",
                detail: "approval card missing".into(),
            });
        };

        if card.status != ApprovalStatus::Approved {
            return Err(DaemonError::PolicyDenied {
                reason: "approval_not_approved",
                detail: format!(
                    "approval '{approval_id}' is in state {:?} (cannot execute)",
                    card.status
                ),
            });
        }
        if now_ms > card.expires_at_ms {
            card.status = ApprovalStatus::Expired;
            let snapshot = card.clone();
            let _ = self.persist_card(&snapshot);
            return Err(DaemonError::PolicyDenied {
                reason: "approval_expired",
                detail: format!("approval '{approval_id}' expired before execution"),
            });
        }
        if card.action != action {
            return Err(DaemonError::PolicyDenied {
                reason: "approval_action_mismatch",
                detail: format!(
                    "approval '{approval_id}' was granted for '{}', not '{action}'",
                    card.action
                ),
            });
        }
        if card.request_blake3 != expected_digest {
            return Err(DaemonError::PolicyDenied {
                reason: "approval_arguments_mismatch",
                detail: format!(
                    "approval '{approval_id}' request digest mismatch (argument swap rejected)"
                ),
            });
        }

        // Single-use consumption: invalidate token immediately so replay is impossible.
        card.status = ApprovalStatus::Consumed;
        card.approval_token = None;
        let snapshot = card.clone();
        self.persist_card(&snapshot)?;
        Ok(snapshot)
    }

    /// Return all cards in deterministic ID order (redacting active tokens from listing).
    #[must_use]
    pub fn list(&self) -> Vec<ApprovalCard> {
        self.cards
            .values()
            .map(|c| {
                let mut redacted = c.clone();
                redacted.approval_token = None;
                redacted
            })
            .collect()
    }

    fn expire_stale(&mut self, now_ms: u64) {
        let mut expired = Vec::new();
        for card in self.cards.values_mut() {
            if matches!(
                card.status,
                ApprovalStatus::Pending | ApprovalStatus::Approved
            ) && now_ms > card.expires_at_ms
            {
                card.status = ApprovalStatus::Expired;
                card.approval_token = None;
                expired.push(card.clone());
            }
        }
        for card in expired {
            let _ = self.persist_card(&card);
        }
    }

    fn persist_card(&self, card: &ApprovalCard) -> Result<(), DaemonError> {
        let Some(ref dir) = self.persist_dir else {
            return Ok(());
        };
        let target = dir.join(format!("{}.json", card.approval_id));
        reject_traversal_or_control(&target)?;
        let tmp = dir.join(format!(".{}.tmp", card.approval_id));
        let bytes = serde_json::to_vec_pretty(card)
            .map_err(|err| DaemonError::InvalidParams(format!("serialize approval card: {err}")))?;
        write_atomic_0600(&tmp, &target, &bytes)
    }
}

/// Atomically write `bytes` to `target` via `0600` temp file + `rename(2)`, rejecting symlinks.
pub fn write_atomic_0600(tmp: &Path, target: &Path, bytes: &[u8]) -> Result<(), DaemonError> {
    reject_traversal_or_control(target)?;
    if let Ok(meta) = fs::symlink_metadata(target)
        && meta.file_type().is_symlink()
    {
        return Err(DaemonError::PathRejected {
            reason: "target_is_symlink",
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(tmp, target)?;
    Ok(())
}
