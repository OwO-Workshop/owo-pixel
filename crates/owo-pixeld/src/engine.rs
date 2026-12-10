//! Authoritative document session manager, `PixelEvent` / `DirtyRect` event builder,
//! confined workspace exporter, and deterministic transcript replay engine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use owo_pixel_core::{
    ActorId, BayerMatrix as CoreBayerMatrix, BlendMode, BrushFill, CanvasSize, ColorMode,
    CommandBus, Connectivity, DirtyRect, Document, FlipAxis, FrameId, Indexed4Buffer,
    Indexed8Buffer, LayerId, LayerKind, MAX_CANVAS_DIM, MirrorMode, Palette, PixelBuffer,
    PixelCommand, PixelEdit, PixelEvent, PixelEventKind, PixelValue, Rgba8, Rgba32Buffer, Rotate90,
    SelectionMask, SelectionOp, ShapeFillMode, TagDirection, ToolOptions,
};
use owo_pixel_io::{
    AsepriteDecodeLimits, AsepriteJsonOptions, ClutExportOptions, GifExportOptions, GifLoopCount,
    OWO_BUDDY_FRAMES_PER_POSE, OWO_BUDDY_LOGICAL_SIZE, OWO_BUDDY_MAX_COLORS_PER_FRAME,
    OWO_BUDDY_POSE_COUNT, OWO_MUX_AMBIENT_DEFAULT_FPS, OpixDecodeLimits, OpixMetadata,
    OwoBuddyOptions, OwoMuxAmbientOptions, SpriteSheetLayout, encode_document, encode_frame_png,
    encode_opix, encode_owo_engine_clut, export_aseprite_spritesheet_atomic, export_gif_atomic,
    export_owo_buddy_atomic, export_owo_engine_clut_atomic, export_owo_mux_ambient_atomic,
    export_png_atomic, export_spritesheet_png_atomic, load_aseprite, load_opix,
    save_aseprite_atomic, save_opix_atomic, write_atomic,
};
use owo_pixel_procgen::{BayerMatrix, BiomePreset, generate_preset, generate_preset_with_palette};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::abilities::{TOPIC_DIRTY_RECT, TOPIC_DOC_CHANGED, TOPIC_LOCK_CHANGED};
use crate::approvals::ApprovalStore;
use crate::config::PixelConfig;
use crate::error::DaemonError;
use crate::paths::{
    default_config_path, expand_tilde, reject_traversal_or_control, resolve_workspace_path,
};
use crate::policy::ApprovalRequirements;
use crate::takeover::HumanTakeoverLock;

/// Maximum width or height permitted in a single `pixel.read_region` RPC call (`64x64`).
pub const MAX_READ_REGION_DIM: u16 = 64;
/// Maximum existing target file bytes read when computing a `before_blake3` diff preview (`16 MiB`).
const MAX_BEFORE_HASH_BYTES: u64 = 16 * 1024 * 1024;

/// Hard upper bound on simultaneously open documents in a single daemon instance.
pub const MAX_OPEN_DOCUMENTS: usize = 64;
/// Bounded per-document resize undo/redo snapshot cap.
pub const MAX_RESIZE_SNAPSHOTS: usize = 16;
/// Maximum edits permitted inside a single `pixel.paint_batch` RPC call.
pub const MAX_BATCH_EDITS: usize = 4_096;
/// Maximum vertices permitted in a single `pixel.selection_op` lasso polygon.
pub const MAX_LASSO_VERTICES: usize = 4_096;
/// Maximum event payload bytes (`SPEC.md` §6.7: `4 KiB`).
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 4_096;
/// Maximum UTF-8 byte length for user-supplied batch labels and takeover reasons.
pub const MAX_LABEL_OR_REASON_BYTES: usize = 128;
/// Maximum inline base64 PNG bytes returned by `pixel.frame_render` (leaves headroom under the `256 KiB` RPC cap).
pub const MAX_INLINE_PREVIEW_B64_BYTES: usize = 180 * 1024;

/// JSON-serializable dirty rectangle for `owo ui pixel` Canvas2D live mirroring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyRectJson {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl From<DirtyRect> for DirtyRectJson {
    fn from(r: DirtyRect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        }
    }
}

/// Compact (`<= 4 KiB`) live-watchable event fanned out to subscribed `owo ui pixel` clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelEventNotification {
    pub topic: String,
    pub seq: u64,
    pub doc_id: Option<String>,
    pub revision: u64,
    pub actor: String,
    pub batch_id: Option<u64>,
    pub dirty_rect: Option<DirtyRectJson>,
    pub layer_id: Option<u32>,
    pub frame_id: Option<u32>,
    pub kind: String,
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takeover_active: Option<bool>,
}

impl PixelEventNotification {
    /// Convert into a JSON object map verified to fit within the `4 KiB` event cap.
    pub fn to_payload_map(&self) -> Result<Map<String, Value>, DaemonError> {
        let val = serde_json::to_value(self)
            .map_err(|err| DaemonError::InvalidParams(format!("serialize event: {err}")))?;
        let bytes = serde_json::to_vec(&val)
            .map_err(|err| DaemonError::InvalidParams(format!("encode event: {err}")))?;
        if bytes.len() > MAX_EVENT_PAYLOAD_BYTES {
            return Err(DaemonError::FrameTooLarge {
                limit: MAX_EVENT_PAYLOAD_BYTES,
                actual: bytes.len(),
            });
        }
        match val {
            Value::Object(map) => Ok(map),
            _ => Err(DaemonError::InvalidParams(
                "event notification did not serialize to object".into(),
            )),
        }
    }
}

/// Single step in a deterministic `owo-ctl/v1` session transcript (Tier 3 Sim).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptStep {
    pub now_ms: u64,
    pub command: String,
    pub arguments: Map<String, Value>,
    #[serde(default)]
    pub expect_error_code: Option<String>,
}

/// Result of replaying a deterministic `owo-ctl/v1` session transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaySummary {
    pub steps_executed: usize,
    pub expected_rejections: usize,
    pub events_emitted: usize,
    pub state_blake3: String,
}

#[derive(Debug)]
struct ResizeSnapshot {
    bus: CommandBus,
    selection: Option<SelectionMask>,
}

/// Authoritative in-memory document + takeover-lock engine inside `libexec/owo-pixeld`.
#[derive(Debug)]
pub struct PixelEngine {
    config: PixelConfig,
    config_path: Option<PathBuf>,
    allowed_roots: Vec<PathBuf>,
    docs: BTreeMap<String, CommandBus>,
    selections: BTreeMap<String, SelectionMask>,
    resize_undo: BTreeMap<String, Vec<ResizeSnapshot>>,
    resize_redo: BTreeMap<String, Vec<ResizeSnapshot>>,
    takeover: HumanTakeoverLock,
    approvals: ApprovalStore,
    approval_requirements: ApprovalRequirements,
    next_doc_seq: u64,
    event_seq: u64,
}

impl PixelEngine {
    /// Construct a new engine from validated [`PixelConfig`] and resolved workspace roots.
    pub fn new(config: PixelConfig, allowed_roots: Vec<PathBuf>) -> Result<Self, DaemonError> {
        config.validate()?;
        let takeover = HumanTakeoverLock::new(config.takeover_lock.idle_release_secs);
        Ok(Self {
            config,
            config_path: None,
            allowed_roots,
            docs: BTreeMap::new(),
            selections: BTreeMap::new(),
            resize_undo: BTreeMap::new(),
            resize_redo: BTreeMap::new(),
            takeover,
            approvals: ApprovalStore::in_memory(),
            approval_requirements: ApprovalRequirements::default(),
            next_doc_seq: 1,
            event_seq: 1,
        })
    }

    /// Construct a new engine with disk-backed Pillar 5 approval storage and config file target.
    pub fn with_state_and_config_path(
        config: PixelConfig,
        allowed_roots: Vec<PathBuf>,
        state_dir: &Path,
        config_path: Option<PathBuf>,
    ) -> Result<Self, DaemonError> {
        config.validate()?;
        let takeover = HumanTakeoverLock::new(config.takeover_lock.idle_release_secs);
        let approvals = ApprovalStore::with_state_dir(state_dir)?;
        Ok(Self {
            config,
            config_path,
            allowed_roots,
            docs: BTreeMap::new(),
            selections: BTreeMap::new(),
            resize_undo: BTreeMap::new(),
            resize_redo: BTreeMap::new(),
            takeover,
            approvals,
            approval_requirements: ApprovalRequirements::default(),
            next_doc_seq: 1,
            event_seq: 1,
        })
    }

    /// Configure opt-in Pillar 5 Micro-Approval Card requirements derived from `mcp-policy.toml`.
    pub fn set_approval_requirements(&mut self, requirements: ApprovalRequirements) {
        self.approval_requirements = requirements;
    }

    /// Active opt-in Pillar 5 Micro-Approval Card requirements.
    #[must_use]
    pub fn approval_requirements(&self) -> ApprovalRequirements {
        self.approval_requirements
    }

    #[must_use]
    pub fn document_count(&self) -> usize {
        self.docs.len()
    }

    #[must_use]
    pub fn takeover_snapshot(&self) -> crate::takeover::TakeoverStatus {
        self.takeover.snapshot()
    }

    /// Dispatch a namespaced `pixel.<action>` command with deterministic `now_ms`.
    pub fn dispatch_command(
        &mut self,
        command: &str,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        match command {
            "pixel.doc_create" => self.cmd_doc_create(args, now_ms),
            "pixel.doc_list" => self.cmd_doc_list(),
            "pixel.doc_open" => self.cmd_doc_open(args, now_ms),
            "pixel.doc_save" => self.cmd_doc_save(args, now_ms),
            "pixel.doc_resize" => self.cmd_doc_resize(args, now_ms),
            "pixel.doc_close" => self.cmd_doc_close(args, now_ms),
            "pixel.set_wrap" => self.cmd_set_wrap(args, now_ms),
            "pixel.doc_inspect" => self.cmd_doc_inspect(args),
            "pixel.layer_list" => self.cmd_layer_list(args),
            "pixel.palette_get" => self.cmd_palette_get(args),
            "pixel.frame_render" => self.cmd_frame_render(args),
            "pixel.preset_list" => Ok((self.cmd_preset_list(), Vec::new())),
            "pixel.history_list" => self.cmd_history_list(args),
            "pixel.lock_status" => {
                let status = self.takeover.status(now_ms);
                Ok((
                    serde_json::to_value(status).map_err(|err| {
                        DaemonError::InvalidParams(format!("serialize lock status: {err}"))
                    })?,
                    Vec::new(),
                ))
            }
            "pixel.lock_engage" => self.cmd_lock_engage(args, now_ms),
            "pixel.lock_release" => self.cmd_lock_release(args, now_ms),
            "pixel.paint_batch" => self.cmd_paint_batch(args, now_ms),
            "pixel.draw_tool" => self.cmd_draw_tool(args, now_ms),
            "pixel.cel_op" => self.cmd_cel_op(args, now_ms),
            "pixel.transform_cel" => self.cmd_transform_cel(args, now_ms),
            "pixel.selection_op" => self.cmd_selection_op(args, now_ms),
            "pixel.layer_mutate" => self.cmd_layer_mutate(args, now_ms),
            "pixel.frame_mutate" => self.cmd_frame_mutate(args, now_ms),
            "pixel.palette_set" => self.cmd_palette_set(args, now_ms),
            "pixel.noise_generate" => self.cmd_noise_generate(args, now_ms),
            "pixel.undo" => self.cmd_undo_redo(args, now_ms, false),
            "pixel.redo" => self.cmd_undo_redo(args, now_ms, true),
            "pixel.undo_redo" => self.cmd_undo_redo_dispatch(args, now_ms),
            "pixel.export_workspace" => self.cmd_export_workspace(args, now_ms),
            "pixel.read_region" => self.cmd_read_region(args),
            "pixel.baseline_overwrite" => self.cmd_baseline_overwrite(args, now_ms),
            "pixel.export_outside_workspace" => self.cmd_export_outside_workspace(args, now_ms),
            "pixel.config_write" => self.cmd_config_write(args, now_ms),
            "pixel.approval_list" => self.cmd_approval_list(),
            "pixel.approval_confirm" => self.cmd_approval_confirm(args, now_ms),
            "pixel.approval_deny" => self.cmd_approval_deny(args, now_ms),
            "pixel.approved_invoke" => self.cmd_approved_invoke(args, now_ms),
            other => Err(DaemonError::MethodNotFound(other.to_owned())),
        }
    }

    /// Replay a deterministic `owo-ctl/v1` session transcript and return its BLAKE3 state digest.
    pub fn replay_transcript(
        &mut self,
        steps: &[TranscriptStep],
    ) -> Result<ReplaySummary, DaemonError> {
        let mut expected_rejections = 0usize;
        let mut events_emitted = 0usize;

        for (idx, step) in steps.iter().enumerate() {
            match self.dispatch_command(&step.command, &step.arguments, step.now_ms) {
                Ok((_, events)) => {
                    if let Some(ref want_err) = step.expect_error_code {
                        return Err(DaemonError::InvalidParams(format!(
                            "transcript step {idx} ({}) expected error {want_err}, but succeeded",
                            step.command
                        )));
                    }
                    events_emitted += events.len();
                }
                Err(err) => match step.expect_error_code.as_deref() {
                    Some(want) if err.code() == want => {
                        expected_rejections += 1;
                    }
                    Some(want) => {
                        return Err(DaemonError::InvalidParams(format!(
                            "transcript step {idx} ({}) expected error {want}, got {} ({err})",
                            step.command,
                            err.code()
                        )));
                    }
                    None => return Err(err),
                },
            }
        }

        Ok(ReplaySummary {
            steps_executed: steps.len(),
            expected_rejections,
            events_emitted,
            state_blake3: self.state_digest()?,
        })
    }

    /// Compute a deterministic BLAKE3 hex digest over all open documents, revisions, and lock state.
    pub fn state_digest(&self) -> Result<String, DaemonError> {
        let mut hasher = blake3::Hasher::new();
        let lock = self.takeover.snapshot();
        hasher.update(if lock.active {
            b"LOCK:1\n"
        } else {
            b"LOCK:0\n"
        });
        for (doc_id, bus) in &self.docs {
            hasher.update(b"DOC:");
            hasher.update(doc_id.as_bytes());
            hasher.update(b":REV:");
            hasher.update(&bus.revision().to_le_bytes());
            hasher.update(&bus.undo_len().to_le_bytes());
            hasher.update(&bus.redo_len().to_le_bytes());
            let encoded = encode_document(bus.doc())?;
            hasher.update(&(encoded.len() as u64).to_le_bytes());
            hasher.update(&encoded);
            if let Some(mask) = self.selections.get(doc_id)
                && !mask.is_empty()
            {
                hasher.update(b":SEL:");
                hasher.update(&mask.selected_count().to_le_bytes());
                let w = mask.size().width();
                let h = mask.size().height();
                for y in 0..h {
                    for x in 0..w {
                        hasher.update(&[u8::from(mask.contains(x, y))]);
                    }
                }
            }
        }
        Ok(hasher.finalize().to_hex().to_string())
    }

    fn alloc_event_seq(&mut self) -> u64 {
        let seq = self.event_seq;
        self.event_seq = self.event_seq.saturating_add(1);
        seq
    }

    fn cmd_doc_create(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;

        if self.docs.len() >= MAX_OPEN_DOCUMENTS {
            return Err(DaemonError::LimitExceeded {
                kind: "open_documents",
                limit: MAX_OPEN_DOCUMENTS,
                requested: self.docs.len() + 1,
            });
        }

        let width = req_u16(args, "width")?;
        let height = req_u16(args, "height")?;
        let size = CanvasSize::new(width, height).map_err(owo_pixel_core::CoreError::from)?;
        let mode_str = args
            .get("color_mode")
            .and_then(Value::as_str)
            .unwrap_or("rgba32");
        let color_mode = parse_color_mode(mode_str)?;

        let doc_limits = self.config.document_limits()?;
        let hist_limits = self.config.history_limits()?;
        let doc = Document::new_with_limits(size, color_mode, doc_limits)?;
        let first_layer = doc.root_layers().first().copied().map(|id| id.0);
        let first_frame = doc.frames().first().map(|f| f.id.0);
        let bus = CommandBus::new(doc, hist_limits)?;

        let doc_id = match args.get("doc_id").and_then(Value::as_str) {
            Some(id) => {
                validate_doc_id(id)?;
                if self.docs.contains_key(id) {
                    return Err(DaemonError::InvalidParams(format!(
                        "document '{id}' already exists"
                    )));
                }
                id.to_owned()
            }
            None => {
                let seq = self.next_doc_seq;
                self.next_doc_seq = self.next_doc_seq.saturating_add(1);
                format!("doc_{seq}")
            }
        };

        self.docs.insert(doc_id.clone(), bus);
        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
            revision: 0,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: Some(DirtyRectJson {
                x: 0,
                y: 0,
                w: width,
                h: height,
            }),
            layer_id: first_layer,
            frame_id: first_frame,
            kind: "doc_created".to_owned(),
            label: None,
            takeover_active: None,
        };

