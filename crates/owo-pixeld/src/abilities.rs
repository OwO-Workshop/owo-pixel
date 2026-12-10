//! Canonical `owo-ctl` SemVer 2.0.0 Ability Manifest for `libexec/owo-pixeld` (`service_id = "pixel"`).
//!
//! All canonical CLI/MCP parity commands are derived directly from [`crate::parity::PARITY_TOOLS`]
//! so `abilities.get`, `owo_pixel_*` MCP `tools/list`, and `bin/owo pixel` CLI share one schema.

pub use owo_ctl::{AbilityManifest, CommandSpec, EventSpec, RiskTier, SurfaceSpec};
use serde_json::{Map, Value, json};

use crate::parity::{PARITY_TOOLS, ToolTier};
use crate::policy::ApprovalRequirements;

/// Canonical OwO Line service identifier for OwO Pixel.
pub const PIXEL_SERVICE_ID: &str = "pixel";

/// Event topic emitted whenever a pixel mutation produces a `DirtyRect` or history change.
pub const TOPIC_DIRTY_RECT: &str = "pixel.dirty_rect";
/// Event topic emitted whenever the Instant Human Takeover Lock engages or releases.
pub const TOPIC_LOCK_CHANGED: &str = "pixel.lock.changed";
/// Event topic emitted whenever a document is created or exported.
pub const TOPIC_DOC_CHANGED: &str = "pixel.doc.changed";

fn obj_schema(props: Value, required: &[&str]) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("type".into(), Value::String("object".into()));
    map.insert("additionalProperties".into(), Value::Bool(false));
    map.insert("properties".into(), props);
    if !required.is_empty() {
        map.insert(
            "required".into(),
            Value::Array(
                required
                    .iter()
                    .map(|k| Value::String((*k).to_owned()))
                    .collect(),
            ),
        );
    }
    map
}

fn out_schema(props: Value) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("type".into(), Value::String("object".into()));
    map.insert("properties".into(), props);
    map
}

fn cmd(
    name: &str,
    description: &str,
    input_schema: Map<String, Value>,
    output_schema: Map<String, Value>,
    risk_tier: RiskTier,
    requires_approval: bool,
) -> CommandSpec {
    CommandSpec {
        name: name.to_owned(),
        description: description.to_owned(),
        input_schema,
        output_schema,
        risk_tier,
        requires_approval,
        async_job: false,
        idempotent: false,
        deprecated: false,
        since_version: None,
    }
}

/// Build the normative `pixel` [`AbilityManifest`] under the Start-Free Default (all opt-in approvals off).
#[must_use]
pub fn pixel_ability_manifest() -> AbilityManifest {
    pixel_ability_manifest_with_approvals(ApprovalRequirements::default())
}

/// Build the normative `pixel` [`AbilityManifest`] reflecting live opt-in [`ApprovalRequirements`].
#[must_use]
pub fn pixel_ability_manifest_with_approvals(approvals: ApprovalRequirements) -> AbilityManifest {
    let mut commands: Vec<CommandSpec> = PARITY_TOOLS
        .iter()
        .map(|spec| {
            let risk_tier = match spec.tier {
                ToolTier::ReadOnly => RiskTier::ReadOnly,
                ToolTier::WorkspaceWrite => RiskTier::Write,
                ToolTier::PromptUser => RiskTier::Privileged,
            };
            cmd(
                spec.ctl_command,
                spec.description,
                spec.input_schema(),
                spec.output_schema(),
                risk_tier,
                approvals.required_for(spec.id),
            )
        })
        .collect();

    // Daemon-internal & human-only session/lock/approval control commands (excluded from MCP).
    let undo_out = out_schema(json!({
        "doc_id": { "type": "string" },
        "width": { "type": "integer" },
        "height": { "type": "integer" },
        "revision": { "type": "integer" },
        "undo_len": { "type": "integer" },
        "redo_len": { "type": "integer" }
    }));
    let lock_out = out_schema(json!({
        "active": { "type": "boolean" },
        "idle_release_secs": { "type": "integer" }
    }));
    let approval_out = out_schema(json!({
        "approval_id": { "type": "string" },
        "action": { "type": "string" },
        "status": { "type": "string" }
    }));
    commands.extend([
        cmd(
            "pixel.undo",
            "Undo the latest atomic batch on a document (optionally verifying batch_id).",
            obj_schema(
                json!({ "doc_id": { "type": "string" }, "actor": { "type": "string" }, "batch_id": { "type": "integer", "minimum": 0 } }),
                &["doc_id"],
            ),
            undo_out.clone(),
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.redo",
            "Redo the latest undone batch on a document.",
            obj_schema(
                json!({ "doc_id": { "type": "string" }, "actor": { "type": "string" } }),
                &["doc_id"],
            ),
            undo_out,
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.lock_engage",
            "Engage Instant Human Takeover Lock (human actor only).",
            obj_schema(
                json!({ "actor": { "type": "string" }, "reason": { "type": "string" } }),
                &[],
            ),
            lock_out.clone(),
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.lock_release",
            "Release Instant Human Takeover Lock (human actor only; agents denied).",
            obj_schema(json!({ "actor": { "type": "string" } }), &[]),
            lock_out,
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.approval_confirm",
            "Confirm a pending Pillar 5 Micro-Approval Card (human actor only).",
            obj_schema(
                json!({ "approval_id": { "type": "string" }, "actor": { "type": "string" } }),
                &["approval_id"],
            ),
            approval_out.clone(),
            RiskTier::Privileged,
            false,
        ),
        cmd(
            "pixel.approval_deny",
            "Deny a pending Pillar 5 Micro-Approval Card (human actor only).",
            obj_schema(
                json!({ "approval_id": { "type": "string" }, "actor": { "type": "string" } }),
                &["approval_id"],
            ),
            approval_out,
            RiskTier::Privileged,
            false,
        ),
    ]);

    AbilityManifest {
        commands,
        events: vec![
            EventSpec {
                topic: TOPIC_DIRTY_RECT.to_owned(),
                description: "Live-watchable dirty rectangle, actor, batch, and revision event."
                    .to_owned(),
                payload_schema: None,
            },
            EventSpec {
                topic: TOPIC_LOCK_CHANGED.to_owned(),
                description: "Instant Human Takeover Lock state transition event.".to_owned(),
                payload_schema: None,
            },
            EventSpec {
                topic: TOPIC_DOC_CHANGED.to_owned(),
                description: "Document creation or confined workspace export event.".to_owned(),
                payload_schema: None,
            },
        ],
        surfaces: vec![SurfaceSpec {
            surface: "pixel".to_owned(),
            path: None,
            title: "OwO Pixel".to_owned(),
            description: "Zero-WASM Canvas2D pixel art & animation editor.".to_owned(),
            route_params: Vec::new(),
        }],
    }
}
