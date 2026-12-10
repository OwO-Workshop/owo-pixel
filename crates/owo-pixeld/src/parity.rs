//! Single source of truth for strict 1:1 parity between CLI (`bin/owo pixel`),
//! MCP (`owo mcp --service pixel` / `owo_pixel_*`), and `owo-ctl/v1` daemon commands.
//!
//! Keeping CLI subcommands, MCP wire tool names, risk tiers, approval gates, and JSON input
//! schemas in one static table makes CLI/MCP drift unrepresentable by construction.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Capability tier for a canonical OwO Pixel tool (CHARTER.md Pillar 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolTier {
    ReadOnly,
    WorkspaceWrite,
    PromptUser,
}

/// Canonical 1:1 parity descriptor binding CLI, MCP, and `owo-ctl/v1`.
#[derive(Debug, Clone, Copy)]
pub struct ParityToolSpec {
    /// Canonical snake_case tool identifier (e.g. `"read_region"`).
    pub id: &'static str,
    /// Canonical CLI subcommand under `owo pixel <subcommand>` (kebab-case, e.g. `"read-region"`).
    pub cli_subcommand: &'static str,
    /// Canonical MCP wire tool name (`owo_pixel_<id>`, e.g. `"owo_pixel_read_region"`).
    pub mcp_tool: &'static str,
    /// Authoritative `owo-ctl/v1` daemon command name (`pixel.<action>`).
    pub ctl_command: &'static str,
    /// Pillar 5 capability tier.
    pub tier: ToolTier,
    /// Default Pillar 5 approval requirement (`false` under Start-Free Default; overridden by live `ApprovalRequirements`).
    pub requires_approval: bool,
    /// Human-readable description shared across CLI help, MCP `tools/list`, and `abilities.get`.
    pub description: &'static str,
}