        Ok((
            json!({
                "doc_id": doc_id,
                "width": width,
                "height": height,
                "color_mode": mode_str,
                "revision": 0,
                "layer_id": first_layer,
                "frame_id": first_frame,
            }),
            vec![notif],
        ))
    }

    fn cmd_doc_list(&self) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let documents: Vec<Value> = self
            .docs
            .iter()
            .map(|(doc_id, bus)| {
                let doc = bus.doc();
                json!({
                    "doc_id": doc_id,
                    "width": doc.size().width(),
                    "height": doc.size().height(),
                    "color_mode": format_color_mode(doc.color_mode()),
                    "revision": bus.revision(),
                    "layer_count": doc.layer_count(),
                    "frame_count": doc.frames().len(),
                })
            })
            .collect();
        Ok((
            json!({
                "documents": documents,
                "count": self.docs.len(),
                "max_open_documents": MAX_OPEN_DOCUMENTS,
            }),
            Vec::new(),
        ))
    }

    fn cmd_doc_close(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let bus = self
            .docs
            .remove(&doc_id)
            .ok_or_else(|| DaemonError::DocumentNotFound(doc_id.clone()))?;
        self.selections.remove(&doc_id);
        self.resize_undo.remove(&doc_id);
        self.resize_redo.remove(&doc_id);
        let revision = bus.revision();
        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
            revision,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: None,
            layer_id: None,
            frame_id: None,
            kind: "doc_closed".to_owned(),
            label: Some("doc_close".to_owned()),
            takeover_active: None,
        };
        Ok((
            json!({
                "doc_id": doc_id,
                "closed": true,
                "open_documents": self.docs.len(),
            }),
            vec![notif],
        ))
    }

    fn cmd_set_wrap(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let wrap_x = req_bool(args, "wrap_x")?;
        let wrap_y = req_bool(args, "wrap_y")?;
        let bus = self.get_doc_mut(&doc_id)?;
        let ev = bus.execute(actor, None, PixelCommand::SetWrap { wrap_x, wrap_y })?;
        let revision = bus.revision();
        let notif = self.build_event_notif(&doc_id, &ev, None, None, Some("set_wrap".into()));
        Ok((
            json!({
                "doc_id": doc_id,
                "wrap_x": wrap_x,
                "wrap_y": wrap_y,
                "revision": revision,
            }),
            vec![notif],
        ))
    }

    fn cmd_doc_inspect(
        &self,
        args: &Map<String, Value>,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let doc_id = req_str(args, "doc_id")?;
        let bus = self.get_doc(doc_id)?;
        let doc = bus.doc();
        Ok((
            json!({
                "doc_id": doc_id,
                "width": doc.size().width(),
                "height": doc.size().height(),
                "color_mode": format_color_mode(doc.color_mode()),
                "revision": bus.revision(),
                "layer_count": doc.layer_count(),
                "frame_count": doc.frames().len(),
                "undo_len": bus.undo_len(),
                "redo_len": bus.redo_len(),
                "open_batch_id": bus.open_batch_id().map(|b| b.0),
            }),
            Vec::new(),
        ))
    }

    fn cmd_layer_list(
        &self,
        args: &Map<String, Value>,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let doc_id = req_str(args, "doc_id")?;
        let bus = self.get_doc(doc_id)?;
        let doc = bus.doc();
        let mut layers = Vec::with_capacity(doc.layer_count());
        collect_layers_recursive(doc, doc.root_layers(), None, &mut layers);
        Ok((json!({ "doc_id": doc_id, "layers": layers }), Vec::new()))
    }

    fn cmd_palette_get(
        &self,
        args: &Map<String, Value>,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let doc_id = req_str(args, "doc_id")?;
        let bus = self.get_doc(doc_id)?;
        let entries: Vec<[u8; 4]> = bus
            .doc()
            .palette()
            .entries()
            .iter()
            .map(|c| [c.r, c.g, c.b, c.a])
            .collect();
        Ok((
            json!({
                "doc_id": doc_id,
                "color_mode": format_color_mode(bus.doc().color_mode()),
                "entries": entries,
            }),
            Vec::new(),
        ))
    }

    fn cmd_frame_render(
        &self,
        args: &Map<String, Value>,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let doc_id = req_str(args, "doc_id")?;
        let bus = self.get_doc(doc_id)?;
        let frame_index = req_u32_default(args, "frame_index", 0)? as usize;
        let doc = bus.doc();
        let frame = doc.frames().get(frame_index).ok_or_else(|| {
            DaemonError::InvalidParams(format!("frame_index {frame_index} out of bounds"))
        })?;
        let png = encode_frame_png(doc, frame_index)?;
        let png_blake3 = blake3::hash(&png).to_hex().to_string();
        let encoded_len = png.len().div_ceil(3).saturating_mul(4);
        let (png_base64, omitted_reason) = if encoded_len <= MAX_INLINE_PREVIEW_B64_BYTES {
            (Value::String(encode_base64_std(&png)), Value::Null)
        } else {
            (Value::Null, Value::String("exceeds_rpc_frame_cap".into()))
        };
        Ok((
            json!({
                "doc_id": doc_id,
                "frame_id": frame.id.0,
                "width": doc.size().width(),
                "height": doc.size().height(),
                "mime_type": "image/png",
                "png_bytes": png.len(),
                "png_blake3": png_blake3,
                "png_base64": png_base64,
                "png_omitted_reason": omitted_reason,
            }),
            Vec::new(),
        ))
    }

    fn cmd_preset_list(&self) -> Value {
        let biomes: Vec<&str> = BiomePreset::ALL.iter().map(|p| p.id()).collect();
        json!({
            "biomes": biomes,
            "procgen_biomes": biomes,
            "clut_presets": ["engine_clut4_64", "engine_clut8_64", "engine_clut4_128", "engine_clut8_128"],
            "buddy_presets": ["owo_buddy_16x16"],
            "ambient_presets": ["owo_mux_ambient"],
            "procgen_dithers": ["none", "bayer2x2", "bayer4x4", "bayer8x8"],
            "procgen_clut_bits": [4, 8],
            "preset_scopes": {
                "biomes": "procgen",
                "clut_presets": "canvas_template",
                "buddy_presets": "canvas_template",
                "ambient_presets": "export_format",
            },
        })
    }

    fn cmd_history_list(
        &self,
        args: &Map<String, Value>,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let doc_id = req_str(args, "doc_id")?;
        let bus = self.get_doc(doc_id)?;
        let undo: Vec<Value> = bus
            .undo_history()
            .into_iter()
            .map(|h| {
                json!({
                    "batch_id": h.batch_id.0,
                    "actor": format_actor(&h.actor),
                    "label": h.label,
                    "command_count": h.command_count,
                    "dirty_rect": h.dirty_rect.map(DirtyRectJson::from),
                })
            })
            .collect();
        let redo: Vec<Value> = bus
            .redo_history()
            .into_iter()
            .map(|h| {
                json!({
                    "batch_id": h.batch_id.0,
                    "actor": format_actor(&h.actor),
                    "label": h.label,
                    "command_count": h.command_count,
                    "dirty_rect": h.dirty_rect.map(DirtyRectJson::from),
                })
            })
            .collect();
        Ok((
            json!({
                "doc_id": doc_id,
                "revision": bus.revision(),
                "undo": undo,
                "redo": redo,
            }),
            Vec::new(),
        ))
    }

    fn cmd_lock_engage(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        let reason = optional_bounded_str(args, "reason", "pointer_down")?;
        let status = self.takeover.engage(&actor, now_ms, &reason)?;
        let notif = PixelEventNotification {
            topic: TOPIC_LOCK_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: None,
            revision: 0,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: None,
            layer_id: None,
            frame_id: None,
            kind: "takeover_engaged".to_owned(),
            label: Some(reason),
            takeover_active: Some(true),
        };
        Ok((
            serde_json::to_value(status).map_err(|err| {
                DaemonError::InvalidParams(format!("serialize lock status: {err}"))
            })?,
            vec![notif],
        ))
    }

    fn cmd_lock_release(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        let status = self.takeover.release(&actor, now_ms)?;
        let notif = PixelEventNotification {
            topic: TOPIC_LOCK_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: None,
            revision: 0,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: None,
            layer_id: None,
            frame_id: None,
            kind: "takeover_released".to_owned(),
            label: None,
            takeover_active: Some(false),
        };
        Ok((
            serde_json::to_value(status).map_err(|err| {
                DaemonError::InvalidParams(format!("serialize lock status: {err}"))
            })?,
            vec![notif],
        ))
    }

    fn cmd_paint_batch(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;

        let doc_id = req_str(args, "doc_id")?.to_owned();
        let label = optional_bounded_str(args, "label", "paint_batch")?;
        let layer_id = LayerId(req_u32_default(args, "layer_id", 1)?);
        let frame_id = FrameId(req_u32_default(args, "frame_id", 1)?);

        let edits_val = args
            .get("edits")
            .and_then(Value::as_array)
            .ok_or_else(|| DaemonError::InvalidParams("edits must be an array".into()))?;
        if edits_val.is_empty() {
            return Err(DaemonError::InvalidParams(
                "edits must contain at least one pixel".into(),
            ));
        }
        if edits_val.len() > MAX_BATCH_EDITS {
            return Err(DaemonError::LimitExceeded {
                kind: "paint_batch_edits",
                limit: MAX_BATCH_EDITS,
                requested: edits_val.len(),
            });
        }

        let (canvas_size, color_mode) = {
            let doc = self.get_doc(&doc_id)?.doc();
            (doc.size(), doc.color_mode())
        };
        let mirror_mode = parse_mirror_mode(args)?;
        let dither_mode = parse_paint_dither_mode(args)?;
        let dither_density = match args.get("dither_density") {
            None => 128u8,
            Some(v) => v
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or_else(|| {
                    DaemonError::InvalidParams("dither_density must be an integer 0..=255".into())
                })?,
        };
        let secondary_value = parse_optional_secondary_value(args, color_mode)?;
        let tile_wrap = match args.get("tile_wrap") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(DaemonError::InvalidParams(
                    "tile_wrap must be a boolean".into(),
                ));
            }
        };

        let active_selection = self
            .selections
            .get(&doc_id)
            .filter(|m| !m.is_empty())
            .cloned();

        let cw = i32::from(canvas_size.width());
        let ch = i32::from(canvas_size.height());
        let mut pixels = Vec::with_capacity(edits_val.len());
        for entry in edits_val {
            let obj = entry
                .as_object()
                .ok_or_else(|| DaemonError::InvalidParams("each edit must be an object".into()))?;
            let x = req_i32(obj, "x")?;
            let y = req_i32(obj, "y")?;
            let primary = parse_pixel_value(obj, color_mode)?;

            for (px, py) in expand_mirror_coords(x, y, cw, ch, mirror_mode, tile_wrap) {
                if !tile_wrap && (px < 0 || py < 0 || px >= cw || py >= ch) {
                    // Preserve fail-closed OutOfBounds when unclipped & no symmetry/wrap,
                    // otherwise skip OOB mirrored coordinates cleanly.
                    if matches!(mirror_mode, MirrorMode::None) && active_selection.is_none() {
                        pixels.push(PixelEdit {
                            x: px,
                            y: py,
                            value: primary,
                        });
                    }
                    continue;
                }
                let ux = px as u16;
                let uy = py as u16;
                if let Some(ref mask) = active_selection
                    && !mask.contains(ux, uy)
                {
                    continue;
                }
                let value = apply_bayer_dither(
                    dither_mode,
                    ux,
                    uy,
                    primary,
                    secondary_value,
                    dither_density,
                    color_mode,
                );
                pixels.push(PixelEdit {
                    x: px,
                    y: py,
                    value,
                });
            }
        }

        let clipped_edits = pixels.len();
        if pixels.is_empty() {
            let revision = self.get_doc(&doc_id)?.revision();
            return Ok((
                json!({
                    "doc_id": doc_id,
                    "batch_id": Value::Null,
                    "revision": revision,
                    "dirty_rect": Value::Null,
                    "clipped_edits": 0,
                }),
                Vec::new(),
            ));
        }

        let bus = self.get_doc_mut(&doc_id)?;
        let (batch_id, _start_ev) = bus.begin_batch(actor.clone(), label.clone())?;
        let apply_res = bus.execute(
            actor.clone(),
            Some(batch_id),
            PixelCommand::PaintPixels {
                layer_id,
                frame_id,
                pixels,
            },
        );
        let commit_ev = match apply_res {
            Ok(_ev) => bus.commit_batch(actor.clone(), batch_id)?,
            Err(err) => {
                let _ = bus.abort_batch(actor, batch_id);
                return Err(DaemonError::Core(err));
            }
        };
        let revision = bus.revision();
        let dirty = commit_ev.dirty_rect.map(DirtyRectJson::from);
        let notif = self.build_event_notif(
            &doc_id,
            &commit_ev,
            Some(layer_id.0),
            Some(frame_id.0),
            Some(label),
        );

        Ok((
            json!({
                "doc_id": doc_id,
                "batch_id": batch_id.0,
                "revision": revision,
                "dirty_rect": dirty,
                "clipped_edits": clipped_edits,
            }),
            vec![notif],
        ))
    }

    fn cmd_draw_tool(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = req_str(args, "op")?;
        let label = optional_bounded_str(args, "label", &format!("draw_tool.{op}"))?;
        let (default_layer, default_frame, color_mode) = {
            let doc = self.get_doc(&doc_id)?.doc();
            (
                doc.root_layers().first().copied().map_or(1, |id| id.0),
                doc.frames().first().map_or(1, |f| f.id.0),
                doc.color_mode(),
            )
        };
        let layer_id = LayerId(req_u32_default(args, "layer_id", default_layer)?);
        let frame_id = FrameId(req_u32_default(args, "frame_id", default_frame)?);
        let mirror = parse_mirror_mode(args)?;
        let selection = self
            .selections
            .get(&doc_id)
            .filter(|m| !m.is_empty())
            .cloned();
        let options = ToolOptions { mirror, selection };

        let cmd = match op {
            "pencil" => {
                let points = parse_points_array(args, "points")?;
                let pixel_perfect = args
                    .get("pixel_perfect")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let fill = parse_brush_fill(args, color_mode)?;
                PixelCommand::DrawPencil {
                    layer_id,
                    frame_id,
                    points,
                    pixel_perfect,
                    fill,
                    options,
                }
            }
            "eraser" => {
                let points = parse_points_array(args, "points")?;
                let pixel_perfect = args
                    .get("pixel_perfect")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                PixelCommand::DrawEraser {
                    layer_id,
                    frame_id,
                    points,
                    pixel_perfect,
                    options,
                }
            }
            "line" => {
                let fill = parse_brush_fill(args, color_mode)?;
                PixelCommand::DrawLine {
                    layer_id,
                    frame_id,
                    x0: req_i32(args, "x0")?,
                    y0: req_i32(args, "y0")?,
                    x1: req_i32(args, "x1")?,
                    y1: req_i32(args, "y1")?,
                    fill,
                    options,
                }
            }
            "rect" => {
                let fill = parse_brush_fill(args, color_mode)?;
                let mode = parse_shape_fill_mode(args)?;
                PixelCommand::DrawRect {
                    layer_id,
                    frame_id,
                    x0: req_i32(args, "x0")?,
                    y0: req_i32(args, "y0")?,
                    x1: req_i32(args, "x1")?,
                    y1: req_i32(args, "y1")?,
                    mode,
                    fill,
                    options,
                }
            }
            "ellipse" => {
                let fill = parse_brush_fill(args, color_mode)?;
                let mode = parse_shape_fill_mode(args)?;
                PixelCommand::DrawEllipse {
                    layer_id,
                    frame_id,
                    x0: req_i32(args, "x0")?,
                    y0: req_i32(args, "y0")?,
                    x1: req_i32(args, "x1")?,
                    y1: req_i32(args, "y1")?,
                    mode,
                    fill,
                    options,
                }
            }
            "flood_fill" => {
                let fill = parse_brush_fill(args, color_mode)?;
                let connectivity = match args.get("connectivity") {
                    None => Connectivity::Four,
                    Some(v) => match v.as_u64() {
                        Some(4) => Connectivity::Four,
                        Some(8) => Connectivity::Eight,
                        _ => {
                            return Err(DaemonError::InvalidParams(
                                "connectivity must be 4 or 8".into(),
                            ));
                        }
                    },
                };
                let tolerance = match args.get("tolerance") {
                    None => 0u8,
                    Some(v) => v
                        .as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or_else(|| {
                            DaemonError::InvalidParams(
                                "tolerance must be an integer 0..=255".into(),
                            )
                        })?,
                };
                PixelCommand::FloodFill {
                    layer_id,
                    frame_id,
                    x: req_i32(args, "x")?,
                    y: req_i32(args, "y")?,
                    connectivity,
                    tolerance,
                    fill,
                    options,
                }
            }
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unknown draw_tool op '{other}' (expected pencil, eraser, line, rect, ellipse, or flood_fill)"
                )));
            }
        };

        let bus = self.get_doc_mut(&doc_id)?;
        let (batch_id, _) = bus.begin_batch(actor.clone(), label.clone())?;
        let apply_res = bus.execute(actor.clone(), Some(batch_id), cmd);
        let commit_ev = match apply_res {
            Ok(_) => bus.commit_batch(actor.clone(), batch_id)?,
            Err(err) => {
                let _ = bus.abort_batch(actor, batch_id);
                return Err(DaemonError::Core(err));
            }
        };
        let revision = bus.revision();
        let dirty = commit_ev.dirty_rect.map(DirtyRectJson::from);
        let notif = self.build_event_notif(
            &doc_id,
            &commit_ev,
            Some(layer_id.0),
            Some(frame_id.0),
            Some(label),
        );
        Ok((
            json!({
                "doc_id": doc_id,
                "op": op,
                "batch_id": batch_id.0,
                "revision": revision,
                "dirty_rect": dirty,
            }),
            vec![notif],
        ))
    }

    fn cmd_cel_op(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = req_str(args, "op")?;
        let (default_layer, default_frame, color_mode) = {
            let doc = self.get_doc(&doc_id)?.doc();
            (
                doc.root_layers().first().copied().map_or(1, |id| id.0),
                doc.frames().first().map_or(1, |f| f.id.0),
                doc.color_mode(),
            )
        };
        let layer_id = LayerId(req_u32_default(args, "layer_id", default_layer)?);
        let frame_id = FrameId(req_u32_default(args, "frame_id", default_frame)?);

        let cmd = match op {
            "put" => {
                let x = args.get("x").and_then(Value::as_i64).unwrap_or(0);
                let y = args.get("y").and_then(Value::as_i64).unwrap_or(0);
                let x = i32::try_from(x)
                    .map_err(|_| DaemonError::InvalidParams("x out of i32 range".into()))?;
                let y = i32::try_from(y)
                    .map_err(|_| DaemonError::InvalidParams("y out of i32 range".into()))?;
                let w = req_u16(args, "w")?;
                let h = req_u16(args, "h")?;
                if w == 0 || h == 0 || w > MAX_READ_REGION_DIM || h > MAX_READ_REGION_DIM {
                    return Err(DaemonError::LimitExceeded {
                        kind: "cel_put_dim",
                        limit: usize::from(MAX_READ_REGION_DIM),
                        requested: usize::from(w.max(h)),
                    });
                }
                let raw_pixels = args
                    .get("pixels")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        DaemonError::InvalidParams("cel_op put requires 'pixels' array".into())
                    })?;
                let expected_len = usize::from(w) * usize::from(h);
                if raw_pixels.len() != expected_len {
                    return Err(DaemonError::InvalidParams(format!(
                        "cel_op put expected {expected_len} pixels for {w}x{h}, got {}",
                        raw_pixels.len()
                    )));
                }
                let buffer = build_cel_buffer_from_json(w, h, color_mode, raw_pixels)?;
                PixelCommand::PutCel {
                    layer_id,
                    frame_id,
                    x,
                    y,
                    buffer,
                }
            }
            "remove" => PixelCommand::RemoveCel { layer_id, frame_id },
            "link" => PixelCommand::LinkCel {
                layer_id,
                src_frame_id: FrameId(req_u32(args, "src_frame_id")?),
                dst_frame_id: FrameId(req_u32(args, "dst_frame_id")?),
            },
            "unlink" => PixelCommand::UnlinkCel { layer_id, frame_id },
            "set_opacity" => PixelCommand::SetCelOpacity {
                layer_id,
                frame_id,
                opacity: req_u8(args, "opacity")?,
            },
            "trim" => PixelCommand::TrimCel { layer_id, frame_id },
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unknown cel_op '{other}' (expected put, remove, link, unlink, set_opacity, or trim)"
                )));
            }
        };

        let bus = self.get_doc_mut(&doc_id)?;
        let ev = bus.execute(actor, None, cmd)?;
        let revision = bus.revision();
        let notif = self.build_event_notif(
            &doc_id,
            &ev,
            Some(layer_id.0),
            Some(frame_id.0),
            Some(format!("cel.{op}")),
        );
        Ok((
            json!({
                "doc_id": doc_id,
                "op": op,
                "layer_id": layer_id.0,
                "frame_id": frame_id.0,
                "revision": revision,
                "dirty_rect": ev.dirty_rect.map(DirtyRectJson::from),
            }),
            vec![notif],
        ))
    }

    fn cmd_transform_cel(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = req_str(args, "op")?;
        let (default_layer, default_frame) = {
            let doc = self.get_doc(&doc_id)?.doc();
            (
                doc.root_layers().first().copied().map_or(1, |id| id.0),
                doc.frames().first().map_or(1, |f| f.id.0),
            )
        };
        let layer_id = LayerId(req_u32_default(args, "layer_id", default_layer)?);
        let frame_id = FrameId(req_u32_default(args, "frame_id", default_frame)?);
        let selection = self
            .selections
            .get(&doc_id)
            .filter(|m| !m.is_empty())
            .cloned();

        let cmd = match op {
            "flip" => {
                let axis = match req_str(args, "axis")? {
                    "horizontal" => FlipAxis::Horizontal,
                    "vertical" => FlipAxis::Vertical,
                    other => {
                        return Err(DaemonError::InvalidParams(format!(
                            "invalid flip axis '{other}' (expected 'horizontal' or 'vertical')"
                        )));
                    }
                };
                PixelCommand::FlipCel {
                    layer_id,
                    frame_id,
                    axis,
                    selection,
                }
            }
            "rotate90" => {
                let rotation = match req_str(args, "rotation")? {
                    "cw90" => Rotate90::Cw90,
                    "ccw90" => Rotate90::Ccw90,
                    "rot180" => Rotate90::Rot180,
                    other => {
                        return Err(DaemonError::InvalidParams(format!(
                            "invalid rotation '{other}' (expected 'cw90', 'ccw90', or 'rot180')"
                        )));
                    }
                };
                PixelCommand::RotateCel90 {
                    layer_id,
                    frame_id,
                    rotation,
                    selection,
                }
            }
            "tile_offset" => PixelCommand::TileOffsetCel {
                layer_id,
                frame_id,
                dx: req_i32(args, "dx")?,
                dy: req_i32(args, "dy")?,
                selection,
            },
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unknown transform_cel op '{other}' (expected flip, rotate90, or tile_offset)"
                )));
            }
        };

        let bus = self.get_doc_mut(&doc_id)?;
        let ev = bus.execute(actor, None, cmd)?;
        let revision = bus.revision();
        let notif = self.build_event_notif(
            &doc_id,
            &ev,
            Some(layer_id.0),
            Some(frame_id.0),
            Some(format!("transform.{op}")),
        );
        Ok((
            json!({
                "doc_id": doc_id,
                "op": op,
                "layer_id": layer_id.0,
                "frame_id": frame_id.0,
                "revision": revision,
                "dirty_rect": ev.dirty_rect.map(DirtyRectJson::from),
            }),
            vec![notif],
        ))
    }

    fn cmd_selection_op(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = req_str(args, "op")?;
        let mode = parse_selection_combine_mode(args)?;
        let wrap = match args.get("wrap") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(DaemonError::InvalidParams("wrap must be a boolean".into()));
            }
        };

        let (size, revision) = {
            let bus = self.get_doc(&doc_id)?;
            (bus.doc().size(), bus.revision())
        };

        let next_mask = match op {
            "clear" => SelectionMask::new_empty(size),
            "select_all" => SelectionMask::new_full(size),
            "invert" => {
                let mut cur = self
                    .selections
                    .get(&doc_id)
                    .cloned()
                    .unwrap_or_else(|| SelectionMask::new_empty(size));
                cur.invert();
                cur
            }
            "marquee" => {
                let x = req_i32(args, "x")?;
                let y = req_i32(args, "y")?;
                let w = req_i32(args, "w")?;
                let h = req_i32(args, "h")?;
                let max_span = i32::from(MAX_CANVAS_DIM) * 4;
                if w <= 0 || h <= 0 || w > max_span || h > max_span {
                    return Err(DaemonError::InvalidParams(format!(
                        "marquee w/h must be in 1..={max_span}"
                    )));
                }
                let built = SelectionMask::from_rect(size, x, y, w, h, wrap, wrap);
                combine_selection(self.selections.get(&doc_id), size, &built, mode)?
            }
            "lasso" => {
                let raw_verts =
                    args.get("vertices")
                        .and_then(Value::as_array)
                        .ok_or_else(|| {
                            DaemonError::InvalidParams("lasso requires vertices array".into())
                        })?;
                if raw_verts.len() < 3 {
                    return Err(DaemonError::InvalidParams(
                        "lasso requires at least 3 vertices".into(),
                    ));
                }
                if raw_verts.len() > MAX_LASSO_VERTICES {
                    return Err(DaemonError::LimitExceeded {
                        kind: "lasso_vertices",
                        limit: MAX_LASSO_VERTICES,
                        requested: raw_verts.len(),
                    });
                }
                let mut vertices = Vec::with_capacity(raw_verts.len());
                for item in raw_verts {
                    let (vx, vy) = parse_vertex(item)?;
                    vertices.push((vx, vy));
                }
                let built = SelectionMask::from_lasso(size, &vertices, wrap, wrap);
                combine_selection(self.selections.get(&doc_id), size, &built, mode)?
            }
            "wand" => {
                let seed_x = req_i32(args, "x")?;
                let seed_y = req_i32(args, "y")?;
                let layer_id = LayerId(req_u32_default(args, "layer_id", 1)?);
                let frame_id = FrameId(req_u32_default(args, "frame_id", 1)?);
                let contiguous = match args.get("contiguous") {
                    None => true,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => {
                        return Err(DaemonError::InvalidParams(
                            "contiguous must be a boolean".into(),
                        ));
                    }
                };
                let tolerance = match args.get("tolerance") {
                    None => 0u8,
                    Some(v) => v
                        .as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or_else(|| {
                            DaemonError::InvalidParams(
                                "tolerance must be an integer 0..=255".into(),
                            )
                        })?,
                };
                let connectivity = match args.get("connectivity") {
                    None => Connectivity::Four,
                    Some(v) => match v.as_u64() {
                        Some(4) => Connectivity::Four,
                        Some(8) => Connectivity::Eight,
                        _ => {
                            return Err(DaemonError::InvalidParams(
                                "connectivity must be 4 or 8".into(),
                            ));
                        }
                    },
                };
                let doc = self.get_doc(&doc_id)?.doc();
                let built = magic_wand_mask(
                    doc,
                    layer_id,
                    frame_id,
                    seed_x,
                    seed_y,
                    connectivity,
                    contiguous,
                    tolerance,
                    wrap,
                )?;
                combine_selection(self.selections.get(&doc_id), size, &built, mode)?
            }
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unknown selection_op '{other}' (expected marquee, lasso, wand, select_all, clear, or invert)"
                )));
            }
        };

        let active = !next_mask.is_empty();
        let selected_count = next_mask.selected_count();
        let bounds = next_mask.bounds().map(DirtyRectJson::from);
        if active {
            self.selections.insert(doc_id.clone(), next_mask);
        } else {
            self.selections.remove(&doc_id);
        }

        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
            revision,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: bounds,
            layer_id: None,
            frame_id: None,
            kind: "selection_changed".to_owned(),
            label: Some(format!("selection.{op}")),
            takeover_active: None,
        };

        Ok((
            json!({
                "doc_id": doc_id,
                "op": op,
                "active": active,
                "selected_count": selected_count,
                "bounds": bounds,
            }),
            vec![notif],
        ))
    }

    fn cmd_layer_mutate(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = req_str(args, "op")?;

        let existing_layer_ids: std::collections::BTreeSet<u32> = if op == "add" {
            let doc = self.get_doc(&doc_id)?.doc();
            let mut ids = std::collections::BTreeSet::new();
            collect_layer_ids_recursive(doc, doc.root_layers(), &mut ids);
            ids
        } else {
            std::collections::BTreeSet::new()
        };

        let cmd = match op {
            "add" => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Layer")
                    .to_owned();
                let kind = match args.get("kind") {
                    None => LayerKind::Image,
                    Some(Value::String(s)) => match s.as_str() {
                        "image" => LayerKind::Image,
                        "group" => LayerKind::Group,
                        other => {
                            return Err(DaemonError::InvalidParams(format!(
                                "invalid layer kind '{other}' (expected 'image' or 'group')"
                            )));
                        }
                    },
                    Some(_) => {
                        return Err(DaemonError::InvalidParams(
                            "kind must be 'image' or 'group'".into(),
                        ));
                    }
                };
                let parent = parse_optional_parent_id(args)?;
                PixelCommand::AddLayer { name, kind, parent }
            }
            "remove" => PixelCommand::RemoveLayer {
                layer_id: LayerId(req_u32(args, "layer_id")?),
            },
            "reorder" => {
                let layer_id = LayerId(req_u32(args, "layer_id")?);
                let index = req_u32(args, "index")? as usize;
                let new_parent = parse_optional_parent_id(args)?;
                PixelCommand::ReorderLayer {
                    layer_id,
                    new_parent,
                    index,
                }
            }
            "set_visible" => PixelCommand::SetLayerVisible {
                layer_id: LayerId(req_u32(args, "layer_id")?),
                visible: req_bool(args, "visible")?,
            },
            "set_locked" => PixelCommand::SetLayerLocked {
                layer_id: LayerId(req_u32(args, "layer_id")?),
                locked: req_bool(args, "locked")?,
            },
            "set_opacity" => PixelCommand::SetLayerOpacity {
                layer_id: LayerId(req_u32(args, "layer_id")?),
                opacity: req_u8(args, "opacity")?,
            },
            "set_blend_mode" => PixelCommand::SetLayerBlendMode {
                layer_id: LayerId(req_u32(args, "layer_id")?),
                blend_mode: parse_blend_mode(req_str(args, "blend_mode")?)?,
            },
            "rename" => PixelCommand::RenameLayer {
                layer_id: LayerId(req_u32(args, "layer_id")?),
                name: req_str(args, "name")?.to_owned(),
            },
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unknown layer_mutate op '{other}'"
                )));
            }
        };

        let bus = self.get_doc_mut(&doc_id)?;
        let ev = bus.execute(actor, None, cmd)?;
        let revision = bus.revision();
        let layer_count = bus.doc().layer_count();
        let created_layer_id = if op == "add" {
            let mut after = std::collections::BTreeSet::new();
            collect_layer_ids_recursive(bus.doc(), bus.doc().root_layers(), &mut after);
            after.difference(&existing_layer_ids).next().copied()
        } else {
            None
        };
        let notif = self.build_event_notif(
            &doc_id,
            &ev,
            created_layer_id,
            None,
            Some(format!("layer.{op}")),
        );

        let mut out = json!({
            "doc_id": doc_id,
            "revision": revision,
            "layer_count": layer_count,
        });
        if let Some(lid) = created_layer_id {
            out["layer_id"] = Value::from(lid);
        }
        Ok((out, vec![notif]))
    }

    fn cmd_frame_mutate(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = req_str(args, "op")?;

        if op == "duplicate" {
            let src_index = req_u32(args, "index")? as usize;
            let (src_frame_id, duration_ms, cels_to_copy) = {
                let doc = self.get_doc(&doc_id)?.doc();
                let src_frame = doc.frames().get(src_index).ok_or_else(|| {
                    DaemonError::InvalidParams(format!("frame index {src_index} out of bounds"))
                })?;
                let mut image_layers = Vec::new();
                collect_image_layer_ids_recursive(doc, doc.root_layers(), &mut image_layers);
                let mut cels = Vec::new();
                for lid in image_layers {
                    if let Some(cel) = doc.cel(lid, src_frame.id)
                        && let Some(buf) = doc.cel_buffer(cel.data_id)
                    {
                        cels.push((lid, cel.x, cel.y, cel.opacity, buf.clone()));
                    }
                }
                (src_frame.id, src_frame.duration_ms, cels)
            };
            let insert_at = src_index + 1;
            let bus = self.get_doc_mut(&doc_id)?;
            let (batch_id, _) = bus.begin_batch(actor.clone(), "frame.duplicate")?;
            let apply_res = (|| -> Result<FrameId, owo_pixel_core::CoreError> {
                bus.execute(
                    actor.clone(),
                    Some(batch_id),
                    PixelCommand::InsertFrame {
                        index: insert_at,
                        duration_ms,
                    },
                )?;
                let new_frame_id = bus.doc().frame_id(insert_at)?;
                for (lid, cx, cy, opacity, buf) in cels_to_copy {
                    bus.execute(
                        actor.clone(),
                        Some(batch_id),
                        PixelCommand::PutCel {
                            layer_id: lid,
                            frame_id: new_frame_id,
                            x: cx,
                            y: cy,
                            buffer: buf,
                        },
                    )?;
                    if opacity != 255 {
                        bus.execute(
                            actor.clone(),
                            Some(batch_id),
                            PixelCommand::SetCelOpacity {
                                layer_id: lid,
                                frame_id: new_frame_id,
                                opacity,
                            },
                        )?;
                    }
                }
                Ok(new_frame_id)
            })();
            let (new_frame_id, commit_ev) = match apply_res {
                Ok(fid) => (fid, bus.commit_batch(actor.clone(), batch_id)?),
                Err(err) => {
                    let _ = bus.abort_batch(actor, batch_id);
                    return Err(DaemonError::Core(err));
                }
            };
            let revision = bus.revision();
            let frame_count = bus.doc().frames().len();
            let notif = self.build_event_notif(
                &doc_id,
                &commit_ev,
                None,
                Some(new_frame_id.0),
                Some("frame.duplicate".into()),
            );
            return Ok((
                json!({
                    "doc_id": doc_id,
                    "src_frame_id": src_frame_id.0,
                    "frame_id": new_frame_id.0,
                    "index": insert_at,
                    "revision": revision,
                    "frame_count": frame_count,
                }),
                vec![notif],
            ));
        }

        let cmd = match op {
            "add" => PixelCommand::AddFrame {
                duration_ms: req_u32_default(args, "duration_ms", 100)?,
            },
            "insert" => PixelCommand::InsertFrame {
                index: req_u32(args, "index")? as usize,
                duration_ms: req_u32_default(args, "duration_ms", 100)?,
            },
            "remove" => PixelCommand::RemoveFrame {
                index: req_u32(args, "index")? as usize,
            },
            "reorder" => PixelCommand::ReorderFrame {
                from_index: req_u32(args, "from_index")? as usize,
                to_index: req_u32(args, "to_index")? as usize,
            },
            "set_duration" => PixelCommand::SetFrameDuration {
                index: req_u32(args, "index")? as usize,
                duration_ms: req_u32(args, "duration_ms")?,
            },
            "add_tag" => {
                let name = req_str(args, "name")?.to_owned();
                let from_frame = req_u32(args, "from_frame")? as usize;
                let to_frame = req_u32(args, "to_frame")? as usize;
                let dir_str = match args.get("direction") {
                    None => "forward",
                    Some(Value::String(s)) => s.as_str(),
                    Some(_) => {
                        return Err(DaemonError::InvalidParams(
                            "direction must be a string".into(),
                        ));
                    }
                };
                let direction = match dir_str {
                    "forward" => TagDirection::Forward,
                    "reverse" => TagDirection::Reverse,
                    "ping_pong" | "pingpong" => TagDirection::PingPong,
                    other => {
                        return Err(DaemonError::InvalidParams(format!(
                            "invalid tag direction '{other}' (expected 'forward', 'reverse', 'ping_pong', or 'pingpong')"
                        )));
                    }
                };
                PixelCommand::AddTag {
                    name,
                    from_frame,
                    to_frame,
                    direction,
                }
            }
            "remove_tag" => PixelCommand::RemoveTag {
                name: req_str(args, "name")?.to_owned(),
            },
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unknown frame_mutate op '{other}'"
                )));
            }
        };

        let bus = self.get_doc_mut(&doc_id)?;
        let ev = bus.execute(actor, None, cmd)?;
        let revision = bus.revision();
        let frame_count = bus.doc().frames().len();
        let notif = self.build_event_notif(&doc_id, &ev, None, None, Some(format!("frame.{op}")));

        Ok((
            json!({
                "doc_id": doc_id,
                "revision": revision,
                "frame_count": frame_count,
            }),
            vec![notif],
        ))
    }

    fn cmd_palette_set(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = args
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or("set_entry");

        let doc_mode = self.get_doc(&doc_id)?.doc().color_mode();
        let (cmd, extra) = match op {
            "set_entry" => {
                let index = req_u8(args, "index")?;
                let color = parse_rgba_field(args, "rgba")?;
                (
                    PixelCommand::SetPaletteEntry { index, color },
                    Some(("index", Value::from(index))),
                )
            }
            "set_palette" => {
                let palette = parse_palette_field(args, "entries", doc_mode)?;
                let len = palette.entries().len();
                (
                    PixelCommand::SetPalette { palette },
                    Some(("palette_len", Value::from(len))),
                )
            }
            "swap" => {
                let index_a = req_u8(args, "index_a")?;
                let index_b = req_u8(args, "index_b")?;
                let remap_pixels = args
                    .get("remap_pixels")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                (
                    PixelCommand::PaletteSwap {
                        index_a,
                        index_b,
                        remap_pixels,
                    },
                    None,
                )
            }
            "remap" => {
                let raw = args
                    .get("mapping")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        DaemonError::InvalidParams("palette remap requires 'mapping' array".into())
                    })?;
                if raw.is_empty() || raw.len() > 256 {
                    return Err(DaemonError::InvalidParams(
                        "palette mapping must contain 1..=256 indices".into(),
                    ));
                }
                let mut mapping = Vec::with_capacity(raw.len());
                for item in raw {
                    let idx = item
                        .as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or_else(|| {
                            DaemonError::InvalidParams(
                                "mapping entries must be integers in 0..=255".into(),
                            )
                        })?;
                    mapping.push(idx);
                }
                (PixelCommand::PaletteRemap { mapping }, None)
            }
            "quantize" => {
                let target_palette = parse_palette_field(args, "entries", doc_mode)?;
                let dither = parse_optional_core_bayer(args, "dither")?;
                let len = target_palette.entries().len();
                (
                    PixelCommand::PaletteQuantize {
                        target_palette,
                        dither,
                    },
                    Some(("palette_len", Value::from(len))),
                )
            }
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unknown palette_op '{other}' (expected set_entry, set_palette, swap, remap, or quantize)"
                )));
            }
        };

        let bus = self.get_doc_mut(&doc_id)?;
        let ev = bus.execute(actor, None, cmd)?;
        let revision = bus.revision();
        let notif = self.build_event_notif(&doc_id, &ev, None, None, Some(format!("palette.{op}")));

        let mut out = json!({
            "doc_id": doc_id,
            "op": op,
            "revision": revision,
        });
        if let Some((k, v)) = extra {
            out[k] = v;
        }
        Ok((out, vec![notif]))
    }

    fn cmd_noise_generate(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let preset_str = req_str(args, "preset")?;
        let preset = BiomePreset::parse(preset_str).ok_or_else(|| {
            DaemonError::InvalidParams(format!(
                "unknown biome preset '{preset_str}' (procgen accepts biomes: rock, sand, mud, snow, ice, wood, brick, foliage; clut_presets/buddy_presets/ambient_presets are canvas/export templates)"
            ))
        })?;
        let seed = args
            .get("seed")
            .and_then(Value::as_u64)
            .ok_or_else(|| DaemonError::InvalidParams("seed must be an unsigned integer".into()))?;
        let layer_id = LayerId(req_u32_default(args, "layer_id", 1)?);
        let frame_id = FrameId(req_u32_default(args, "frame_id", 1)?);
        let (dither_name, dither) = match args.get("dither") {
            None => ("bayer4x4", BayerMatrix::Bayer4x4),
            Some(Value::String(raw)) => match raw.as_str() {
                "none" => ("none", BayerMatrix::None),
                "bayer2x2" => ("bayer2x2", BayerMatrix::Bayer2x2),
                "bayer4x4" => ("bayer4x4", BayerMatrix::Bayer4x4),
                "bayer8x8" => ("bayer8x8", BayerMatrix::Bayer8x8),
                other => {
                    return Err(DaemonError::InvalidParams(format!(
                        "invalid dither '{other}' (expected 'none', 'bayer2x2', 'bayer4x4', or 'bayer8x8')"
                    )));
                }
            },
            Some(_) => {
                return Err(DaemonError::InvalidParams(
                    "dither must be a string ('none', 'bayer2x2', 'bayer4x4', or 'bayer8x8')"
                        .into(),
                ));
            }
        };
        let (width, height, doc_mode) = {
            let doc = self.get_doc(&doc_id)?.doc();
            (doc.size().width(), doc.size().height(), doc.color_mode())
        };
        let (clut_bits, gen_mode) = match args.get("clut_bits") {
            None => (None, doc_mode),
            Some(v) => match v.as_u64() {
                Some(4) => (Some(4u8), ColorMode::Indexed4),
                Some(8) => {
                    if doc_mode == ColorMode::Indexed4 {
                        return Err(DaemonError::InvalidParams(
                            "clut_bits 8 exceeds document color_mode 'indexed4' (max 4-bit)".into(),
                        ));
                    }
                    (Some(8u8), ColorMode::Indexed8)
                }
                _ => {
                    return Err(DaemonError::InvalidParams(
                        "clut_bits must be 4 or 8".into(),
                    ));
                }
            },
        };
        let generated = if args.contains_key("palette") {
            let custom_palette = parse_palette_field(args, "palette", gen_mode)?;
            generate_preset_with_palette(
                preset,
                seed,
                width,
                height,
                gen_mode,
                &custom_palette,
                dither,
            )?
        } else {
            generate_preset(preset, seed, width, height, gen_mode, dither)?
        };
        let mut cel_buffer =
            adapt_generated_buffer(generated.buffer, &generated.palette, doc_mode)?;
        if let Some(mask) = self
            .selections
            .get(&doc_id)
            .filter(|m| !m.is_empty())
            .cloned()
        {
            let doc = self.get_doc(&doc_id)?.doc();
            cel_buffer = clip_buffer_to_selection(doc, layer_id, frame_id, cel_buffer, &mask)?;
        }

        let bus = self.get_doc_mut(&doc_id)?;
        let (batch_id, _) =
            bus.begin_batch(actor.clone(), format!("noise:{}:{seed}", preset.id()))?;
        let apply_res = bus
            .execute(
                actor.clone(),
                Some(batch_id),
                PixelCommand::SetPalette {
                    palette: generated.palette,
                },
            )
            .and_then(|_| {
                bus.execute(
                    actor.clone(),
                    Some(batch_id),
                    PixelCommand::PutCel {
                        layer_id,
                        frame_id,
                        x: 0,
                        y: 0,
                        buffer: cel_buffer,
                    },
                )
            });
        let commit_ev = match apply_res {
            Ok(_) => bus.commit_batch(actor.clone(), batch_id)?,
            Err(err) => {
                let _ = bus.abort_batch(actor, batch_id);
                return Err(DaemonError::Core(err));
            }
        };
        let revision = bus.revision();
        let notif = self.build_event_notif(
            &doc_id,
            &commit_ev,
            Some(layer_id.0),
            Some(frame_id.0),
            Some(format!("noise:{}", preset.id())),
        );

        Ok((
            json!({
                "doc_id": doc_id,
                "preset": preset.id(),
                "seed": seed,
                "dither": dither_name,
                "clut_bits": clut_bits,
                "batch_id": batch_id.0,
                "revision": revision,
                "dirty_rect": commit_ev.dirty_rect.map(DirtyRectJson::from),
            }),
            vec![notif],
        ))
    }

    fn cmd_undo_redo(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
        is_redo: bool,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let target_batch_id = match args.get("batch_id") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let id = v.as_u64().ok_or_else(|| {
                    DaemonError::InvalidParams("batch_id must be a non-negative integer".into())
                })?;
                Some(id)
            }
        };

        // Check daemon-side resize snapshot stack when CommandBus has no pending undo/redo entries.
        if target_batch_id.is_none() {
            let bus_empty = {
                let bus = self.get_doc(&doc_id)?;
                if is_redo {
                    bus.redo_len() == 0
                } else {
                    bus.undo_len() == 0
                }
            };
            if bus_empty {
                let snap = if is_redo {
                    self.resize_redo.get_mut(&doc_id).and_then(Vec::pop)
                } else {
                    self.resize_undo.get_mut(&doc_id).and_then(Vec::pop)
                };
                if let Some(prev) = snap {
                    let cur_bus = self.docs.remove(&doc_id).ok_or_else(|| {
                        DaemonError::InvalidParams(format!("unknown doc_id '{doc_id}'"))
                    })?;
                    let cur_sel = self.selections.remove(&doc_id);
                    let opposite = if is_redo {
                        self.resize_undo.entry(doc_id.clone()).or_default()
                    } else {
                        self.resize_redo.entry(doc_id.clone()).or_default()
                    };
                    opposite.push(ResizeSnapshot {
                        bus: cur_bus,
                        selection: cur_sel,
                    });
                    if opposite.len() > MAX_RESIZE_SNAPSHOTS {
                        opposite.remove(0);
                    }
                    let width = prev.bus.doc().size().width();
                    let height = prev.bus.doc().size().height();
                    let revision = prev.bus.revision();
                    let undo_len = prev.bus.undo_len();
                    let redo_len = prev.bus.redo_len();
                    if let Some(sel) = prev.selection {
                        self.selections.insert(doc_id.clone(), sel);
                    }
                    self.docs.insert(doc_id.clone(), prev.bus);
                    let kind = if is_redo { "redone" } else { "undone" };
                    let notif = PixelEventNotification {
                        topic: TOPIC_DOC_CHANGED.to_owned(),
                        seq: self.alloc_event_seq(),
                        doc_id: Some(doc_id.clone()),
                        revision,
                        actor: format_actor(&actor),
                        batch_id: None,
                        dirty_rect: Some(DirtyRectJson {
                            x: 0,
                            y: 0,
                            w: width,
                            h: height,
                        }),
                        layer_id: None,
                        frame_id: None,
                        kind: kind.to_owned(),
                        label: Some(format!("doc_resize_{kind}")),
                        takeover_active: None,
                    };
                    return Ok((
                        json!({
                            "doc_id": doc_id,
                            "width": width,
                            "height": height,
                            "revision": revision,
                            "undo_len": undo_len,
                            "redo_len": redo_len,
                            "dirty_rect": { "x": 0, "y": 0, "w": width, "h": height },
                        }),
                        vec![notif],
                    ));
                }
            }
        }

        let bus = self
            .docs
            .get_mut(&doc_id)
            .ok_or_else(|| DaemonError::DocumentNotFound(doc_id.clone()))?;
        if let Some(want_id) = target_batch_id {
            if is_redo {
                return Err(DaemonError::InvalidParams(
                    "batch_id is only supported for pixel.undo".into(),
                ));
            }
            let top = bus.undo_history().last().map(|b| b.batch_id.0);
            if top != Some(want_id) {
                return Err(DaemonError::InvalidParams(format!(
                    "batch_id {want_id} is not at top of undo stack"
                )));
            }
        }
        let ev = if is_redo {
            bus.redo(actor)?
        } else {
            bus.undo(actor)?
        };
        let width = bus.doc().size().width();
        let height = bus.doc().size().height();
        let revision = bus.revision();
        let undo_len = bus.undo_len() + self.resize_undo.get(&doc_id).map_or(0, Vec::len);
        let redo_len = bus.redo_len() + self.resize_redo.get(&doc_id).map_or(0, Vec::len);
        let label = if is_redo { "redo" } else { "undo" };
        let notif = self.build_event_notif(&doc_id, &ev, None, None, Some(label.into()));

        Ok((
            json!({
                "doc_id": doc_id,
                "width": width,
                "height": height,
                "revision": revision,
                "undo_len": undo_len,
                "redo_len": redo_len,
                "batch_id": ev.batch_id.map(|b| b.0),
                "dirty_rect": ev.dirty_rect.map(DirtyRectJson::from),
            }),
            vec![notif],
        ))
    }

    fn cmd_doc_resize(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let width = req_u16(args, "width")?;
        let height = req_u16(args, "height")?;
        let preserve_pixels = args
            .get("preserve_pixels")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let new_size = CanvasSize::new(width, height).map_err(owo_pixel_core::CoreError::from)?;
        let doc_limits = self.config.document_limits()?;
        let hist_limits = self.config.history_limits()?;

        let resized_doc = {
            let old_bus = self.get_doc(&doc_id)?;
            resize_document_deterministic(old_bus.doc(), new_size, preserve_pixels, doc_limits)?
        };
        let new_bus = CommandBus::new(resized_doc, hist_limits)?;

        let old_bus = self
            .docs
            .remove(&doc_id)
            .ok_or_else(|| DaemonError::InvalidParams(format!("unknown doc_id '{doc_id}'")))?;
        let old_sel = self.selections.remove(&doc_id);
        let undo_stack = self.resize_undo.entry(doc_id.clone()).or_default();
        undo_stack.push(ResizeSnapshot {
            bus: old_bus,
            selection: old_sel,
        });
        if undo_stack.len() > MAX_RESIZE_SNAPSHOTS {
            undo_stack.remove(0);
        }
        self.resize_redo.remove(&doc_id);

        let revision = new_bus.revision();
        let first_layer = new_bus.doc().root_layers().first().copied().map(|id| id.0);
        let first_frame = new_bus.doc().frames().first().map(|f| f.id.0);
        self.docs.insert(doc_id.clone(), new_bus);

        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
            revision,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: Some(DirtyRectJson {
                x: 0,
                y: 0,
                w: width,
                h: height,
            }),
            layer_id: first_layer,
            frame_id: first_frame,
            kind: "doc_resized".to_owned(),
            label: Some(format!("resize:{width}x{height}")),
            takeover_active: None,
        };

        Ok((
            json!({
                "doc_id": doc_id,
                "width": width,
                "height": height,
                "preserve_pixels": preserve_pixels,
                "revision": revision,
                "undo_len": self.resize_undo.get(&doc_id).map_or(0, Vec::len),
                "redo_len": 0,
            }),
            vec![notif],
        ))
    }

    fn cmd_doc_save(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let raw_path = req_str(args, "path")?;
        let candidate = Path::new(raw_path);
        reject_traversal_or_control(candidate)?;

        let resolved_in_workspace = resolve_workspace_path(&self.allowed_roots, candidate);
        let (confined_root, target) = match resolved_in_workspace {
            Ok(pair) => pair,
            Err(DaemonError::PathRejected {
                reason: "outside_confined_root",
            }) => {
                // Reject symlink escapes rooted inside workspace; only genuine outside-workspace paths trigger Pillar 5 approval.
                let starts_inside_root = self.allowed_roots.iter().any(|root| {
                    candidate.starts_with(root)
                        || std::fs::canonicalize(root)
                            .map(|c| candidate.starts_with(&c))
                            .unwrap_or(false)
                });
                if starts_inside_root {
                    return Err(DaemonError::PathRejected {
                        reason: "symlink_escape_outside_workspace",
                    });
                }
                let mut approval_args = args.clone();
                approval_args.insert("format".into(), Value::String("opix".into()));
                return self.execute_approved_export(
                    "export_outside_workspace",
                    &approval_args,
                    now_ms,
                    false,
                );
            }
            Err(err) => return Err(err),
        };

        let (bytes, blake3_hex, revision) = {
            let bus = self.get_doc(&doc_id)?;
            let doc = bus.doc();
            let encoded = encode_opix(doc, &OpixMetadata::default())?;
            let digest = blake3::hash(&encoded).to_hex().to_string();
            write_atomic(&target, &encoded, Some(&confined_root))?;
            (encoded.len(), digest, bus.revision())
        };

        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
            revision,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: None,
            layer_id: None,
            frame_id: None,
            kind: "doc_saved".to_owned(),
            label: Some("doc_save".to_owned()),
            takeover_active: None,
        };

        Ok((
            json!({
                "doc_id": doc_id,
                "path": target.to_string_lossy(),
                "bytes": bytes,
                "blake3": blake3_hex,
                "revision": revision,
            }),
            vec![notif],
        ))
    }

    fn cmd_doc_open(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        if self.docs.len() >= MAX_OPEN_DOCUMENTS {
            return Err(DaemonError::LimitExceeded {
                kind: "open_documents",
                limit: MAX_OPEN_DOCUMENTS,
                requested: self.docs.len() + 1,
            });
        }
        let raw_path = req_str(args, "path")?;
        let (confined_root, resolved) =
            resolve_workspace_path(&self.allowed_roots, Path::new(raw_path))?;
        let doc_limits = self.config.document_limits()?;
        let explicit_format = match args.get("format") {
            None => None,
            Some(Value::String(s)) => match s.as_str() {
                "opix" | "aseprite" => Some(s.as_str()),
                other => {
                    return Err(DaemonError::InvalidParams(format!(
                        "unsupported doc_open format '{other}' (expected 'opix' or 'aseprite')"
                    )));
                }
            },
            Some(_) => {
                return Err(DaemonError::InvalidParams(
                    "format must be 'opix' or 'aseprite'".into(),
                ));
            }
        };
        let detected_format = explicit_format.unwrap_or_else(|| {
            match resolved
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("aseprite" | "ase") => "aseprite",
                _ => "opix",
            }
        });
        let doc = match detected_format {
            "aseprite" => {
                let ase_limits = AsepriteDecodeLimits {
                    document: doc_limits,
                    ..AsepriteDecodeLimits::default()
                };
                load_aseprite(&resolved, &ase_limits, Some(&confined_root))?.document
            }
            _ => {
                let decode_limits = OpixDecodeLimits {
                    document: doc_limits,
                    ..OpixDecodeLimits::default()
                };
                load_opix(&resolved, &decode_limits, Some(&confined_root))?.document
            }
        };
        let hist_limits = self.config.history_limits()?;

        let doc_id = match args.get("doc_id").and_then(Value::as_str) {
            Some(id) => {
                validate_doc_id(id)?;
                if self.docs.contains_key(id) {
                    return Err(DaemonError::InvalidParams(format!(
                        "document '{id}' already exists"
                    )));
                }
                id.to_owned()
            }
            None => loop {
                let seq = self.next_doc_seq;
                self.next_doc_seq = self.next_doc_seq.saturating_add(1);
                let candidate = format!("doc_{seq}");
                if !self.docs.contains_key(&candidate) {
                    break candidate;
                }
            },
        };
        self.selections.remove(&doc_id);
        self.resize_undo.remove(&doc_id);
        self.resize_redo.remove(&doc_id);

        let width = doc.size().width();
        let height = doc.size().height();
        let color_mode = format_color_mode(doc.color_mode());
        let first_layer = doc.root_layers().first().copied().map(|id| id.0);
        let first_frame = doc.frames().first().map(|f| f.id.0);
        let layers: Vec<Value> = doc
            .root_layers()
            .iter()
            .filter_map(|id| doc.layer(*id))
            .filter(|layer| layer.kind() == LayerKind::Image)
            .map(|layer| {
                json!({
                    "id": layer.id().0,
                    "name": layer.name(),
                    "visible": layer.visible(),
                    "locked": layer.locked(),
                    "opacity": layer.opacity(),
                    "blend_mode": format_blend_mode(layer.blend_mode()),
                })
            })
            .collect();
        let frames: Vec<Value> = doc
            .frames()
            .iter()
            .map(|f| json!({ "id": f.id.0, "duration_ms": f.duration_ms }))
            .collect();
        let tags: Vec<Value> = doc
            .tags()
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "from": t.from_frame,
                    "to": t.to_frame,
                    "direction": match t.direction {
                        TagDirection::Forward => "forward",
                        TagDirection::Reverse => "reverse",
                        TagDirection::PingPong => "ping_pong",
                    },
                })
            })
            .collect();
        let palette: Vec<[u8; 4]> = doc
            .palette()
            .entries()
            .iter()
            .map(|c| [c.r, c.g, c.b, c.a])
            .collect();

        let bus = CommandBus::new(doc, hist_limits)?;
        self.docs.insert(doc_id.clone(), bus);

        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
            revision: 0,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: Some(DirtyRectJson {
                x: 0,
                y: 0,
                w: width,
                h: height,
            }),
            layer_id: first_layer,
            frame_id: first_frame,
            kind: "doc_opened".to_owned(),
            label: Some("doc_open".to_owned()),
            takeover_active: None,
        };

        Ok((
            json!({
                "doc_id": doc_id,
                "path": resolved.to_string_lossy(),
                "width": width,
                "height": height,
                "color_mode": color_mode,
                "revision": 0,
                "layers": layers,
                "frames": frames,
                "tags": tags,
                "palette": palette,
            }),
            vec![notif],
        ))
    }

    fn cmd_export_workspace(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let raw_path = req_str(args, "path")?;

        let preset = match args.get("preset") {
            None => None,
            Some(Value::String(s)) => match s.as_str() {
                "opix" | "owo_engine_clut" | "owo_buddy" | "sprite_sheet" | "aseprite"
                | "owo_mux_ambient" => Some(s.as_str()),
                other => {
                    return Err(DaemonError::InvalidParams(format!(
                        "unknown export preset '{other}' (expected 'opix', 'owo_engine_clut', 'owo_buddy', 'sprite_sheet', 'aseprite', or 'owo_mux_ambient')"
                    )));
                }
            },
            Some(_) => {
                return Err(DaemonError::InvalidParams("preset must be a string".into()));
            }
        };

        let default_format = match preset {
            Some("opix") | None => "opix",
            Some("owo_engine_clut" | "owo_buddy" | "sprite_sheet") => "png",
            Some("aseprite") => "aseprite",
            Some("owo_mux_ambient") => "owo_mux_ambient",
            _ => unreachable!(),
        };
        let format = match args.get("format") {
            None => default_format,
            Some(Value::String(s)) => s.as_str(),
            Some(_) => {
                return Err(DaemonError::InvalidParams("format must be a string".into()));
            }
        };

        // Fail closed on conflicting preset + format combinations.
        if let Some(p) = preset {
            let valid = if p == "sprite_sheet" {
                matches!(format, "png" | "gif" | "json")
            } else {
                format == default_format
            };
            if !valid {
                let expected = if p == "sprite_sheet" {
                    "'png', 'gif', or 'json'"
                } else {
                    default_format
                };
                return Err(DaemonError::InvalidParams(format!(
                    "preset '{p}' requires format {expected}, got '{format}'"
                )));
            }
        }

        let req_width = optional_export_dim(args, "width")?;
        let req_height = optional_export_dim(args, "height")?;
        let clut_bits = match args.get("clut_bits") {
            None => None,
            Some(v) => match v.as_u64() {
                Some(4) => Some(4u8),
                Some(8) => Some(8u8),
                _ => {
                    return Err(DaemonError::InvalidParams(
                        "clut_bits must be 4 or 8".into(),
                    ));
                }
            },
        };
        if clut_bits.is_some() && preset != Some("owo_engine_clut") {
            return Err(DaemonError::InvalidParams(
                "clut_bits is only valid for preset 'owo_engine_clut'".into(),
            ));
        }
        let emit_clut_json = match args.get("emit_clut_json") {
            None => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(DaemonError::InvalidParams(
                    "emit_clut_json must be a boolean".into(),
                ));
            }
        };
        if args.contains_key("emit_clut_json") && preset != Some("owo_engine_clut") {
            return Err(DaemonError::InvalidParams(
                "emit_clut_json is only valid for preset 'owo_engine_clut'".into(),
            ));
        }
        for (key, expected) in [
            ("max_opaque_colors", OWO_BUDDY_MAX_COLORS_PER_FRAME as u64),
            ("poses", OWO_BUDDY_POSE_COUNT as u64),
            ("frames_per_pose", OWO_BUDDY_FRAMES_PER_POSE as u64),
        ] {
            if let Some(val) = args.get(key) {
                if preset != Some("owo_buddy") {
                    return Err(DaemonError::InvalidParams(format!(
                        "{key} is only valid for preset 'owo_buddy'"
                    )));
                }
                let n = val.as_u64().ok_or_else(|| {
                    DaemonError::InvalidParams(format!("{key} must be a positive integer"))
                })?;
                if n != expected {
                    return Err(DaemonError::InvalidParams(format!(
                        "owo_buddy requires {key} = {expected}, got {n}"
                    )));
                }
            }
        }
        let frame_index = req_u32_default(args, "frame_index", 0)? as usize;
        let tag_name = match args.get("tag") {
            None => None,
            Some(Value::String(s)) => {
                if s.is_empty() || s.len() > 64 {
                    return Err(DaemonError::InvalidParams(
                        "tag must be 1..=64 characters".into(),
                    ));
                }
                Some(s.clone())
            }
            Some(_) => {
                return Err(DaemonError::InvalidParams("tag must be a string".into()));
            }
        };
        let loop_animation = match args.get("loop") {
            None => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(DaemonError::InvalidParams("loop must be a boolean".into()));
            }
        };

        let (confined_root, resolved) =
            resolve_workspace_path(&self.allowed_roots, Path::new(raw_path))?;
        let bus = self.get_doc(&doc_id)?;
        let doc = bus.doc();
        let revision = bus.revision();

        let payload = match format {
            "opix" => {
                save_opix_atomic(
                    &resolved,
                    doc,
                    &OpixMetadata::default(),
                    Some(&confined_root),
                )?;
                json!({
                    "doc_id": doc_id,
                    "preset": preset.unwrap_or("opix"),
                    "format": format,
                    "path": resolved.to_string_lossy(),
                    "revision": revision,
                })
            }
            "aseprite" => {
                save_aseprite_atomic(&resolved, doc, Some(&confined_root))?;
                json!({
                    "doc_id": doc_id,
                    "preset": preset.unwrap_or("aseprite"),
                    "format": format,
                    "path": resolved.to_string_lossy(),
                    "frame_count": doc.frames().len(),
                    "revision": revision,
                })
            }
            "gif" => {
                let options = GifExportOptions {
                    tag_name: tag_name.clone(),
                    loop_count: if loop_animation {
                        GifLoopCount::Infinite
                    } else {
                        GifLoopCount::Once
                    },
                };
                export_gif_atomic(&resolved, doc, &options, Some(&confined_root))?;
                json!({
                    "doc_id": doc_id,
                    "preset": preset.unwrap_or("sprite_sheet"),
                    "format": format,
                    "path": resolved.to_string_lossy(),
                    "tag": tag_name,
                    "loop": loop_animation,
                    "revision": revision,
                })
            }
            "json" => {
                let ext = resolved
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase);
                if ext.as_deref() != Some("json") {
                    return Err(DaemonError::InvalidParams(
                        "json spritesheet export path must end with '.json'".into(),
                    ));
                }
                let png_path = resolved.with_extension("png");
                let image_name = png_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or(DaemonError::PathRejected {
                        reason: "missing_sheet_png_file_name",
                    })?
                    .to_owned();
                let sheet_name = resolved
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("sprite")
                    .to_owned();
                let options = AsepriteJsonOptions {
                    image_name,
                    sheet_name,
                    layout: SpriteSheetLayout::HorizontalStrip,
                    slices: Vec::new(),
                };
                let subset = match &tag_name {
                    Some(t) => Some(subset_doc_for_tag(doc, t)?),
                    None => None,
                };
                let export_doc = subset.as_ref().unwrap_or(doc);
                let geom = export_aseprite_spritesheet_atomic(
                    &png_path,
                    &resolved,
                    export_doc,
                    &options,
                    Some(&confined_root),
                )?;
                json!({
                    "doc_id": doc_id,
                    "preset": preset.unwrap_or("sprite_sheet"),
                    "format": format,
                    "path": resolved.to_string_lossy(),
                    "sheet_png_path": png_path.to_string_lossy(),
                    "sheet_width": geom.sheet_width,
                    "sheet_height": geom.sheet_height,
                    "frame_count": geom.frames.len(),
                    "tag": tag_name,
                    "revision": revision,
                })
            }
            "png" => match preset {
                Some("owo_engine_clut") => {
                    if let Some(w) = req_width
                        && (w != 64 && w != 128 || w != doc.size().width())
                    {
                        return Err(DaemonError::InvalidParams(format!(
                            "owo_engine_clut width {w} must be 64 or 128 and match document width {}",
                            doc.size().width()
                        )));
                    }
                    if let Some(h) = req_height
                        && (h != 64 && h != 128 || h != doc.size().height())
                    {
                        return Err(DaemonError::InvalidParams(format!(
                            "owo_engine_clut height {h} must be 64 or 128 and match document height {}",
                            doc.size().height()
                        )));
                    }
                    if let Some(bits) = clut_bits {
                        let expected_mode = if bits == 4 {
                            ColorMode::Indexed4
                        } else {
                            ColorMode::Indexed8
                        };
                        if doc.color_mode() != expected_mode {
                            return Err(DaemonError::InvalidParams(format!(
                                "clut_bits {bits} requires color_mode '{}', document is '{}'",
                                format_color_mode(expected_mode),
                                format_color_mode(doc.color_mode())
                            )));
                        }
                    }
                    let texture_filename = resolved
                        .file_name()
                        .and_then(|n| n.to_str())
                        .ok_or(DaemonError::PathRejected {
                            reason: "missing_texture_file_name",
                        })?
                        .to_owned();
                    let options = ClutExportOptions {
                        frame_index,
                        texture_filename,
                        // pixel.doc_create does not expose wrap_x/wrap_y flags; enforce all
                        // 64/128 POT, Indexed4/8, and palette-exact CLUT invariants directly.
                        require_toroidal_wrap: false,
                    };
                    if emit_clut_json {
                        let ext = resolved
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(str::to_ascii_lowercase);
                        if ext.as_deref() != Some("png") {
                            return Err(DaemonError::InvalidParams(
                                "owo_engine_clut export path must end with '.png'".into(),
                            ));
                        }
                        let json_path = resolved.with_extension("json");
                        let lut_path = resolved.with_extension("lut.bin");
                        let out = export_owo_engine_clut_atomic(
                            &resolved,
                            &json_path,
                            &lut_path,
                            doc,
                            &options,
                            Some(&confined_root),
                        )?;
                        json!({
                            "doc_id": doc_id,
                            "preset": "owo_engine_clut",
                            "format": "png",
                            "path": resolved.to_string_lossy(),
                            "clut_json_path": json_path.to_string_lossy(),
                            "palette_lut_path": lut_path.to_string_lossy(),
                            "width": out.width,
                            "height": out.height,
                            "clut_bits": out.bit_depth,
                            "emit_clut_json": true,
                            "revision": revision,
                        })
                    } else {
                        let out = encode_owo_engine_clut(doc, &options)?;
                        write_atomic(&resolved, &out.texture_png, Some(&confined_root))?;
                        json!({
                            "doc_id": doc_id,
                            "preset": "owo_engine_clut",
                            "format": "png",
                            "path": resolved.to_string_lossy(),
                            "width": out.width,
                            "height": out.height,
                            "clut_bits": out.bit_depth,
                            "emit_clut_json": false,
                            "revision": revision,
                        })
                    }
                }
                Some("owo_buddy") => {
                    if let Some(w) = req_width
                        && w != OWO_BUDDY_LOGICAL_SIZE
                    {
                        return Err(DaemonError::InvalidParams(format!(
                            "owo_buddy requires width = {OWO_BUDDY_LOGICAL_SIZE}, got {w}"
                        )));
                    }
                    if let Some(h) = req_height
                        && h != OWO_BUDDY_LOGICAL_SIZE
                    {
                        return Err(DaemonError::InvalidParams(format!(
                            "owo_buddy requires height = {OWO_BUDDY_LOGICAL_SIZE}, got {h}"
                        )));
                    }
                    let ext = resolved
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(str::to_ascii_lowercase);
                    if ext.as_deref() != Some("png") {
                        return Err(DaemonError::InvalidParams(
                            "owo_buddy export path must end with '.png'".into(),
                        ));
                    }
                    let json_path = resolved.with_extension("json");
                    let strip_path = resolved
                        .file_name()
                        .and_then(|n| n.to_str())
                        .ok_or(DaemonError::PathRejected {
                            reason: "missing_buddy_strip_file_name",
                        })?
                        .to_owned();
                    let default_slug = resolved
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("custom_buddy")
                        .to_ascii_lowercase();
                    let slug = match args.get("id") {
                        None => default_slug,
                        Some(Value::String(s)) => s.clone(),
                        Some(_) => {
                            return Err(DaemonError::InvalidParams("id must be a string".into()));
                        }
                    };
                    let label = optional_bounded_str(args, "label", &slug)?;
                    let options = OwoBuddyOptions {
                        slug,
                        label,
                        strip_path,
                        ..OwoBuddyOptions::default()
                    };
                    let validation = export_owo_buddy_atomic(
                        &resolved,
                        &json_path,
                        doc,
                        &options,
                        Some(&confined_root),
                    )?;
                    json!({
                        "doc_id": doc_id,
                        "preset": "owo_buddy",
                        "format": "png",
                        "path": resolved.to_string_lossy(),
                        "manifest_path": json_path.to_string_lossy(),
                        "frame_count": validation.frame_count,
                        "signature_hex": validation.signature_hex,
                        "accent_hex": validation.accent_hex,
                        "revision": revision,
                    })
                }
                Some("sprite_sheet") => {
                    let subset = match &tag_name {
                        Some(t) => Some(subset_doc_for_tag(doc, t)?),
                        None => None,
                    };
                    let export_doc = subset.as_ref().unwrap_or(doc);
                    let geom = export_spritesheet_png_atomic(
                        &resolved,
                        export_doc,
                        SpriteSheetLayout::HorizontalStrip,
                        Some(&confined_root),
                    )?;
                    json!({
                        "doc_id": doc_id,
                        "preset": "sprite_sheet",
                        "format": "png",
                        "path": resolved.to_string_lossy(),
                        "sheet_width": geom.sheet_width,
                        "sheet_height": geom.sheet_height,
                        "frame_count": geom.frames.len(),
                        "tag": tag_name,
                        "revision": revision,
                    })
                }
                None => {
                    if doc.frames().is_empty() {
                        return Err(DaemonError::InvalidParams("document has no frames".into()));
                    }
                    export_png_atomic(&resolved, doc, frame_index, Some(&confined_root))?;
                    json!({
                        "doc_id": doc_id,
                        "format": format,
                        "path": resolved.to_string_lossy(),
                        "frame_index": frame_index,
                        "revision": revision,
                    })
                }
                _ => unreachable!(),
            },
            "owo_mux_ambient" => {
                let ext = resolved
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase);
                let (manifest_path, png_path, gif_path) = match ext.as_deref() {
                    Some("json") => (
                        resolved.clone(),
                        resolved.with_extension("png"),
                        resolved.with_extension("gif"),
                    ),
                    Some("png") => (
                        resolved.with_extension("json"),
                        resolved.clone(),
                        resolved.with_extension("gif"),
                    ),
                    _ => {
                        return Err(DaemonError::InvalidParams(
                            "owo_mux_ambient export path must end with '.json' or '.png'".into(),
                        ));
                    }
                };
                let sheet_png_name = png_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or(DaemonError::PathRejected {
                        reason: "missing_sheet_png_file_name",
                    })?
                    .to_owned();
                let default_id = manifest_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("custom_ambient")
                    .to_ascii_lowercase();
                let id = match args.get("id") {
                    None => default_id,
                    Some(Value::String(s)) => s.clone(),
                    Some(_) => {
                        return Err(DaemonError::InvalidParams("id must be a string".into()));
                    }
                };
                let label = optional_bounded_str(args, "label", &id)?;
                let fps = req_u32_default(args, "fps", OWO_MUX_AMBIENT_DEFAULT_FPS)?;
                let include_gif_preview = match args.get("gif_preview") {
                    None => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => {
                        return Err(DaemonError::InvalidParams(
                            "gif_preview must be a boolean".into(),
                        ));
                    }
                };
                let options = OwoMuxAmbientOptions {
                    id: id.clone(),
                    label: label.clone(),
                    fps,
                    tag_name,
                    loop_animation,
                    sheet_png_name,
                    include_gif_preview,
                };
                let gif_opt = if include_gif_preview {
                    Some(gif_path.as_path())
                } else {
                    None
                };
                let exported = export_owo_mux_ambient_atomic(
                    &manifest_path,
                    &png_path,
                    gif_opt,
                    doc,
                    &options,
                    Some(&confined_root),
                )?;
                json!({
                    "doc_id": doc_id,
                    "format": "owo_mux_ambient",
                    "id": id,
                    "label": label,
                    "path": manifest_path.to_string_lossy(),
                    "manifest_path": manifest_path.to_string_lossy(),
                    "sheet_png_path": png_path.to_string_lossy(),
                    "gif_preview_path": if exported.gif_preview_written {
                        Value::String(gif_path.to_string_lossy().into_owned())
                    } else {
                        Value::Null
                    },
                    "width": exported.width,
                    "height": exported.height,
                    "sheet_width": exported.sheet_width,
                    "sheet_height": exported.sheet_height,
                    "fps": exported.fps,
                    "frame_count": exported.frame_count,
                    "frame_durations_ms": exported.frame_durations_ms,
                    "loop": loop_animation,
                    "sheet_blake3": exported.sheet_blake3,
                    "manifest_blake3": exported.manifest_blake3,
                    "bundle_blake3": exported.bundle_blake3,
                    "revision": revision,
                })
            }
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unsupported export format '{other}' (expected 'opix', 'png', 'gif', 'json', 'aseprite', or 'owo_mux_ambient')"
                )));
            }
        };

        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id),
            revision,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: None,
            layer_id: None,
            frame_id: None,
            kind: "doc_exported".to_owned(),
            label: Some(format.to_owned()),
            takeover_active: None,
        };

        Ok((payload, vec![notif]))
    }

    fn cmd_read_region(
        &self,
        args: &Map<String, Value>,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let doc_id = req_str(args, "doc_id")?;
        let bus = self.get_doc(doc_id)?;
        let doc = bus.doc();
        let default_layer_id = doc.root_layers().first().copied().map_or(1, |id| id.0);
        let default_frame_id = doc.frames().first().map_or(1, |f| f.id.0);
        let layer_id = LayerId(req_u32_default(args, "layer_id", default_layer_id)?);
        let frame_id = FrameId(req_u32_default(args, "frame_id", default_frame_id)?);
        let x = req_u16(args, "x")?;
        let y = req_u16(args, "y")?;
        let w = req_u16(args, "w")?;
        let h = req_u16(args, "h")?;

        if w == 0 || h == 0 || w > MAX_READ_REGION_DIM || h > MAX_READ_REGION_DIM {
            return Err(DaemonError::LimitExceeded {
                kind: "read_region_dim",
                limit: usize::from(MAX_READ_REGION_DIM),
                requested: usize::from(w.max(h)),
            });
        }
        let max_x = u32::from(x) + u32::from(w);
        let max_y = u32::from(y) + u32::from(h);
        if max_x > u32::from(doc.size().width()) || max_y > u32::from(doc.size().height()) {
            return Err(DaemonError::InvalidParams(format!(
                "region ({x},{y},{w},{h}) exceeds canvas {}x{}",
                doc.size().width(),
                doc.size().height()
            )));
        }

        let mut pixels = Vec::with_capacity(usize::from(w) * usize::from(h));
        let mut hasher = blake3::Hasher::new();
        for dy in 0..h {
            for dx in 0..w {
                let px = i32::from(x) + i32::from(dx);
                let py = i32::from(y) + i32::from(dy);
                let val = doc.get_pixel(layer_id, frame_id, px, py)?;
                match val {
                    PixelValue::Index(idx) => {
                        hasher.update(&[idx]);
                        pixels.push(Value::from(idx));
                    }
                    PixelValue::Rgba(c) => {
                        hasher.update(&[c.r, c.g, c.b, c.a]);
                        pixels.push(json!([c.r, c.g, c.b, c.a]));
                    }
                }
            }
        }
        let region_blake3 = hasher.finalize().to_hex().to_string();

        Ok((
            json!({
                "doc_id": doc_id,
                "layer_id": layer_id.0,
                "frame_id": frame_id.0,
                "color_mode": format_color_mode(doc.color_mode()),
                "x": x,
                "y": y,
                "w": w,
                "h": h,
                "pixels": pixels,
                "region_blake3": region_blake3,
            }),
            Vec::new(),
        ))
    }

    fn cmd_undo_redo_dispatch(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let op = req_str(args, "op")?;
        match op {
            "undo" => self.cmd_undo_redo(args, now_ms, false),
            "redo" => self.cmd_undo_redo(args, now_ms, true),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid undo_redo op '{other}' (expected 'undo' or 'redo')"
            ))),
        }
    }

    fn cmd_baseline_overwrite(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        self.execute_approved_export("baseline_overwrite", args, now_ms, true)
    }

    fn cmd_export_outside_workspace(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        self.execute_approved_export("export_outside_workspace", args, now_ms, false)
    }

    fn require_or_consume_approval(
        &mut self,
        action: &'static str,
        args: &Map<String, Value>,
        content_blake3: Option<&str>,
        diff_preview: Value,
        actor: &ActorId,
        now_ms: u64,
    ) -> Result<String, DaemonError> {
        let Some(token) = args.get("approval_token").and_then(Value::as_str) else {
            let card = self.approvals.stage(
                action,
                args,
                content_blake3,
                diff_preview,
                &format_actor(actor),
                now_ms,
            )?;
            let card_val = serde_json::to_value(&card)
                .map_err(|err| DaemonError::InvalidParams(format!("serialize card: {err}")))?;
            return Err(DaemonError::ApprovalRequired {
                approval_id: card.approval_id,
                action: action.to_owned(),
                card: Box::new(card_val),
            });
        };
        let card =
            self.approvals
                .verify_and_consume(action, args, content_blake3, token, now_ms)?;
        Ok(card.approval_id)
    }

    fn execute_approved_export(
        &mut self,
        action: &'static str,
        args: &Map<String, Value>,
        now_ms: u64,
        confine_to_workspace: bool,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let raw_path = req_str(args, "path")?;
        let format = args.get("format").and_then(Value::as_str).unwrap_or("opix");
        let (confined_root, target) = if confine_to_workspace {
            let (root, resolved) =
                resolve_workspace_path(&self.allowed_roots, Path::new(raw_path))?;
            (Some(root), resolved)
        } else {
            (None, validate_privileged_target_path(Path::new(raw_path))?)
        };

        let (encoded, revision) = {
            let bus = self.get_doc(&doc_id)?;
            let doc = bus.doc();
            let bytes = match format {
                "opix" => encode_document(doc)?,
                "png" => {
                    if doc.frames().is_empty() {
                        return Err(DaemonError::InvalidParams("document has no frames".into()));
                    }
                    encode_frame_png(doc, 0)?
                }
                other => {
                    return Err(DaemonError::InvalidParams(format!(
                        "unsupported export format '{other}' (expected 'opix' or 'png')"
                    )));
                }
            };
            (bytes, bus.revision())
        };

        let after_blake3 = blake3::hash(&encoded).to_hex().to_string();
        let before_blake3 = hash_existing_file_bounded(&target)?;
        let diff_preview = json!({
            "doc_id": doc_id,
            "path": target.to_string_lossy(),
            "format": format,
            "before_blake3": before_blake3,
            "after_blake3": after_blake3,
            "bytes": encoded.len(),
        });
        let approval_id = if self.approval_requirements.required_for(action) {
            Some(self.require_or_consume_approval(
                action,
                args,
                Some(&after_blake3),
                diff_preview,
                &actor,
                now_ms,
            )?)
        } else {
            None
        };
        write_atomic(&target, &encoded, confined_root.as_deref())?;

        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
            revision,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: None,
            layer_id: None,
            frame_id: None,
            kind: action.to_owned(),
            label: Some(approval_id.clone().unwrap_or_else(|| action.to_owned())),
            takeover_active: None,
        };

        Ok((
            json!({
                "doc_id": doc_id,
                "action": action,
                "format": format,
                "path": target.to_string_lossy(),
                "before_blake3": before_blake3,
                "after_blake3": after_blake3,
                "approval_id": approval_id,
                "revision": revision,
            }),
            vec![notif],
        ))
    }

    fn cmd_config_write(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let config_toml = req_str(args, "config_toml")?;
        // Fail-closed: validate proposed config and expand allowed_roots BEFORE staging/writing
        // so on-disk pixel.toml and in-memory daemon state can never diverge on error.
        let parsed_cfg = PixelConfig::parse_toml(config_toml)?;
        let next_allowed_roots = match parsed_cfg.export.allowed_roots {
            Some(ref roots) => roots
                .iter()
                .map(|r| expand_tilde(r))
                .collect::<Result<Vec<_>, _>>()?,
            None => Vec::new(),
        };

        let target = match args.get("path").and_then(Value::as_str) {
            Some(raw) => validate_privileged_target_path(Path::new(raw))?,
            None => match &self.config_path {
                Some(p) => validate_privileged_target_path(p)?,
                None => validate_privileged_target_path(&default_config_path()?)?,
            },
        };
        // Confine config_write strictly to `pixel.toml` (never `mcp-policy.toml` or arbitrary files).
        if target.file_name().and_then(|n| n.to_str()) != Some("pixel.toml") {
            return Err(DaemonError::PathRejected {
                reason: "config_write_must_target_pixel_toml",
            });
        }

        let after_blake3 = blake3::hash(config_toml.as_bytes()).to_hex().to_string();
        let before_blake3 = hash_existing_file_bounded(&target)?;
        let diff_preview = json!({
            "path": target.to_string_lossy(),
            "before_blake3": before_blake3,
            "after_blake3": after_blake3,
            "bytes": config_toml.len(),
        });
        let approval_id = if self.approval_requirements.required_for("config_write") {
            Some(self.require_or_consume_approval(
                "config_write",
                args,
                Some(&after_blake3),
                diff_preview,
                &actor,
                now_ms,
            )?)
        } else {
            None
        };
        write_atomic(&target, config_toml.as_bytes(), None)?;

        // Refresh derived engine state from the newly persisted config.
        // Removing export.allowed_roots resets in-memory roots to empty (fail-closed);
        // any active Instant Human Takeover Lock is preserved (updating only idle_release_secs).
        self.allowed_roots = next_allowed_roots;
        self.takeover
            .set_idle_release_secs(parsed_cfg.takeover_lock.idle_release_secs);
        self.config = parsed_cfg;

        let notif = PixelEventNotification {
            topic: TOPIC_DOC_CHANGED.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: None,
            revision: 0,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: None,
            layer_id: None,
            frame_id: None,
            kind: "config_written".to_owned(),
            label: Some(
                approval_id
                    .clone()
                    .unwrap_or_else(|| "config_write".to_owned()),
            ),
            takeover_active: None,
        };

        Ok((
            json!({
                "action": "config_write",
                "path": target.to_string_lossy(),
                "before_blake3": before_blake3,
                "after_blake3": after_blake3,
                "approval_id": approval_id,
            }),
            vec![notif],
        ))
    }

    fn cmd_approved_invoke(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let command = req_str(args, "command")?;
        let action = req_str(args, "action")?;
        let Some(inner_args) = args.get("arguments").and_then(Value::as_object) else {
            return Err(DaemonError::InvalidParams(
                "approved_invoke requires object 'arguments'".into(),
            ));
        };
        let Some(spec) = crate::parity::find_by_ctl_command(command) else {
            return Err(DaemonError::MethodNotFound(command.to_owned()));
        };
        if !matches!(
            spec.tier,
            crate::parity::ToolTier::WorkspaceWrite | crate::parity::ToolTier::PromptUser
        ) || spec.id != action
        {
            return Err(DaemonError::PolicyDenied {
                reason: "approved_invoke_scope_mismatch",
                detail: format!(
                    "approved_invoke only wraps WorkspaceWrite or PromptUser parity tools (got command='{command}', action='{action}')"
                ),
            });
        }
        crate::cli::validate_arguments_against_schema(spec, inner_args)?;
        if spec.tier == crate::parity::ToolTier::PromptUser {
            // Enforce Pillar 5 approval inside the privileged handler itself so content_blake3
            // binding, diff preview, and single-use token verification run once without double-consuming.
            let prev = self.approval_requirements;
            self.approval_requirements = ApprovalRequirements::all_required();
            let res = self.dispatch_command(spec.ctl_command, inner_args, now_ms);
            self.approval_requirements = prev;
            return res;
        }
        let actor = parse_actor(inner_args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        // Bind target document revision (when doc exists) so post-staging mutations invalidate the token.
        let doc_rev_binding = inner_args
            .get("doc_id")
            .and_then(Value::as_str)
            .and_then(|id| self.docs.get(id))
            .map(|bus| format!("rev:{}", bus.revision()));
        let mut preview = Map::new();
        preview.insert("command".into(), Value::String(spec.ctl_command.to_owned()));
        preview.insert("action".into(), Value::String(spec.id.to_owned()));
        for key in [
            "doc_id",
            "path",
            "format",
            "op",
            "preset",
            "seed",
            "width",
            "height",
            "dither",
            "clut_bits",
        ] {
            if let Some(val) = inner_args.get(key) {
                preview.insert(key.to_owned(), val.clone());
            }
        }
        if let Some(edits) = inner_args.get("edits").and_then(Value::as_array) {
            preview.insert("edits_count".into(), Value::from(edits.len()));
        }
        let _approval_id = self.require_or_consume_approval(
            spec.id,
            inner_args,
            doc_rev_binding.as_deref(),
            Value::Object(preview),
            &actor,
            now_ms,
        )?;
        self.dispatch_command(spec.ctl_command, inner_args, now_ms)
    }

    fn cmd_approval_list(&self) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let cards = self.approvals.list();
        Ok((json!({ "approvals": cards }), Vec::new()))
    }

    fn cmd_approval_confirm(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        let approval_id = req_str(args, "approval_id")?;
        let card = self.approvals.confirm_human(approval_id, &actor, now_ms)?;
        let val = serde_json::to_value(card)
            .map_err(|err| DaemonError::InvalidParams(format!("serialize card: {err}")))?;
        Ok((val, Vec::new()))
    }

    fn cmd_approval_deny(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        let approval_id = req_str(args, "approval_id")?;
        let card = self.approvals.deny_human(approval_id, &actor, now_ms)?;
        let val = serde_json::to_value(card)
            .map_err(|err| DaemonError::InvalidParams(format!("serialize card: {err}")))?;
        Ok((val, Vec::new()))
    }

    fn build_event_notif(
        &mut self,
        doc_id: &str,
        ev: &PixelEvent,
        layer_id: Option<u32>,
        frame_id: Option<u32>,
        label: Option<String>,
    ) -> PixelEventNotification {
        let kind = match &ev.kind {
            PixelEventKind::BatchStarted { .. } => "batch_started",
            PixelEventKind::CommandApplied { .. } => "command_applied",
            PixelEventKind::BatchCommitted { .. } => "batch_committed",
            PixelEventKind::BatchAborted { .. } => "batch_aborted",
            PixelEventKind::Undone { .. } => "undone",
            PixelEventKind::Redone { .. } => "redone",
        };
        PixelEventNotification {
            topic: TOPIC_DIRTY_RECT.to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.to_owned()),
            revision: ev.revision,
            actor: format_actor(&ev.actor),
            batch_id: ev.batch_id.map(|b| b.0),
            dirty_rect: ev.dirty_rect.map(DirtyRectJson::from),
            layer_id,
            frame_id,
            kind: kind.to_owned(),
            label,
            takeover_active: None,
        }
    }

    fn get_doc(&self, doc_id: &str) -> Result<&CommandBus, DaemonError> {
        self.docs
            .get(doc_id)
            .ok_or_else(|| DaemonError::DocumentNotFound(doc_id.to_owned()))
    }

    fn get_doc_mut(&mut self, doc_id: &str) -> Result<&mut CommandBus, DaemonError> {
        // Any mutating command invalidates pending resize redo snapshots for this doc.
        self.resize_redo.remove(doc_id);
        self.docs
            .get_mut(doc_id)
            .ok_or_else(|| DaemonError::DocumentNotFound(doc_id.to_owned()))
    }
}

