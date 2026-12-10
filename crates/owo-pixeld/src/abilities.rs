//! Canonical `owo-ctl/v1` Ability Manifest for `libexec/owo-pixeld` (`service_id = "pixel"`).
//!
//! All canonical CLI/MCP parity commands are derived directly from [`crate::parity::PARITY_TOOLS`]
//! so `abilities.get`, `owo_pixel_*` MCP `tools/list`, and `bin/owo pixel` CLI share one schema.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::parity::{PARITY_TOOLS, ToolTier};

/// Canonical OwO Line service identifier for OwO Pixel.
pub const PIXEL_SERVICE_ID: &str = "pixel";

/// Event topic emitted whenever a pixel mutation produces a `DirtyRect` or history change.
pub const TOPIC_DIRTY_RECT: &str = "pixel.dirty_rect";
/// Event topic emitted whenever the Instant Human Takeover Lock engages or releases.
pub const TOPIC_LOCK_CHANGED: &str = "pixel.lock.changed";
/// Event topic emitted whenever a document is created or exported.
pub const TOPIC_DOC_CHANGED: &str = "pixel.doc.changed";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    ReadOnly,
    Write,
    Privileged,
    Physical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Map<String, Value>,
    pub output_schema: Map<String, Value>,
    pub risk_tier: RiskTier,
    pub requires_approval: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventSpec {
    pub topic: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceSpec {
    pub surface: String,
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbilityManifest {
    pub commands: Vec<CommandSpec>,
    pub events: Vec<EventSpec>,
    pub surfaces: Vec<SurfaceSpec>,
}

fn obj_schema(props: Value, required: &[&str]) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("type".into(), Value::String("object".into()));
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

fn empty_obj_schema() -> Map<String, Value> {
    obj_schema(json!({}), &[])
}

fn cmd(
    name: &str,
    description: &str,
    input_schema: Map<String, Value>,
    risk_tier: RiskTier,
    requires_approval: bool,
) -> CommandSpec {
    CommandSpec {
        name: name.to_owned(),
        description: description.to_owned(),
        input_schema,
        output_schema: empty_obj_schema(),
        risk_tier,
        requires_approval,
    }
}

/// Build the normative `pixel` [`AbilityManifest`] advertised to `owod` and `abilities.get`.
#[must_use]
pub fn pixel_ability_manifest() -> AbilityManifest {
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
                risk_tier,
                spec.requires_approval,
            )
        })
        .collect();

    // Daemon-internal & PIX-10 session/lock/approval control commands.
    commands.extend([
        cmd(
            "pixel.layer_list",
            "List layers in an active pixel document.",
            obj_schema(json!({ "doc_id": { "type": "string" } }), &["doc_id"]),
            RiskTier::ReadOnly,
            false,
        ),
        cmd(
            "pixel.palette_get",
            "Return the active CLUT/RGBA palette entries for a document.",
            obj_schema(json!({ "doc_id": { "type": "string" } }), &["doc_id"]),
            RiskTier::ReadOnly,
            false,
        ),
        cmd(
            "pixel.history_list",
            "List bounded undo/redo batch entries for a document.",
            obj_schema(json!({ "doc_id": { "type": "string" } }), &["doc_id"]),
            RiskTier::ReadOnly,
            false,
        ),
        cmd(
            "pixel.doc_open",
            "Open a confined workspace .opix project into an active document session.",
            obj_schema(
                json!({ "path": { "type": "string" }, "doc_id": { "type": "string" }, "actor": { "type": "string" } }),
                &["path"],
            ),
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.doc_save",
            "Atomically save an active document to a workspace .opix path (or trigger Pillar 5 approval outside workspace).",
            obj_schema(
                json!({ "doc_id": { "type": "string" }, "path": { "type": "string" }, "actor": { "type": "string" }, "approval_token": { "type": "string" } }),
                &["doc_id", "path"],
            ),
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.doc_resize",
            "Resize an active document to deterministic integer dimensions, preserving pixels when requested.",
            obj_schema(
                json!({ "doc_id": { "type": "string" }, "width": { "type": "integer", "minimum": 8, "maximum": 2048 }, "height": { "type": "integer", "minimum": 8, "maximum": 2048 }, "preserve_pixels": { "type": "boolean" }, "actor": { "type": "string" } }),
                &["doc_id", "width", "height"],
            ),
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.undo",
            "Undo the latest atomic batch on a document (optionally verifying batch_id).",
            obj_schema(
                json!({ "doc_id": { "type": "string" }, "actor": { "type": "string" }, "batch_id": { "type": "integer", "minimum": 0 } }),
                &["doc_id"],
            ),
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
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.lock_status",
            "Inspect Instant Human Takeover Lock state.",
            empty_obj_schema(),
            RiskTier::ReadOnly,
            false,
        ),
        cmd(
            "pixel.lock_engage",
            "Engage Instant Human Takeover Lock (human actor only).",
            obj_schema(
                json!({ "actor": { "type": "string" }, "reason": { "type": "string" } }),
                &[],
            ),
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.lock_release",
            "Release Instant Human Takeover Lock (human actor only; agents denied).",
            obj_schema(json!({ "actor": { "type": "string" } }), &[]),
            RiskTier::Write,
            false,
        ),
        cmd(
            "pixel.approval_list",
            "List staged Pillar 5 Micro-Approval Cards (tokens redacted).",
            empty_obj_schema(),
            RiskTier::ReadOnly,
            false,
        ),
        cmd(
            "pixel.approval_confirm",
            "Confirm a pending Pillar 5 Micro-Approval Card (human actor only).",
            obj_schema(
                json!({ "approval_id": { "type": "string" }, "actor": { "type": "string" } }),
                &["approval_id"],
            ),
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
            },
            EventSpec {
                topic: TOPIC_LOCK_CHANGED.to_owned(),
                description: "Instant Human Takeover Lock state transition event.".to_owned(),
            },
            EventSpec {
                topic: TOPIC_DOC_CHANGED.to_owned(),
                description: "Document creation or confined workspace export event.".to_owned(),
            },
        ],
        surfaces: vec![SurfaceSpec {
            surface: "pixel".to_owned(),
            title: "OwO Pixel".to_owned(),
            description: "Zero-WASM Canvas2D pixel art & animation editor.".to_owned(),
        }],
    }
}
