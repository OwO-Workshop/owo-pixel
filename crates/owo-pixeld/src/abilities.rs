//! Canonical `owo-ctl/v1` Ability Manifest for `libexec/owo-pixeld` (`service_id = "pixel"`).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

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
    AbilityManifest {
        commands: vec![
            cmd(
                "pixel.doc_inspect",
                "Inspect active document metadata, bounds, and history counts.",
                obj_schema(json!({ "doc_id": { "type": "string" } }), &["doc_id"]),
                RiskTier::ReadOnly,
                false,
            ),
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
                "pixel.frame_render",
                "Render a composite frame preview digest and dimensions.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "frame_index": { "type": "integer", "minimum": 0 }
                    }),
                    &["doc_id"],
                ),
                RiskTier::ReadOnly,
                false,
            ),
            cmd(
                "pixel.preset_list",
                "List built-in toroidal biome, OwO Engine CLUT, and OwO Buddy presets.",
                empty_obj_schema(),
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
                "pixel.lock_status",
                "Inspect Instant Human Takeover Lock state.",
                empty_obj_schema(),
                RiskTier::ReadOnly,
                false,
            ),
            cmd(
                "pixel.doc_create",
                "Create a new bounded pixel document.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "width": { "type": "integer", "minimum": 8, "maximum": 2048 },
                        "height": { "type": "integer", "minimum": 8, "maximum": 2048 },
                        "color_mode": { "type": "string", "enum": ["rgba32", "indexed4", "indexed8"] },
                        "actor": { "type": "string" }
                    }),
                    &["width", "height"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.paint_batch",
                "Apply an atomic actor-attributed paint batch collapsing to one Cmd+Z step.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" },
                        "label": { "type": "string" },
                        "layer_id": { "type": "integer", "minimum": 1 },
                        "frame_id": { "type": "integer", "minimum": 1 },
                        "edits": { "type": "array" }
                    }),
                    &["doc_id", "edits"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.layer_mutate",
                "Add, remove, or update layer properties.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" },
                        "op": { "type": "string" }
                    }),
                    &["doc_id", "op"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.frame_mutate",
                "Add, remove, or update timeline frame durations.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" },
                        "op": { "type": "string" }
                    }),
                    &["doc_id", "op"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.palette_set",
                "Set a palette entry color on an active document.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" },
                        "index": { "type": "integer", "minimum": 0, "maximum": 255 },
                        "rgba": { "type": "array" }
                    }),
                    &["doc_id", "index", "rgba"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.noise_generate",
                "Generate a deterministic pure-integer toroidal biome texture into a cel.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" },
                        "preset": { "type": "string" },
                        "seed": { "type": "integer", "minimum": 0 }
                    }),
                    &["doc_id", "preset", "seed"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.undo",
                "Undo the latest atomic batch on a document.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" }
                    }),
                    &["doc_id"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.redo",
                "Redo the latest undone batch on a document.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" }
                    }),
                    &["doc_id"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.lock_engage",
                "Engage Instant Human Takeover Lock (human actor only).",
                obj_schema(
                    json!({
                        "actor": { "type": "string" },
                        "reason": { "type": "string" }
                    }),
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
                "pixel.export_workspace",
                "Atomically export a document (.opix or .png) strictly inside allowed workspace roots.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" },
                        "path": { "type": "string" },
                        "format": { "type": "string", "enum": ["opix", "png"] }
                    }),
                    &["doc_id", "path"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.read_region",
                "Read a bounded rectangular pixel region and deterministic BLAKE3 digest.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "layer_id": { "type": "integer", "minimum": 1 },
                        "frame_id": { "type": "integer", "minimum": 1 },
                        "x": { "type": "integer", "minimum": 0 },
                        "y": { "type": "integer", "minimum": 0 },
                        "w": { "type": "integer", "minimum": 1, "maximum": 64 },
                        "h": { "type": "integer", "minimum": 1, "maximum": 64 }
                    }),
                    &["doc_id", "x", "y", "w", "h"],
                ),
                RiskTier::ReadOnly,
                false,
            ),
            cmd(
                "pixel.undo_redo",
                "Undo or redo the latest atomic batch on a document.",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" },
                        "op": { "type": "string", "enum": ["undo", "redo"] }
                    }),
                    &["doc_id", "op"],
                ),
                RiskTier::Write,
                false,
            ),
            cmd(
                "pixel.baseline_overwrite",
                "Overwrite a golden sprite/texture baseline (requires Pillar 5 Micro-Approval Card).",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" },
                        "path": { "type": "string" },
                        "format": { "type": "string", "enum": ["opix", "png"] },
                        "approval_token": { "type": "string" }
                    }),
                    &["doc_id", "path"],
                ),
                RiskTier::Privileged,
                true,
            ),
            cmd(
                "pixel.export_outside_workspace",
                "Export a document outside configured workspace roots (requires Pillar 5 Micro-Approval Card).",
                obj_schema(
                    json!({
                        "doc_id": { "type": "string" },
                        "actor": { "type": "string" },
                        "path": { "type": "string" },
                        "format": { "type": "string", "enum": ["opix", "png"] },
                        "approval_token": { "type": "string" }
                    }),
                    &["doc_id", "path"],
                ),
                RiskTier::Privileged,
                true,
            ),
            cmd(
                "pixel.config_write",
                "Write validated ~/.config/owo/pixel.toml configuration (requires Pillar 5 Micro-Approval Card).",
                obj_schema(
                    json!({
                        "actor": { "type": "string" },
                        "config_toml": { "type": "string" },
                        "path": { "type": "string" },
                        "approval_token": { "type": "string" }
                    }),
                    &["config_toml"],
                ),
                RiskTier::Privileged,
                true,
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
                    json!({
                        "approval_id": { "type": "string" },
                        "actor": { "type": "string" }
                    }),
                    &["approval_id"],
                ),
                RiskTier::Privileged,
                false,
            ),
            cmd(
                "pixel.approval_deny",
                "Deny a pending Pillar 5 Micro-Approval Card (human actor only).",
                obj_schema(
                    json!({
                        "approval_id": { "type": "string" },
                        "actor": { "type": "string" }
                    }),
                    &["approval_id"],
                ),
                RiskTier::Privileged,
                false,
            ),
        ],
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