fn validate_doc_id(id: &str) -> Result<(), DaemonError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(DaemonError::InvalidParams(format!(
            "invalid doc_id '{id}' (must be 1..=64 ASCII [a-zA-Z0-9_-])"
        )));
    }
    Ok(())
}

/// Fail-closed actor parser: rejects non-string values and defaults omitted `actor` to agent.
fn parse_actor(args: &Map<String, Value>) -> Result<ActorId, DaemonError> {
    match args.get("actor") {
        None => Ok(ActorId::agent("default")?),
        Some(Value::String(raw)) => {
            if raw == "human" {
                Ok(ActorId::Human)
            } else {
                let session = raw.strip_prefix("agent:").unwrap_or(raw);
                Ok(ActorId::agent(session)?)
            }
        }
        Some(_) => Err(DaemonError::InvalidParams(
            "actor must be a string ('human' or 'agent:<id>')".into(),
        )),
    }
}

fn optional_bounded_str(
    args: &Map<String, Value>,
    key: &str,
    default: &str,
) -> Result<String, DaemonError> {
    let val = match args.get(key) {
        None => return Ok(default.to_owned()),
        Some(Value::String(s)) => s,
        Some(_) => {
            return Err(DaemonError::InvalidParams(format!(
                "{key} must be a string"
            )));
        }
    };
    if val.len() > MAX_LABEL_OR_REASON_BYTES || val.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(DaemonError::InvalidParams(format!(
            "{key} must be <= {MAX_LABEL_OR_REASON_BYTES} bytes with no ASCII control characters"
        )));
    }
    Ok(val.clone())
}