impl ParityToolSpec {
    /// Build the canonical JSON Schema object shared by MCP `tools/list`, CLI validation,
    /// and `owo-ctl/v1` `abilities.get`.
    #[must_use]
    pub fn input_schema(&self) -> Map<String, Value> {
        match self.id {
            "inspect" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 }
                }),
                &["doc_id"],
            ),
            "doc_list" => obj_schema(json!({}), &[]),
            "layer_list" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 }
                }),
                &["doc_id"],
            ),
            "palette_get" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 }
                }),
                &["doc_id"],
            ),
            "history_list" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 }
                }),
                &["doc_id"],
            ),
            "lock_status" => obj_schema(json!({}), &[]),
            "approval_list" => obj_schema(json!({}), &[]),
            "read_region" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "layer_id": { "type": "integer", "minimum": 1 },
                    "frame_id": { "type": "integer", "minimum": 1 },
                    "x": { "type": "integer", "minimum": 0 },
                    "y": { "type": "integer", "minimum": 0 },
                    "w": { "type": "integer", "minimum": 1, "maximum": 64 },
                    "h": { "type": "integer", "minimum": 1, "maximum": 64 }
                }),
                &["doc_id", "x", "y", "w", "h"],
            ),
            "list_presets" => obj_schema(json!({}), &[]),
            "render_preview" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "frame_index": { "type": "integer", "minimum": 0 }
                }),
                &["doc_id"],
            ),
            "new" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "width": { "type": "integer", "minimum": 8, "maximum": 2048 },
                    "height": { "type": "integer", "minimum": 8, "maximum": 2048 },
                    "color_mode": { "type": "string", "enum": ["rgba32", "indexed4", "indexed8"] },
                    "actor": { "type": "string" },
                    "approval_token": { "type": "string" }
                }),
                &["width", "height"],
            ),
            "open" => obj_schema(
                json!({
                    "path": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "format": { "type": "string", "enum": ["opix", "aseprite"] },
                    "actor": { "type": "string" },
                    "approval_token": { "type": "string" }
                }),
                &["path"],
            ),
            "save" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "path": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "actor": { "type": "string" },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "path"],
            ),
            "resize" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "width": { "type": "integer", "minimum": 8, "maximum": 2048 },
                    "height": { "type": "integer", "minimum": 8, "maximum": 2048 },
                    "preserve_pixels": { "type": "boolean" },
                    "actor": { "type": "string" },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "width", "height"],
            ),
            "close" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id"],
            ),
            "set_wrap" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "wrap_x": { "type": "boolean" },
                    "wrap_y": { "type": "boolean" },
                    "actor": { "type": "string" },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "wrap_x", "wrap_y"],
            ),
            "draw_tool" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "label": { "type": "string", "maxLength": 128 },
                    "op": { "type": "string", "enum": ["pencil", "eraser", "line", "rect", "ellipse", "flood_fill"] },
                    "layer_id": { "type": "integer", "minimum": 1 },
                    "frame_id": { "type": "integer", "minimum": 1 },
                    "points": { "type": "array", "minItems": 1, "maxItems": 4096 },
                    "pixel_perfect": { "type": "boolean" },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "x0": { "type": "integer" },
                    "y0": { "type": "integer" },
                    "x1": { "type": "integer" },
                    "y1": { "type": "integer" },
                    "shape_mode": { "type": "string", "enum": ["outline", "filled"] },
                    "connectivity": { "type": "integer", "enum": [4, 8] },
                    "tolerance": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "rgba": { "type": "array", "minItems": 4, "maxItems": 4 },
                    "index": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "mirror_mode": { "type": "string", "enum": ["none", "x", "y", "quad"] },
                    "dither_mode": { "type": "string", "enum": ["none", "bayer2x2", "bayer4x4", "bayer8x8"] },
                    "dither_density": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "secondary_rgba": { "type": "array", "minItems": 4, "maxItems": 4 },
                    "secondary_index": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "op"],
            ),
            "cel_op" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "op": { "type": "string", "enum": ["put", "remove", "link", "unlink", "set_opacity", "trim"] },
                    "layer_id": { "type": "integer", "minimum": 1 },
                    "frame_id": { "type": "integer", "minimum": 1 },
                    "src_frame_id": { "type": "integer", "minimum": 1 },
                    "dst_frame_id": { "type": "integer", "minimum": 1 },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "w": { "type": "integer", "minimum": 1, "maximum": 64 },
                    "h": { "type": "integer", "minimum": 1, "maximum": 64 },
                    "pixels": { "type": "array", "minItems": 1, "maxItems": 4096 },
                    "opacity": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "op"],
            ),
            "transform_cel" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "op": { "type": "string", "enum": ["flip", "rotate90", "tile_offset"] },
                    "layer_id": { "type": "integer", "minimum": 1 },
                    "frame_id": { "type": "integer", "minimum": 1 },
                    "axis": { "type": "string", "enum": ["horizontal", "vertical"] },
                    "rotation": { "type": "string", "enum": ["cw90", "ccw90", "rot180"] },
                    "dx": { "type": "integer" },
                    "dy": { "type": "integer" },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "op"],
            ),
            "draw" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "label": { "type": "string", "maxLength": 128 },
                    "layer_id": { "type": "integer", "minimum": 1 },
                    "frame_id": { "type": "integer", "minimum": 1 },
                    "edits": { "type": "array", "minItems": 1, "maxItems": 4096 },
                    "mirror_mode": { "type": "string", "enum": ["none", "x", "y", "quad"] },
                    "dither_mode": { "type": "string", "enum": ["none", "bayer2x2", "bayer4x4", "bayer8x8"] },
                    "dither_density": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "secondary_rgba": { "type": "array", "minItems": 4, "maxItems": 4 },
                    "secondary_index": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "tile_wrap": { "type": "boolean" },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "edits"],
            ),
            "selection_op" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "op": { "type": "string", "enum": ["marquee", "lasso", "wand", "select_all", "clear", "invert"] },
                    "mode": { "type": "string", "enum": ["replace", "add", "subtract", "intersect"] },
                    "wrap": { "type": "boolean" },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "w": { "type": "integer", "minimum": 1 },
                    "h": { "type": "integer", "minimum": 1 },
                    "vertices": { "type": "array", "minItems": 3, "maxItems": 4096 },
                    "layer_id": { "type": "integer", "minimum": 1 },
                    "frame_id": { "type": "integer", "minimum": 1 },
                    "contiguous": { "type": "boolean" },
                    "tolerance": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "connectivity": { "type": "integer", "enum": [4, 8] },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "op"],
            ),
            "layer_op" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "op": { "type": "string", "enum": ["add", "remove", "reorder", "set_visible", "set_locked", "set_opacity", "set_blend_mode", "rename"] },
                    "name": { "type": "string", "minLength": 1, "maxLength": 256 },
                    "kind": { "type": "string", "enum": ["image", "group"] },
                    "layer_id": { "type": "integer", "minimum": 1 },
                    "parent_id": { "type": "integer", "minimum": 1 },
                    "index": { "type": "integer", "minimum": 0 },
                    "visible": { "type": "boolean" },
                    "locked": { "type": "boolean" },
                    "opacity": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "blend_mode": { "type": "string", "enum": ["normal", "multiply", "screen", "overlay", "add", "subtract"] },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "op"],
            ),
            "timeline_op" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "op": { "type": "string", "enum": ["add", "insert", "remove", "reorder", "duplicate", "set_duration", "add_tag", "remove_tag"] },
                    "index": { "type": "integer", "minimum": 0 },
                    "from_index": { "type": "integer", "minimum": 0 },
                    "to_index": { "type": "integer", "minimum": 0 },
                    "duration_ms": { "type": "integer", "minimum": 1 },
                    "name": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "from_frame": { "type": "integer", "minimum": 0 },
                    "to_frame": { "type": "integer", "minimum": 0 },
                    "direction": { "type": "string", "enum": ["forward", "reverse", "ping_pong", "pingpong"] },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "op"],
            ),
            "palette_op" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "op": { "type": "string", "enum": ["set_entry", "set_palette", "swap", "remap", "quantize"] },
                    "index": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "rgba": { "type": "array", "minItems": 4, "maxItems": 4 },
                    "entries": { "type": "array", "minItems": 1, "maxItems": 256 },
                    "index_a": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "index_b": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "remap_pixels": { "type": "boolean" },
                    "mapping": { "type": "array", "minItems": 1, "maxItems": 256 },
                    "dither": { "type": "string", "enum": ["none", "bayer2x2", "bayer4x4", "bayer8x8"] },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id"],
            ),
            "procgen" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "preset": { "type": "string" },
                    "seed": { "type": "integer", "minimum": 0 },
                    "layer_id": { "type": "integer", "minimum": 1 },
                    "frame_id": { "type": "integer", "minimum": 1 },
                    "dither": { "type": "string", "enum": ["none", "bayer2x2", "bayer4x4", "bayer8x8"] },
                    "clut_bits": { "type": "integer", "enum": [4, 8] },
                    "palette": { "type": "array", "minItems": 1, "maxItems": 256 },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "preset", "seed"],
            ),
            "undo_redo" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "op": { "type": "string", "enum": ["undo", "redo"] },
                    "batch_id": { "type": "integer", "minimum": 0 },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "op"],
            ),
            "export" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "path": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "format": { "type": "string", "enum": ["opix", "png", "gif", "json", "aseprite", "owo_mux_ambient"] },
                    "preset": { "type": "string", "enum": ["opix", "owo_engine_clut", "owo_buddy", "sprite_sheet", "aseprite", "owo_mux_ambient"] },
                    "width": { "type": "integer", "minimum": 1, "maximum": 2048 },
                    "height": { "type": "integer", "minimum": 1, "maximum": 2048 },
                    "clut_bits": { "type": "integer", "enum": [4, 8] },
                    "emit_clut_json": { "type": "boolean" },
                    "max_opaque_colors": { "type": "integer", "minimum": 1, "maximum": 256 },
                    "poses": { "type": "integer", "minimum": 1, "maximum": 64 },
                    "frames_per_pose": { "type": "integer", "minimum": 1, "maximum": 256 },
                    "frame_index": { "type": "integer", "minimum": 0 },
                    "id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "label": { "type": "string", "minLength": 1, "maxLength": 128 },
                    "fps": { "type": "integer", "minimum": 1, "maximum": 60 },
                    "tag": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "loop": { "type": "boolean" },
                    "gif_preview": { "type": "boolean" },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "path"],
            ),
            "baseline_overwrite" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "path": { "type": "string", "minLength": 2, "maxLength": 512 },
                    "format": { "type": "string", "enum": ["opix", "png"] },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "path"],
            ),
            "export_outside_workspace" => obj_schema(
                json!({
                    "doc_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "actor": { "type": "string" },
                    "path": { "type": "string", "minLength": 2, "maxLength": 512 },
                    "format": { "type": "string", "enum": ["opix", "png"] },
                    "approval_token": { "type": "string" }
                }),
                &["doc_id", "path"],
            ),
            "config_write" => obj_schema(
                json!({
                    "actor": { "type": "string" },
                    "config_toml": { "type": "string", "minLength": 1, "maxLength": 65536 },
                    "path": { "type": "string", "minLength": 2, "maxLength": 512 },
                    "approval_token": { "type": "string" }
                }),
                &["config_toml"],
            ),
            _ => obj_schema(json!({}), &[]),
        }
    }

    /// Build a structured non-empty JSON output schema for `owo-ctl` `abilities.get`.
    #[must_use]
    pub fn output_schema(&self) -> Map<String, Value> {
        let props = match self.id {
            "inspect" => json!({
                "doc_id": { "type": "string" },
                "width": { "type": "integer" },
                "height": { "type": "integer" },
                "color_mode": { "type": "string" },
                "revision": { "type": "integer" },
                "layer_count": { "type": "integer" },
                "frame_count": { "type": "integer" },
                "undo_len": { "type": "integer" },
                "redo_len": { "type": "integer" }
            }),
            "doc_list" => json!({
                "documents": { "type": "array" },
                "count": { "type": "integer" },
                "max_open_documents": { "type": "integer" }
            }),
            "read_region" => json!({
                "doc_id": { "type": "string" },
                "layer_id": { "type": "integer" },
                "frame_id": { "type": "integer" },
                "pixels": { "type": "array" },
                "region_blake3": { "type": "string" }
            }),
            "list_presets" => json!({
                "biomes": { "type": "array" },
                "clut_presets": { "type": "array" },
                "buddy_presets": { "type": "array" },
                "ambient_presets": { "type": "array" }
            }),
            "render_preview" => json!({
                "doc_id": { "type": "string" },
                "frame_id": { "type": "integer" },
                "width": { "type": "integer" },
                "height": { "type": "integer" },
                "mime_type": { "type": "string" },
                "png_bytes": { "type": "integer" },
                "png_blake3": { "type": "string" },
                "png_base64": { "type": ["string", "null"] }
            }),
            "layer_list" => json!({
                "doc_id": { "type": "string" },
                "layers": { "type": "array" }
            }),
            "palette_get" => json!({
                "doc_id": { "type": "string" },
                "color_mode": { "type": "string" },
                "entries": { "type": "array" }
            }),
            "history_list" => json!({
                "doc_id": { "type": "string" },
                "revision": { "type": "integer" },
                "undo": { "type": "array" },
                "redo": { "type": "array" }
            }),
            "lock_status" => json!({
                "active": { "type": "boolean" },
                "idle_release_secs": { "type": "integer" }
            }),
            "approval_list" => json!({
                "approvals": { "type": "array" }
            }),
            "new" | "open" | "resize" => json!({
                "doc_id": { "type": "string" },
                "width": { "type": "integer" },
                "height": { "type": "integer" },
                "revision": { "type": "integer" }
            }),
            "save" | "export" | "baseline_overwrite" | "export_outside_workspace" => json!({
                "doc_id": { "type": "string" },
                "path": { "type": "string" },
                "revision": { "type": "integer" }
            }),
            "close" => json!({
                "doc_id": { "type": "string" },
                "closed": { "type": "boolean" },
                "open_documents": { "type": "integer" }
            }),
            "config_write" => json!({
                "path": { "type": "string" },
                "after_blake3": { "type": "string" }
            }),
            _ => json!({
                "doc_id": { "type": "string" },
                "revision": { "type": "integer" }
            }),
        };
        let mut map = Map::new();
        map.insert("type".into(), Value::String("object".into()));
        map.insert("properties".into(), props);
        map
    }
}

