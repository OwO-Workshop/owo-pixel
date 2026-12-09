//! Authoritative Instant Human Takeover Lock state machine.
//!
//! Invariants (`schemas/v1/pixel.schema.json` & `.owo-spec/products/owo-pixel.md`):
//! - When active, any `ActorId::Agent` write is immediately rejected with
//!   `DaemonError::HumanTakeoverActive`.
//! - `allow_agent_release` is hard-locked to `false`: an agent can NEVER engage,
//!   override, or release the human takeover lock.
//! - Human writes always succeed and refresh `last_human_activity_ms`.
//! - Optional `idle_release_secs` (`0` = manual release only, `1..=3600` = auto-release
//!   after `idle_release_secs` of human inactivity).

use owo_pixel_core::ActorId;
use serde::{Deserialize, Serialize};

use crate::error::DaemonError;

/// Snapshot of the Instant Human Takeover Lock state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeoverStatus {
    pub active: bool,
    pub owner: Option<String>,
    pub engaged_at_ms: Option<u64>,
    pub last_human_activity_ms: Option<u64>,
    pub idle_release_secs: u64,
    pub allow_agent_release: bool,
    pub reason: Option<String>,
}

/// Deterministic Instant Human Takeover Lock state machine (clock-injected for sim/unit tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanTakeoverLock {
    active: bool,
    owner: Option<String>,
    engaged_at_ms: Option<u64>,
    last_human_activity_ms: Option<u64>,
    idle_release_secs: u64,
    engage_on_pointer_down: bool,
    reason: Option<String>,
}

impl HumanTakeoverLock {
    /// Construct an initially unlocked state machine with configured idle timeout.
    #[must_use]
    pub const fn new(idle_release_secs: u64, engage_on_pointer_down: bool) -> Self {
        Self {
            active: false,
            owner: None,
            engaged_at_ms: None,
            last_human_activity_ms: None,
            idle_release_secs,
            engage_on_pointer_down,
            reason: None,
        }
    }

    /// Evaluate idle auto-release (`idle_release_secs == 0` disables auto-release).
    /// Returns `true` if the lock transitioned from active to released.
    pub fn tick_idle(&mut self, now_ms: u64) -> bool {
        if !self.active || self.idle_release_secs == 0 {
            return false;
        }
        let Some(last_ms) = self.last_human_activity_ms else {
            return false;
        };
        let threshold_ms = self.idle_release_secs.saturating_mul(1_000);
        if now_ms.saturating_sub(last_ms) >= threshold_ms {
            self.clear();
            return true;
        }
        false
    }

    /// Engage the takeover lock on behalf of a human operator.
    /// Fails closed with [`DaemonError::AgentLockReleaseDenied`] if called by an agent.
    pub fn engage(
        &mut self,
        actor: &ActorId,
        now_ms: u64,
        reason: impl Into<String>,
    ) -> Result<TakeoverStatus, DaemonError> {
        if actor.is_agent() {
            return Err(DaemonError::AgentLockReleaseDenied);
        }
        if !self.active {
            self.active = true;
            self.owner = Some("human".to_owned());
            self.engaged_at_ms = Some(now_ms);
        }
        self.last_human_activity_ms = Some(now_ms);
        self.reason = Some(reason.into());
        Ok(self.snapshot())
    }

    /// Record a human pointer-down or edit event; engages lock when `engage_on_pointer_down` is true.
    /// Returns `true` if the lock newly transitioned to active.
    pub fn on_human_interaction(&mut self, now_ms: u64, reason: &str) -> bool {
        let was_active = self.active;
        if self.engage_on_pointer_down && !self.active {
            self.active = true;
            self.owner = Some("human".to_owned());
            self.engaged_at_ms = Some(now_ms);
            self.reason = Some(reason.to_owned());
        }
        if self.active {
            self.last_human_activity_ms = Some(now_ms);
        }
        !was_active && self.active
    }

    /// Release the takeover lock.
    ///
    /// Hard fail-closed invariant (`allow_agent_release = false`): any `ActorId::Agent`
    /// call is ALWAYS rejected with [`DaemonError::AgentLockReleaseDenied`].
    pub fn release(&mut self, actor: &ActorId, now_ms: u64) -> Result<TakeoverStatus, DaemonError> {
        if actor.is_agent() {
            return Err(DaemonError::AgentLockReleaseDenied);
        }
        self.tick_idle(now_ms);
        self.clear();
        Ok(self.snapshot())
    }

    /// Enforce takeover lock before any mutating command.
    ///
    /// - Evaluates idle release first.
    /// - Rejects any `ActorId::Agent` write while active with [`DaemonError::HumanTakeoverActive`].
    /// - Refreshes human activity timestamp on `ActorId::Human` writes.
    pub fn check_write_allowed(&mut self, actor: &ActorId, now_ms: u64) -> Result<(), DaemonError> {
        self.tick_idle(now_ms);
        match actor {
            ActorId::Human => {
                if self.active {
                    self.last_human_activity_ms = Some(now_ms);
                }
                Ok(())
            }
            ActorId::Agent(_) => {
                if self.active {
                    Err(DaemonError::HumanTakeoverActive {
                        owner: self.owner.clone().unwrap_or_else(|| "human".to_owned()),
                        engaged_at_ms: self.engaged_at_ms.unwrap_or(0),
                    })
                } else {
                    Ok(())
                }
            }
        }
    }

    /// Current status snapshot after evaluating idle timeout.
    pub fn status(&mut self, now_ms: u64) -> TakeoverStatus {
        self.tick_idle(now_ms);
        self.snapshot()
    }

    /// Pure read-only snapshot without advancing the clock.
    #[must_use]
    pub fn snapshot(&self) -> TakeoverStatus {
        TakeoverStatus {
            active: self.active,
            owner: self.owner.clone(),
            engaged_at_ms: self.engaged_at_ms,
            last_human_activity_ms: self.last_human_activity_ms,
            idle_release_secs: self.idle_release_secs,
            allow_agent_release: false,
            reason: self.reason.clone(),
        }
    }

    fn clear(&mut self) {
        self.active = false;
        self.owner = None;
        self.engaged_at_ms = None;
        self.last_human_activity_ms = None;
        self.reason = None;
    }
}