fn format_actor(actor: &ActorId) -> String {
    match actor {
        ActorId::Human => "human".to_owned(),
        ActorId::Agent(id) => format!("agent:{id}"),
    }
}

fn parse_color_mode(raw: &str) -> Result<ColorMode, DaemonError> {
    match raw {
        "rgba32" => Ok(ColorMode::Rgba32),
        "indexed4" => Ok(ColorMode::Indexed4),
        "indexed8" => Ok(ColorMode::Indexed8),
        other => Err(DaemonError::InvalidParams(format!(
            "unsupported color_mode '{other}'"
        ))),
    }
}

fn format_color_mode(mode: ColorMode) -> &'static str {
    match mode {
        ColorMode::Rgba32 => "rgba32",
        ColorMode::Indexed4 => "indexed4",
        ColorMode::Indexed8 => "indexed8",
    }
}

fn parse_blend_mode(raw: &str) -> Result<BlendMode, DaemonError> {
    match raw {
        "normal" => Ok(BlendMode::Normal),
        "multiply" => Ok(BlendMode::Multiply),
        "screen" => Ok(BlendMode::Screen),
        "overlay" => Ok(BlendMode::Overlay),
        "add" => Ok(BlendMode::Add),
        "subtract" => Ok(BlendMode::Subtract),
        other => Err(DaemonError::InvalidParams(format!(
            "unsupported blend_mode '{other}' (expected normal|multiply|screen|overlay|add|subtract)"
        ))),
    }
}