/// Complete canonical 1:1 CLI <-> MCP parity table for OwO Pixel (`PIX-11` / `#45`).
pub const PARITY_TOOLS: &[ParityToolSpec] = &[
    // --- Read-Only (10) ---
    ParityToolSpec {
        id: "inspect",
        cli_subcommand: "inspect",
        mcp_tool: "owo_pixel_inspect",
        ctl_command: "pixel.doc_inspect",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "Inspect active document metadata, bounds, layers, frames, and history counts.",
    },
    ParityToolSpec {
        id: "doc_list",
        cli_subcommand: "doc-list",
        mcp_tool: "owo_pixel_doc_list",
        ctl_command: "pixel.doc_list",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "List all open pixel documents and remaining document slot capacity.",
    },
    ParityToolSpec {
        id: "read_region",
        cli_subcommand: "read-region",
        mcp_tool: "owo_pixel_read_region",
        ctl_command: "pixel.read_region",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "Read a bounded rectangular pixel region and its deterministic BLAKE3 digest.",
    },
    ParityToolSpec {
        id: "list_presets",
        cli_subcommand: "list-presets",
        mcp_tool: "owo_pixel_list_presets",
        ctl_command: "pixel.preset_list",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "List built-in toroidal biome, OwO Engine CLUT, OwO Buddy, and OwO Mux Ambient presets.",
    },
    ParityToolSpec {
        id: "render_preview",
        cli_subcommand: "render-preview",
        mcp_tool: "owo_pixel_render_preview",
        ctl_command: "pixel.frame_render",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "Render a composite frame PNG preview (base64 PNG image + BLAKE3 digest and dimensions).",
    },
    ParityToolSpec {
        id: "layer_list",
        cli_subcommand: "layer-list",
        mcp_tool: "owo_pixel_layer_list",
        ctl_command: "pixel.layer_list",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "List all layers (including nested group hierarchy) in an active pixel document.",
    },
    ParityToolSpec {
        id: "palette_get",
        cli_subcommand: "palette-get",
        mcp_tool: "owo_pixel_palette_get",
        ctl_command: "pixel.palette_get",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "Return the active CLUT/RGBA palette entries for a document.",
    },
    ParityToolSpec {
        id: "history_list",
        cli_subcommand: "history-list",
        mcp_tool: "owo_pixel_history_list",
        ctl_command: "pixel.history_list",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "List bounded undo/redo batch entries for a document.",
    },
    ParityToolSpec {
        id: "lock_status",
        cli_subcommand: "lock-status",
        mcp_tool: "owo_pixel_lock_status",
        ctl_command: "pixel.lock_status",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "Inspect Instant Human Takeover Lock state (read-only).",
    },
    ParityToolSpec {
        id: "approval_list",
        cli_subcommand: "approval-list",
        mcp_tool: "owo_pixel_approval_list",
        ctl_command: "pixel.approval_list",
        tier: ToolTier::ReadOnly,
        requires_approval: false,
        description: "List staged Pillar 5 Micro-Approval Cards (read-only, tokens redacted).",
    },
    // --- Workspace Write (17) ---
    ParityToolSpec {
        id: "new",
        cli_subcommand: "new",
        mcp_tool: "owo_pixel_new",
        ctl_command: "pixel.doc_create",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Create a new bounded pixel document.",
    },
    ParityToolSpec {
        id: "open",
        cli_subcommand: "open",
        mcp_tool: "owo_pixel_open",
        ctl_command: "pixel.doc_open",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Open or import a confined workspace .opix or .aseprite file into an active document session.",
    },
    ParityToolSpec {
        id: "save",
        cli_subcommand: "save",
        mcp_tool: "owo_pixel_save",
        ctl_command: "pixel.doc_save",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Atomically save an active document to a confined workspace .opix path.",
    },
    ParityToolSpec {
        id: "resize",
        cli_subcommand: "resize",
        mcp_tool: "owo_pixel_resize",
        ctl_command: "pixel.doc_resize",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Resize an active document to deterministic integer dimensions (preserving pixels when requested).",
    },
    ParityToolSpec {
        id: "close",
        cli_subcommand: "close",
        mcp_tool: "owo_pixel_close",
        ctl_command: "pixel.doc_close",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Close an open document and release its daemon slot.",
    },
    ParityToolSpec {
        id: "set_wrap",
        cli_subcommand: "set-wrap",
        mcp_tool: "owo_pixel_set_wrap",
        ctl_command: "pixel.set_wrap",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Configure toroidal wrap_x / wrap_y flags on an active document.",
    },
    ParityToolSpec {
        id: "draw",
        cli_subcommand: "draw",
        mcp_tool: "owo_pixel_draw",
        ctl_command: "pixel.paint_batch",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Apply an atomic actor-attributed paint batch with optional symmetry, Bayer dither, tile-wrap, and selection clipping.",
    },
    ParityToolSpec {
        id: "draw_tool",
        cli_subcommand: "draw-tool",
        mcp_tool: "owo_pixel_draw_tool",
        ctl_command: "pixel.draw_tool",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Run deterministic drawing primitives (pencil, eraser, line, rect, ellipse, flood_fill) with symmetry, dither, and selection clipping.",
    },
    ParityToolSpec {
        id: "cel_op",
        cli_subcommand: "cel-op",
        mcp_tool: "owo_pixel_cel_op",
        ctl_command: "pixel.cel_op",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Put, remove, link, unlink, trim, or adjust opacity on a layer/frame cel.",
    },
    ParityToolSpec {
        id: "transform_cel",
        cli_subcommand: "transform-cel",
        mcp_tool: "owo_pixel_transform_cel",
        ctl_command: "pixel.transform_cel",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Apply lossless integer cel transforms (flip, rotate90, tile_offset) clipped to any active selection.",
    },
    ParityToolSpec {
        id: "selection_op",
        cli_subcommand: "selection-op",
        mcp_tool: "owo_pixel_selection_op",
        ctl_command: "pixel.selection_op",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Set or mutate the active 1-bit selection mask (marquee, lasso, magic wand, select_all, clear, invert).",
    },
    ParityToolSpec {
        id: "layer_op",
        cli_subcommand: "layer-op",
        mcp_tool: "owo_pixel_layer_op",
        ctl_command: "pixel.layer_mutate",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Add, remove, or update layer properties on an active document.",
    },
    ParityToolSpec {
        id: "timeline_op",
        cli_subcommand: "timeline-op",
        mcp_tool: "owo_pixel_timeline_op",
        ctl_command: "pixel.frame_mutate",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Add, remove, or update animation timeline frames, durations, and loop tags.",
    },
    ParityToolSpec {
        id: "palette_op",
        cli_subcommand: "palette-op",
        mcp_tool: "owo_pixel_palette_op",
        ctl_command: "pixel.palette_set",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Set a CLUT/RGBA palette entry on an active document.",
    },
    ParityToolSpec {
        id: "procgen",
        cli_subcommand: "procgen",
        mcp_tool: "owo_pixel_procgen",
        ctl_command: "pixel.noise_generate",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Generate a deterministic pure-integer toroidal biome texture into a cel.",
    },
    ParityToolSpec {
        id: "undo_redo",
        cli_subcommand: "undo-redo",
        mcp_tool: "owo_pixel_undo_redo",
        ctl_command: "pixel.undo_redo",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Undo or redo the latest atomic batch on a document.",
    },
    ParityToolSpec {
        id: "export",
        cli_subcommand: "export",
        mcp_tool: "owo_pixel_export",
        ctl_command: "pixel.export_workspace",
        tier: ToolTier::WorkspaceWrite,
        requires_approval: false,
        description: "Atomically export a document (.opix, .png, .gif, .json, .aseprite, owo_engine_clut, owo_buddy, sprite_sheet, or owo_mux_ambient) strictly inside allowed workspace roots.",
    },
    // --- Privileged (opt-in Pillar 5 prompt-user Micro-Approval Cards) (3) ---
    ParityToolSpec {
        id: "baseline_overwrite",
        cli_subcommand: "baseline-overwrite",
        mcp_tool: "owo_pixel_baseline_overwrite",
        ctl_command: "pixel.baseline_overwrite",
        tier: ToolTier::PromptUser,
        requires_approval: false,
        description: "Overwrite a golden sprite/texture baseline (opt-in Pillar 5 Micro-Approval Card when configured).",
    },
    ParityToolSpec {
        id: "export_outside_workspace",
        cli_subcommand: "export-outside-workspace",
        mcp_tool: "owo_pixel_export_outside_workspace",
        ctl_command: "pixel.export_outside_workspace",
        tier: ToolTier::PromptUser,
        requires_approval: false,
        description: "Export a document outside configured workspace roots (opt-in Pillar 5 Micro-Approval Card when configured).",
    },
    ParityToolSpec {
        id: "config_write",
        cli_subcommand: "config-write",
        mcp_tool: "owo_pixel_config_write",
        ctl_command: "pixel.config_write",
        tier: ToolTier::PromptUser,
        requires_approval: false,
        description: "Write validated ~/.config/owo/pixel.toml configuration (opt-in Pillar 5 Micro-Approval Card when configured).",
    },
];