fn format_blend_mode(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "normal",
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Overlay => "overlay",
        BlendMode::Add => "add",
        BlendMode::Subtract => "subtract",
    }
}

fn parse_pixel_value(obj: &Map<String, Value>, mode: ColorMode) -> Result<PixelValue, DaemonError> {
    match mode {
        ColorMode::Indexed4 | ColorMode::Indexed8 => Ok(PixelValue::Index(req_u8(obj, "index")?)),
        ColorMode::Rgba32 => Ok(PixelValue::Rgba(parse_rgba_field(obj, "rgba")?)),
    }
}

fn parse_rgba_field(obj: &Map<String, Value>, key: &str) -> Result<Rgba8, DaemonError> {
    let arr = obj
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| DaemonError::InvalidParams(format!("{key} must be [r, g, b, a]")))?;
    if arr.len() != 4 {
        return Err(DaemonError::InvalidParams(format!(
            "{key} must have exactly 4 elements"
        )));
    }
    let mut bytes = [0u8; 4];
    for (i, v) in arr.iter().enumerate() {
        let n = v
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| DaemonError::InvalidParams(format!("{key}[{i}] must be 0..=255")))?;
        bytes[i] = n;
    }
    Ok(Rgba8::new(bytes[0], bytes[1], bytes[2], bytes[3]))
}

fn req_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, DaemonError> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing string field '{key}'")))
}

fn req_u8(obj: &Map<String, Value>, key: &str) -> Result<u8, DaemonError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u8::try_from(v).ok())
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing u8 field '{key}'")))
}

fn req_u16(obj: &Map<String, Value>, key: &str) -> Result<u16, DaemonError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing u16 field '{key}'")))
}

fn req_u32(obj: &Map<String, Value>, key: &str) -> Result<u32, DaemonError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing u32 field '{key}'")))
}

fn req_u32_default(obj: &Map<String, Value>, key: &str, default: u32) -> Result<u32, DaemonError> {
    match obj.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| DaemonError::InvalidParams(format!("invalid u32 field '{key}'"))),
    }
}

fn req_i32(obj: &Map<String, Value>, key: &str) -> Result<i32, DaemonError> {
    obj.get(key)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing i32 field '{key}'")))
}

fn req_bool(obj: &Map<String, Value>, key: &str) -> Result<bool, DaemonError> {
    obj.get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing bool field '{key}'")))
}

/// Validate an absolute target path for Pillar 5 privileged writes (`baseline_overwrite`,
/// `export_outside_workspace`, `config_write`), rejecting `..`, NUL/control chars, relative
/// paths, missing parent directories, and symlinks.
fn validate_privileged_target_path(raw: &Path) -> Result<PathBuf, DaemonError> {
    reject_traversal_or_control(raw)?;
    if !raw.is_absolute() {
        return Err(DaemonError::PathRejected {
            reason: "privileged_path_must_be_absolute",
        });
    }
    let file_name = raw.file_name().ok_or(DaemonError::PathRejected {
        reason: "missing_file_name",
    })?;
    let parent = raw.parent().ok_or(DaemonError::PathRejected {
        reason: "missing_parent_dir",
    })?;

    // Reject symlinks on target or any non-system ancestor.
    for anc in raw.ancestors() {
        if anc == Path::new("/")
            || anc == Path::new("/tmp")
            || anc == Path::new("/var")
            || anc == Path::new("/etc")
        {
            continue;
        }
        if let Ok(meta) = std::fs::symlink_metadata(anc)
            && meta.file_type().is_symlink()
        {
            return Err(DaemonError::PathRejected {
                reason: "symlink_not_allowed",
            });
        }
    }

    let parent_meta = std::fs::symlink_metadata(parent).map_err(|_| DaemonError::PathRejected {
        reason: "parent_dir_not_found",
    })?;
    if parent_meta.file_type().is_symlink() || !parent_meta.is_dir() {
        return Err(DaemonError::PathRejected {
            reason: "parent_not_real_directory",
        });
    }
    let canon_parent = std::fs::canonicalize(parent)?;
    Ok(canon_parent.join(file_name))
}