/// Lookup a tool by exact MCP wire name (`owo_pixel_*`).
#[must_use]
pub fn find_by_mcp_name(name: &str) -> Option<&'static ParityToolSpec> {
    PARITY_TOOLS.iter().find(|t| t.mcp_tool == name)
}

/// Lookup a tool by CLI subcommand (accepting both canonical kebab-case and snake_case IDs).
#[must_use]
pub fn find_by_cli_subcommand(sub: &str) -> Option<&'static ParityToolSpec> {
    PARITY_TOOLS
        .iter()
        .find(|t| t.cli_subcommand == sub || t.id == sub)
}

/// Lookup a tool by `owo-ctl/v1` daemon command name (`pixel.<action>`).
#[must_use]
pub fn find_by_ctl_command(cmd: &str) -> Option<&'static ParityToolSpec> {
    PARITY_TOOLS.iter().find(|t| t.ctl_command == cmd)
}

/// Verify structural 1:1 bijection invariants across [`PARITY_TOOLS`].
pub fn verify_parity_invariants() -> Result<(), String> {
    use std::collections::BTreeSet;

    let mut ids = BTreeSet::new();
    let mut clis = BTreeSet::new();
    let mut mcps = BTreeSet::new();
    let mut ctls = BTreeSet::new();

    for spec in PARITY_TOOLS {
        if !ids.insert(spec.id) {
            return Err(format!("duplicate parity id: {}", spec.id));
        }
        if !clis.insert(spec.cli_subcommand) {
            return Err(format!("duplicate cli subcommand: {}", spec.cli_subcommand));
        }
        if !mcps.insert(spec.mcp_tool) {
            return Err(format!("duplicate mcp tool: {}", spec.mcp_tool));
        }
        if !ctls.insert(spec.ctl_command) {
            return Err(format!("duplicate ctl command: {}", spec.ctl_command));
        }
        let expected_mcp = format!("owo_pixel_{}", spec.id);
        if spec.mcp_tool != expected_mcp {
            return Err(format!(
                "mcp tool '{}' does not match expected '{expected_mcp}'",
                spec.mcp_tool
            ));
        }
        if !spec.ctl_command.starts_with("pixel.") {
            return Err(format!(
                "ctl command '{}' must start with 'pixel.'",
                spec.ctl_command
            ));
        }
        if spec.requires_approval {
            return Err(format!(
                "tool '{}' must default requires_approval=false under Start-Free Default",
                spec.id
            ));
        }
        let schema = spec.input_schema();
        if schema.get("type").and_then(Value::as_str) != Some("object") {
            return Err(format!("tool '{}' schema missing type=object", spec.id));
        }
        if schema.get("additionalProperties").and_then(Value::as_bool) != Some(false) {
            return Err(format!(
                "tool '{}' schema must enforce additionalProperties=false",
                spec.id
            ));
        }
    }
    Ok(())
}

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