/// Hash an existing regular file with a hard size cap (rejecting symlinks, FIFOs, and directories).
fn hash_existing_file_bounded(target: &Path) -> Result<Option<String>, DaemonError> {
    use std::io::Read;

    let meta = match std::fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(DaemonError::Io(err)),
    };
    if meta.file_type().is_symlink() {
        return Err(DaemonError::PathRejected {
            reason: "target_is_symlink",
        });
    }
    if !meta.is_file() {
        return Err(DaemonError::PathRejected {
            reason: "target_not_regular_file",
        });
    }
    if meta.len() > MAX_BEFORE_HASH_BYTES {
        return Err(DaemonError::LimitExceeded {
            kind: "before_hash_bytes",
            limit: MAX_BEFORE_HASH_BYTES as usize,
            requested: usize::try_from(meta.len()).unwrap_or(usize::MAX),
        });
    }
    let mut file = std::fs::File::open(target)?;
    let mut buf = Vec::new();
    file.by_ref()
        .take(MAX_BEFORE_HASH_BYTES + 1)
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_BEFORE_HASH_BYTES {
        return Err(DaemonError::LimitExceeded {
            kind: "before_hash_bytes",
            limit: MAX_BEFORE_HASH_BYTES as usize,
            requested: buf.len(),
        });
    }
    Ok(Some(blake3::hash(&buf).to_hex().to_string()))
}

/// Adapt a generated CLUT buffer to match the target document's `ColorMode` when `clut_bits`
/// requests a lower-bit CLUT quantization (e.g. 4-bit CLUT into an `Indexed8` or `Rgba32` doc).
fn adapt_generated_buffer(
    buf: PixelBuffer,
    palette: &owo_pixel_core::Palette,
    target_mode: ColorMode,
) -> Result<PixelBuffer, DaemonError> {
    if buf.color_mode() == target_mode {
        return Ok(buf);
    }
    let w = buf.width();
    let h = buf.height();
    match (buf, target_mode) {
        (PixelBuffer::Indexed4(src), ColorMode::Indexed8) => {
            let mut dst = Indexed8Buffer::new_filled(w, h, 0)?;
            for y in 0..h {
                for x in 0..w {
                    dst.set(x, y, src.get(x, y)?)?;
                }
            }
            Ok(PixelBuffer::Indexed8(dst))
        }
        (PixelBuffer::Indexed4(src), ColorMode::Rgba32) => {
            let mut dst = Rgba32Buffer::new_filled(w, h, Rgba8::TRANSPARENT)?;
            for y in 0..h {
                for x in 0..w {
                    dst.set(x, y, palette.resolve(src.get(x, y)?))?;
                }
            }
            Ok(PixelBuffer::Rgba32(dst))
        }
        (PixelBuffer::Indexed8(src), ColorMode::Rgba32) => {
            let mut dst = Rgba32Buffer::new_filled(w, h, Rgba8::TRANSPARENT)?;
            for y in 0..h {
                for x in 0..w {
                    dst.set(x, y, palette.resolve(src.get(x, y)?))?;
                }
            }
            Ok(PixelBuffer::Rgba32(dst))
        }
        _ => Err(DaemonError::InvalidParams(
            "cannot adapt generated procgen buffer to document color_mode".into(),
        )),
    }
}

fn parse_mirror_mode(args: &Map<String, Value>) -> Result<MirrorMode, DaemonError> {
    match args.get("mirror_mode") {
        None => Ok(MirrorMode::None),
        Some(Value::String(s)) => match s.as_str() {
            "none" => Ok(MirrorMode::None),
            "x" => Ok(MirrorMode::Horizontal { axis_x: None }),
            "y" => Ok(MirrorMode::Vertical { axis_y: None }),
            "quad" => Ok(MirrorMode::Quad {
                axis_x: None,
                axis_y: None,
            }),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid mirror_mode '{other}' (expected 'none', 'x', 'y', or 'quad')"
            ))),
        },
        Some(_) => Err(DaemonError::InvalidParams(
            "mirror_mode must be a string ('none', 'x', 'y', or 'quad')".into(),
        )),
    }
}

fn parse_paint_dither_mode(
    args: &Map<String, Value>,
) -> Result<Option<CoreBayerMatrix>, DaemonError> {
    match args.get("dither_mode") {
        None => Ok(None),
        Some(Value::String(s)) => match s.as_str() {
            "none" => Ok(None),
            "bayer2x2" => Ok(Some(CoreBayerMatrix::Bayer2x2)),
            "bayer4x4" => Ok(Some(CoreBayerMatrix::Bayer4x4)),
            "bayer8x8" => Ok(Some(CoreBayerMatrix::Bayer8x8)),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid dither_mode '{other}' (expected 'none', 'bayer2x2', 'bayer4x4', or 'bayer8x8')"
            ))),
        },
        Some(_) => Err(DaemonError::InvalidParams(
            "dither_mode must be a string ('none', 'bayer2x2', 'bayer4x4', or 'bayer8x8')".into(),
        )),
    }
}

fn parse_optional_secondary_value(
    args: &Map<String, Value>,
    color_mode: ColorMode,
) -> Result<Option<PixelValue>, DaemonError> {
    match color_mode {
        ColorMode::Rgba32 => match args.get("secondary_rgba") {
            None => Ok(None),
            Some(_) => Ok(Some(PixelValue::Rgba(parse_rgba_field(
                args,
                "secondary_rgba",
            )?))),
        },
        ColorMode::Indexed4 | ColorMode::Indexed8 => match args.get("secondary_index") {
            None => Ok(None),
            Some(v) => {
                let idx = v
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| {
                        DaemonError::InvalidParams(
                            "secondary_index must be an integer 0..=255".into(),
                        )
                    })?;
                Ok(Some(PixelValue::Index(idx)))
            }
        },
    }
}

fn parse_selection_combine_mode(args: &Map<String, Value>) -> Result<SelectionOp, DaemonError> {
    match args.get("mode") {
        None => Ok(SelectionOp::Replace),
        Some(Value::String(s)) => match s.as_str() {
            "replace" => Ok(SelectionOp::Replace),
            "add" => Ok(SelectionOp::Add),
            "subtract" => Ok(SelectionOp::Subtract),
            "intersect" => Ok(SelectionOp::Intersect),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid selection mode '{other}' (expected 'replace', 'add', 'subtract', or 'intersect')"
            ))),
        },
        Some(_) => Err(DaemonError::InvalidParams("mode must be a string".into())),
    }
}

fn parse_vertex(val: &Value) -> Result<(i32, i32), DaemonError> {
    if let Some(arr) = val.as_array()
        && arr.len() == 2
        && let (Some(x), Some(y)) = (
            arr[0].as_i64().and_then(|v| i32::try_from(v).ok()),
            arr[1].as_i64().and_then(|v| i32::try_from(v).ok()),
        )
    {
        return Ok((x, y));
    }
    if let Some(obj) = val.as_object() {
        return Ok((req_i32(obj, "x")?, req_i32(obj, "y")?));
    }
    Err(DaemonError::InvalidParams(
        "each lasso vertex must be [x, y] or {x, y} with integer coordinates".into(),
    ))
}

fn combine_selection(
    existing: Option<&SelectionMask>,
    size: CanvasSize,
    incoming: &SelectionMask,
    op: SelectionOp,
) -> Result<SelectionMask, DaemonError> {
    let mut base = existing
        .filter(|m| m.size() == size)
        .cloned()
        .unwrap_or_else(|| SelectionMask::new_empty(size));
    base.combine(incoming, op)?;
    Ok(base)
}

fn expand_mirror_coords(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    mirror: MirrorMode,
    tile_wrap: bool,
) -> Vec<(i32, i32)> {
    let w64 = i64::from(width);
    let h64 = i64::from(height);
    let bx = if tile_wrap {
        i64::from(x).rem_euclid(w64)
    } else {
        i64::from(x)
    };
    let by = if tile_wrap {
        i64::from(y).rem_euclid(h64)
    } else {
        i64::from(y)
    };
    let mut raw: Vec<(i64, i64)> = Vec::with_capacity(4);
    raw.push((bx, by));
    if !matches!(mirror, MirrorMode::None) {
        let mx = (w64 - 1) - bx;
        let my = (h64 - 1) - by;
        match mirror {
            MirrorMode::None => {}
            MirrorMode::Horizontal { .. } => raw.push((mx, by)),
            MirrorMode::Vertical { .. } => raw.push((bx, my)),
            MirrorMode::Quad { .. } => {
                raw.push((mx, by));
                raw.push((bx, my));
                raw.push((mx, my));
            }
        }
    }
    let mut out = Vec::with_capacity(raw.len());
    for (cx, cy) in raw {
        let (rx, ry) = if tile_wrap {
            (cx.rem_euclid(w64), cy.rem_euclid(h64))
        } else {
            (cx, cy)
        };
        let pt = (
            rx.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            ry.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        );
        if !out.contains(&pt) {
            out.push(pt);
        }
    }
    out
}

fn apply_bayer_dither(
    matrix: Option<CoreBayerMatrix>,
    x: u16,
    y: u16,
    primary: PixelValue,
    secondary: Option<PixelValue>,
    density: u8,
    color_mode: ColorMode,
) -> PixelValue {
    let Some(m) = matrix else {
        return primary;
    };
    let sec = secondary.unwrap_or(match color_mode {
        ColorMode::Rgba32 => PixelValue::Rgba(Rgba8::TRANSPARENT),
        ColorMode::Indexed4 | ColorMode::Indexed8 => PixelValue::Index(0),
    });
    if density == 0 {
        return sec;
    }
    if density == 255 {
        return primary;
    }
    let t = u32::from(m.threshold(x, y));
    let levels = u32::from(m.levels());
    if t * 256 < u32::from(density) * levels {
        primary
    } else {
        sec
    }
}

#[allow(clippy::too_many_arguments)]
fn magic_wand_mask(
    doc: &Document,
    layer_id: LayerId,
    frame_id: FrameId,
    seed_x: i32,
    seed_y: i32,
    connectivity: Connectivity,
    contiguous: bool,
    tolerance: u8,
    wrap: bool,
) -> Result<SelectionMask, DaemonError> {
    if !wrap || (doc.wrap_x() && doc.wrap_y()) {
        return Ok(SelectionMask::from_magic_wand(
            doc,
            layer_id,
            frame_id,
            seed_x,
            seed_y,
            connectivity,
            contiguous,
            tolerance,
        )?);
    }
    let size = doc.size();
    let wi = i32::from(size.width());
    let hi = i32::from(size.height());
    let start_x = seed_x.rem_euclid(wi) as u16;
    let start_y = seed_y.rem_euclid(hi) as u16;
    let target = doc.get_pixel(layer_id, frame_id, i32::from(start_x), i32::from(start_y))?;
    let mut mask = SelectionMask::new_empty(size);
    if !contiguous {
        for y in 0..size.height() {
            for x in 0..size.width() {
                let px = doc.get_pixel(layer_id, frame_id, i32::from(x), i32::from(y))?;
                if pixel_within_tol(px, target, tolerance) {
                    mask.set(x, y, true);
                }
            }
        }
        return Ok(mask);
    }
    let mut visited = SelectionMask::new_empty(size);
    let mut stack = vec![(start_x, start_y)];
    visited.set(start_x, start_y, true);
    let offsets: &[(i32, i32)] = match connectivity {
        Connectivity::Four => &[(1, 0), (-1, 0), (0, 1), (0, -1)],
        Connectivity::Eight => &[
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ],
    };
    while let Some((cx, cy)) = stack.pop() {
        let px = doc.get_pixel(layer_id, frame_id, i32::from(cx), i32::from(cy))?;
        if !pixel_within_tol(px, target, tolerance) {
            continue;
        }
        mask.set(cx, cy, true);
        for &(dx, dy) in offsets {
            let nx = (i32::from(cx) + dx).rem_euclid(wi) as u16;
            let ny = (i32::from(cy) + dy).rem_euclid(hi) as u16;
            if !visited.contains(nx, ny) {
                visited.set(nx, ny, true);
                stack.push((nx, ny));
            }
        }
    }
    Ok(mask)
}

fn pixel_within_tol(a: PixelValue, b: PixelValue, tolerance: u8) -> bool {
    match (a, b) {
        (PixelValue::Index(ia), PixelValue::Index(ib)) => ia.abs_diff(ib) <= tolerance,
        (PixelValue::Rgba(ca), PixelValue::Rgba(cb)) => {
            ca.r.abs_diff(cb.r) <= tolerance
                && ca.g.abs_diff(cb.g) <= tolerance
                && ca.b.abs_diff(cb.b) <= tolerance
                && ca.a.abs_diff(cb.a) <= tolerance
        }
        _ => false,
    }
}

fn clip_buffer_to_selection(
    doc: &Document,
    layer_id: LayerId,
    frame_id: FrameId,
    mut generated: PixelBuffer,
    mask: &SelectionMask,
) -> Result<PixelBuffer, DaemonError> {
    let w = generated.width();
    let h = generated.height();
    for y in 0..h {
        for x in 0..w {
            if !mask.contains(x, y) {
                let prev = doc.get_pixel(layer_id, frame_id, i32::from(x), i32::from(y))?;
                generated.set_pixel(x, y, prev)?;
            }
        }
    }
    Ok(generated)
}

fn optional_export_dim(args: &Map<String, Value>, key: &str) -> Result<Option<u16>, DaemonError> {
    match args.get(key) {
        None => Ok(None),
        Some(v) => {
            let n = v
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .filter(|&n| (1..=MAX_CANVAS_DIM).contains(&n))
                .ok_or_else(|| {
                    DaemonError::InvalidParams(format!(
                        "{key} must be an integer in 1..={MAX_CANVAS_DIM}"
                    ))
                })?;
            Ok(Some(n))
        }
    }
}

/// Build a deterministic subset `Document` containing the frames selected by animation `tag_name`
/// (preserving color mode, palette, layer tree properties, cels, and frame durations).
fn subset_doc_for_tag(doc: &Document, tag_name: &str) -> Result<Document, DaemonError> {
    let tag = doc.tag(tag_name).ok_or_else(|| {
        DaemonError::InvalidParams(format!("animation tag '{tag_name}' not found"))
    })?;
    let seq = tag.frame_sequence();
    if seq.is_empty() {
        return Err(DaemonError::InvalidParams(format!(
            "animation tag '{tag_name}' resolves to zero frames"
        )));
    }

    let mut sub = Document::new(doc.size(), doc.color_mode())?;
    sub.set_palette(doc.palette().clone())?;
    sub.set_wrap(doc.wrap_x(), doc.wrap_y());

    // Mirror the full layer tree (preserving Group visibility, opacity, blend_mode, and hierarchy).
    let mut image_layer_map: Vec<(LayerId, LayerId)> = Vec::new();
    let placeholder_lid = sub.root_layers()[0];
    mirror_layer_tree(doc, doc.root_layers(), None, &mut sub, &mut image_layer_map)?;
    if !image_layer_map.is_empty() {
        sub.remove_layer(placeholder_lid)?;
    }

    // Create frames matching the expanded tag playback sequence and copy cels.
    for (out_idx, &src_frame_idx) in seq.iter().enumerate() {
        let src_frame = doc.frames().get(src_frame_idx).ok_or_else(|| {
            DaemonError::InvalidParams(format!(
                "animation tag '{tag_name}' frame index {src_frame_idx} out of bounds"
            ))
        })?;
        let dst_fid = if out_idx == 0 {
            sub.set_frame_duration(0, src_frame.duration_ms)?;
            sub.frame_id(0)?
        } else {
            sub.add_frame(src_frame.duration_ms)?
        };
        let src_fid = src_frame.id;
        for &(src_lid, dst_lid) in &image_layer_map {
            if let Some(cel) = doc.cel(src_lid, src_fid)
                && let Some(buf) = doc.cel_buffer(cel.data_id)
            {
                sub.put_cel(dst_lid, dst_fid, cel.x, cel.y, buf.clone())?;
                sub.set_cel_opacity(dst_lid, dst_fid, cel.opacity)?;
            }
        }
    }
    // `seq` already expanded Reverse/PingPong order, so record Forward to avoid double-applying it.
    sub.add_tag(
        tag.name.clone(),
        0,
        seq.len().saturating_sub(1),
        TagDirection::Forward,
    )?;
    Ok(sub)
}

fn mirror_layer_tree(
    src_doc: &Document,
    roots: &[LayerId],
    dst_parent: Option<LayerId>,
    dst_doc: &mut Document,
    image_layer_map: &mut Vec<(LayerId, LayerId)>,
) -> Result<(), DaemonError> {
    for &src_lid in roots {
        let Some(src_layer) = src_doc.layer(src_lid) else {
            continue;
        };
        let dst_lid = dst_doc.add_layer(src_layer.name(), src_layer.kind(), dst_parent)?;
        dst_doc.set_layer_visible(dst_lid, src_layer.visible())?;
        dst_doc.set_layer_opacity(dst_lid, src_layer.opacity())?;
        dst_doc.set_layer_blend_mode(dst_lid, src_layer.blend_mode())?;
        if src_layer.kind() == LayerKind::Image {
            image_layer_map.push((src_lid, dst_lid));
        }
        if !src_layer.children().is_empty() {
            mirror_layer_tree(
                src_doc,
                src_layer.children(),
                Some(dst_lid),
                dst_doc,
                image_layer_map,
            )?;
        }
    }
    Ok(())
}

fn resize_document_deterministic(
    src: &Document,
    new_size: CanvasSize,
    preserve_pixels: bool,
    limits: owo_pixel_core::DocumentLimits,
) -> Result<Document, DaemonError> {
    let mut dst = Document::new_with_limits(new_size, src.color_mode(), limits)?;
    dst.set_palette(src.palette().clone())?;
    dst.set_wrap(src.wrap_x(), src.wrap_y());

    let default_root = dst.root_layers().first().copied();
    let mut image_layer_map = Vec::new();
    let mut reused_default = false;
    if let Some(def_lid) = default_root
        && let Some(&first_src_lid) = src.root_layers().first()
        && let Some(first_src) = src.layer(first_src_lid)
        && first_src.kind() == LayerKind::Image
    {
        dst.rename_layer(def_lid, first_src.name())?;
        dst.set_layer_visible(def_lid, first_src.visible())?;
        dst.set_layer_opacity(def_lid, first_src.opacity())?;
        dst.set_layer_blend_mode(def_lid, first_src.blend_mode())?;
        image_layer_map.push((first_src_lid, def_lid));
        reused_default = true;
        if src.root_layers().len() > 1 {
            mirror_layer_tree(
                src,
                &src.root_layers()[1..],
                None,
                &mut dst,
                &mut image_layer_map,
            )?;
        }
    } else {
        mirror_layer_tree(src, src.root_layers(), None, &mut dst, &mut image_layer_map)?;
    }
    if !reused_default
        && let Some(def_lid) = default_root
        && dst.layer_count() > 1
    {
        dst.remove_layer(def_lid)?;
    }

    // Preserve layer locked state after mirroring (locked layers cannot be mutated during setup).
    let copy_w = src.size().width().min(new_size.width());
    let copy_h = src.size().height().min(new_size.height());

    for (f_idx, src_frame) in src.frames().iter().enumerate() {
        let dst_fid = if f_idx == 0 {
            dst.set_frame_duration(0, src_frame.duration_ms)?;
            dst.frame_id(0)?
        } else {
            dst.add_frame(src_frame.duration_ms)?
        };
        if preserve_pixels {
            for &(src_lid, dst_lid) in &image_layer_map {
                let Some(cel) = src.cel(src_lid, src_frame.id) else {
                    continue;
                };
                for y in 0..copy_h {
                    for x in 0..copy_w {
                        let px =
                            src.get_pixel(src_lid, src_frame.id, i32::from(x), i32::from(y))?;
                        let is_empty = match px {
                            PixelValue::Rgba(c) => c.a == 0,
                            PixelValue::Index(i) => i == 0,
                        };
                        if !is_empty {
                            dst.set_pixel(dst_lid, dst_fid, i32::from(x), i32::from(y), px)?;
                        }
                    }
                }
                if dst.cel(dst_lid, dst_fid).is_some() {
                    dst.set_cel_opacity(dst_lid, dst_fid, cel.opacity)?;
                }
            }
        }
    }

    for &(src_lid, dst_lid) in &image_layer_map {
        if let Some(src_layer) = src.layer(src_lid)
            && src_layer.locked()
        {
            dst.set_layer_locked(dst_lid, true)?;
        }
    }

    for tag in src.tags() {
        dst.add_tag(
            tag.name.clone(),
            tag.from_frame,
            tag.to_frame,
            tag.direction,
        )?;
    }

    Ok(dst)
}

fn collect_layers_recursive(
    doc: &Document,
    ids: &[LayerId],
    parent_id: Option<u32>,
    out: &mut Vec<Value>,
) {
    for &id in ids {
        let Some(layer) = doc.layer(id) else {
            continue;
        };
        let child_ids: Vec<u32> = layer.children().iter().map(|c| c.0).collect();
        out.push(json!({
            "id": layer.id().0,
            "name": layer.name(),
            "kind": match layer.kind() {
                LayerKind::Image => "image",
                LayerKind::Group => "group",
            },
            "parent_id": parent_id,
            "children": child_ids,
            "visible": layer.visible(),
            "locked": layer.locked(),
            "opacity": layer.opacity(),
            "blend_mode": format_blend_mode(layer.blend_mode()),
        }));
        if !layer.children().is_empty() {
            collect_layers_recursive(doc, layer.children(), Some(layer.id().0), out);
        }
    }
}

fn collect_layer_ids_recursive(
    doc: &Document,
    ids: &[LayerId],
    out: &mut std::collections::BTreeSet<u32>,
) {
    for &id in ids {
        if let Some(layer) = doc.layer(id) {
            out.insert(id.0);
            if !layer.children().is_empty() {
                collect_layer_ids_recursive(doc, layer.children(), out);
            }
        }
    }
}

fn collect_image_layer_ids_recursive(doc: &Document, ids: &[LayerId], out: &mut Vec<LayerId>) {
    for &id in ids {
        if let Some(layer) = doc.layer(id) {
            if layer.kind() == LayerKind::Image {
                out.push(id);
            }
            if !layer.children().is_empty() {
                collect_image_layer_ids_recursive(doc, layer.children(), out);
            }
        }
    }
}

/// Zero-dependency RFC 4648 standard Base64 encoder for inline PNG preview payloads.
fn encode_base64_std(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn parse_optional_parent_id(args: &Map<String, Value>) -> Result<Option<LayerId>, DaemonError> {
    match args.get("parent_id") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let raw = v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n >= 1)
                .ok_or_else(|| {
                    DaemonError::InvalidParams("parent_id must be a positive integer".into())
                })?;
            Ok(Some(LayerId(raw)))
        }
    }
}

fn parse_points_array(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Vec<(i32, i32)>, DaemonError> {
    let raw = args
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| DaemonError::InvalidParams(format!("{key} must be an array of points")))?;
    if raw.is_empty() {
        return Err(DaemonError::InvalidParams(format!(
            "{key} must contain at least one point"
        )));
    }
    if raw.len() > MAX_BATCH_EDITS {
        return Err(DaemonError::LimitExceeded {
            kind: "draw_tool_points",
            limit: MAX_BATCH_EDITS,
            requested: raw.len(),
        });
    }
    let mut pts = Vec::with_capacity(raw.len());
    for item in raw {
        pts.push(parse_vertex(item)?);
    }
    Ok(pts)
}

fn parse_brush_fill(args: &Map<String, Value>, mode: ColorMode) -> Result<BrushFill, DaemonError> {
    let primary = parse_pixel_value(args, mode)?;
    let dither = parse_paint_dither_mode(args)?;
    match dither {
        None => Ok(BrushFill::Solid(primary)),
        Some(matrix) => {
            let density = match args.get("dither_density") {
                None => 128u8,
                Some(v) => v
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| {
                        DaemonError::InvalidParams(
                            "dither_density must be an integer 0..=255".into(),
                        )
                    })?,
            };
            let secondary = parse_optional_secondary_value(args, mode)?.unwrap_or(match mode {
                ColorMode::Rgba32 => PixelValue::Rgba(Rgba8::TRANSPARENT),
                ColorMode::Indexed4 | ColorMode::Indexed8 => PixelValue::Index(0),
            });
            Ok(BrushFill::BayerDither {
                matrix,
                primary,
                secondary,
                density,
            })
        }
    }
}

fn parse_shape_fill_mode(args: &Map<String, Value>) -> Result<ShapeFillMode, DaemonError> {
    match args.get("shape_mode") {
        None => Ok(ShapeFillMode::Outline),
        Some(Value::String(s)) => match s.as_str() {
            "outline" => Ok(ShapeFillMode::Outline),
            "filled" => Ok(ShapeFillMode::Filled),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid shape_mode '{other}' (expected 'outline' or 'filled')"
            ))),
        },
        Some(_) => Err(DaemonError::InvalidParams(
            "shape_mode must be 'outline' or 'filled'".into(),
        )),
    }
}

fn parse_optional_core_bayer(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Option<CoreBayerMatrix>, DaemonError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => match s.as_str() {
            "none" => Ok(None),
            "bayer2x2" => Ok(Some(CoreBayerMatrix::Bayer2x2)),
            "bayer4x4" => Ok(Some(CoreBayerMatrix::Bayer4x4)),
            "bayer8x8" => Ok(Some(CoreBayerMatrix::Bayer8x8)),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid {key} '{other}' (expected 'none', 'bayer2x2', 'bayer4x4', or 'bayer8x8')"
            ))),
        },
        Some(_) => Err(DaemonError::InvalidParams(format!(
            "{key} must be a string"
        ))),
    }
}

fn parse_rgba_value(val: &Value) -> Result<Rgba8, DaemonError> {
    let arr = val
        .as_array()
        .ok_or_else(|| DaemonError::InvalidParams("RGBA entry must be [r,g,b,a]".into()))?;
    if arr.len() != 4 {
        return Err(DaemonError::InvalidParams(
            "RGBA entry must have exactly 4 components".into(),
        ));
    }
    let mut c = [0u8; 4];
    for (idx, item) in arr.iter().enumerate() {
        c[idx] = item
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| {
                DaemonError::InvalidParams("RGBA components must be integers in 0..=255".into())
            })?;
    }
    Ok(Rgba8::new(c[0], c[1], c[2], c[3]))
}

fn parse_palette_field(
    args: &Map<String, Value>,
    key: &str,
    mode: ColorMode,
) -> Result<Palette, DaemonError> {
    let arr = args.get(key).and_then(Value::as_array).ok_or_else(|| {
        DaemonError::InvalidParams(format!("{key} must be an array of [r,g,b,a]"))
    })?;
    if arr.is_empty() || arr.len() > 256 {
        return Err(DaemonError::InvalidParams(format!(
            "{key} must contain 1..=256 RGBA entries"
        )));
    }
    let mut entries = Vec::with_capacity(arr.len());
    for item in arr {
        entries.push(parse_rgba_value(item)?);
    }
    let transparent_index = entries.iter().position(|c| c.a == 0).map(|i| i as u8);
    Ok(Palette::new(mode, entries, transparent_index)?)
}

fn build_cel_buffer_from_json(
    w: u16,
    h: u16,
    mode: ColorMode,
    raw_pixels: &[Value],
) -> Result<PixelBuffer, DaemonError> {
    match mode {
        ColorMode::Rgba32 => {
            let mut buf = Rgba32Buffer::new_filled(w, h, Rgba8::TRANSPARENT)?;
            for (idx, item) in raw_pixels.iter().enumerate() {
                let x = (idx % usize::from(w)) as u16;
                let y = (idx / usize::from(w)) as u16;
                buf.set(x, y, parse_rgba_value(item)?)?;
            }
            Ok(PixelBuffer::Rgba32(buf))
        }
        ColorMode::Indexed8 => {
            let mut buf = Indexed8Buffer::new_filled(w, h, 0)?;
            for (idx, item) in raw_pixels.iter().enumerate() {
                let x = (idx % usize::from(w)) as u16;
                let y = (idx / usize::from(w)) as u16;
                let p = item
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| {
                        DaemonError::InvalidParams(
                            "indexed8 cel pixel must be integer 0..=255".into(),
                        )
                    })?;
                buf.set(x, y, p)?;
            }
            Ok(PixelBuffer::Indexed8(buf))
        }
        ColorMode::Indexed4 => {
            let mut buf = Indexed4Buffer::new_filled(w, h, 0)?;
            for (idx, item) in raw_pixels.iter().enumerate() {
                let x = (idx % usize::from(w)) as u16;
                let y = (idx / usize::from(w)) as u16;
                let p = item
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .filter(|&n| n < 16)
                    .ok_or_else(|| {
                        DaemonError::InvalidParams(
                            "indexed4 cel pixel must be integer 0..=15".into(),
                        )
                    })?;
                buf.set(x, y, p)?;
            }
            Ok(PixelBuffer::Indexed4(buf))
        }
    }
}
