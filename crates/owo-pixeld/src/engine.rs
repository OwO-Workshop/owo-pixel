//! Authoritative document session manager, `PixelEvent` / `DirtyRect` event builder,
//! confined workspace exporter, and deterministic transcript replay engine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use owo_pixel_core::{
    ActorId, CanvasSize, ColorMode, CommandBus, DirtyRect, Document, FrameId, LayerId, LayerKind,
    PixelCommand, PixelEdit, PixelEvent, PixelEventKind, PixelValue, Rgba8,
};
use owo_pixel_io::{
    OpixMetadata, encode_document, encode_frame_png, export_png_atomic, save_opix_atomic,
};
use owo_pixel_procgen::{BayerMatrix, BiomePreset, generate_preset};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::config::PixelConfig;
use crate::error::DaemonError;
use crate::paths::resolve_workspace_path;
use crate::takeover::HumanTakeoverLock;

/// Hard upper bound on simultaneously open documents in a single daemon instance.
pub const MAX_OPEN_DOCUMENTS: usize = 64;
/// Maximum edits permitted inside a single `pixel.paint_batch` RPC call.
pub const MAX_BATCH_EDITS: usize = 4_096;
/// Maximum event payload bytes (`SPEC.md` §6.7: `4 KiB`).
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 4_096;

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

/// Authoritative in-memory document + takeover-lock engine inside `libexec/owo-pixeld`.
#[derive(Debug)]
pub struct PixelEngine {
    config: PixelConfig,
    allowed_roots: Vec<PathBuf>,
    docs: BTreeMap<String, CommandBus>,
    takeover: HumanTakeoverLock,
    next_doc_seq: u64,
    event_seq: u64,
}

impl PixelEngine {
    /// Construct a new engine from validated [`PixelConfig`] and resolved workspace roots.
    pub fn new(config: PixelConfig, allowed_roots: Vec<PathBuf>) -> Result<Self, DaemonError> {
        config.validate()?;
        let takeover = HumanTakeoverLock::new(
            config.takeover_lock.idle_release_secs,
            config.takeover_lock.engage_on_pointer_down,
        );
        Ok(Self {
            config,
            allowed_roots,
            docs: BTreeMap::new(),
            takeover,
            next_doc_seq: 1,
            event_seq: 1,
        })
    }

    #[must_use]
    pub const fn config(&self) -> &PixelConfig {
        &self.config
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
            "pixel.layer_mutate" => self.cmd_layer_mutate(args, now_ms),
            "pixel.frame_mutate" => self.cmd_frame_mutate(args, now_ms),
            "pixel.palette_set" => self.cmd_palette_set(args, now_ms),
            "pixel.noise_generate" => self.cmd_noise_generate(args, now_ms),
            "pixel.undo" => self.cmd_undo(args, now_ms),
            "pixel.redo" => self.cmd_redo(args, now_ms),
            "pixel.export_workspace" => self.cmd_export_workspace(args, now_ms),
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
        let actor = parse_actor(args, true)?;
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
            topic: "pixel.doc.changed".to_owned(),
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
        let layers: Vec<Value> = doc
            .root_layers()
            .iter()
            .filter_map(|id| doc.layer(*id))
            .map(|layer| {
                json!({
                    "id": layer.id().0,
                    "name": layer.name(),
                    "kind": match layer.kind() {
                        LayerKind::Image => "image",
                        LayerKind::Group => "group",
                    },
                    "visible": layer.visible(),
                    "locked": layer.locked(),
                    "opacity": layer.opacity(),
                })
            })
            .collect();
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
        let frame_index = args.get("frame_index").and_then(Value::as_u64).unwrap_or(0) as usize;
        let doc = bus.doc();
        let frame = doc.frames().get(frame_index).ok_or_else(|| {
            DaemonError::InvalidParams(format!("frame_index {frame_index} out of bounds"))
        })?;
        let png = encode_frame_png(doc, frame_index)?;
        let png_blake3 = blake3::hash(&png).to_hex().to_string();
        Ok((
            json!({
                "doc_id": doc_id,
                "frame_id": frame.id.0,
                "width": doc.size().width(),
                "height": doc.size().height(),
                "png_bytes": png.len(),
                "png_blake3": png_blake3,
            }),
            Vec::new(),
        ))
    }

    fn cmd_preset_list(&self) -> Value {
        let biomes: Vec<&str> = BiomePreset::ALL.iter().map(|p| p.id()).collect();
        json!({
            "biomes": biomes,
            "clut_presets": ["engine_clut4_64", "engine_clut8_64", "engine_clut4_128", "engine_clut8_128"],
            "buddy_presets": ["owo_buddy_16x16"],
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
        let actor = parse_actor(args, false)?;
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("pointer_down");
        let status = self.takeover.engage(&actor, now_ms, reason)?;
        let notif = PixelEventNotification {
            topic: "pixel.lock.changed".to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: None,
            revision: 0,
            actor: format_actor(&actor),
            batch_id: None,
            dirty_rect: None,
            layer_id: None,
            frame_id: None,
            kind: "takeover_engaged".to_owned(),
            label: Some(reason.to_owned()),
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
        let actor = parse_actor(args, false)?;
        let status = self.takeover.release(&actor, now_ms)?;
        let notif = PixelEventNotification {
            topic: "pixel.lock.changed".to_owned(),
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
        let actor = parse_actor(args, true)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;

        let doc_id = req_str(args, "doc_id")?.to_owned();
        let label = args
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("paint_batch")
            .to_owned();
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

        let color_mode = self.get_doc(&doc_id)?.doc().color_mode();
        let mut pixels = Vec::with_capacity(edits_val.len());
        for entry in edits_val {
            let obj = entry
                .as_object()
                .ok_or_else(|| DaemonError::InvalidParams("each edit must be an object".into()))?;
            let x = req_i32(obj, "x")?;
            let y = req_i32(obj, "y")?;
            let value = parse_pixel_value(obj, color_mode)?;
            pixels.push(PixelEdit { x, y, value });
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
            }),
            vec![notif],
        ))
    }

    fn cmd_layer_mutate(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args, true)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = req_str(args, "op")?;

        let cmd = match op {
            "add" => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Layer")
                    .to_owned();
                PixelCommand::AddLayer {
                    name,
                    kind: LayerKind::Image,
                    parent: None,
                }
            }
            "remove" => PixelCommand::RemoveLayer {
                layer_id: LayerId(req_u32(args, "layer_id")?),
            },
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
        let notif = self.build_event_notif(&doc_id, &ev, None, None, Some(format!("layer.{op}")));

        Ok((
            json!({
                "doc_id": doc_id,
                "revision": revision,
                "layer_count": layer_count,
            }),
            vec![notif],
        ))
    }

    fn cmd_frame_mutate(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args, true)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = req_str(args, "op")?;

        let cmd = match op {
            "add" => PixelCommand::AddFrame {
                duration_ms: req_u32_default(args, "duration_ms", 100)?,
            },
            "remove" => PixelCommand::RemoveFrame {
                index: req_u32(args, "index")? as usize,
            },
            "set_duration" => PixelCommand::SetFrameDuration {
                index: req_u32(args, "index")? as usize,
                duration_ms: req_u32(args, "duration_ms")?,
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
        let actor = parse_actor(args, true)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let index = req_u8(args, "index")?;
        let color = parse_rgba_field(args, "rgba")?;

        let bus = self.get_doc_mut(&doc_id)?;
        let ev = bus.execute(actor, None, PixelCommand::SetPaletteEntry { index, color })?;
        let revision = bus.revision();
        let notif = self.build_event_notif(&doc_id, &ev, None, None, Some("palette_set".into()));

        Ok((
            json!({ "doc_id": doc_id, "revision": revision, "index": index }),
            vec![notif],
        ))
    }

    fn cmd_noise_generate(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args, true)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let preset_str = req_str(args, "preset")?;
        let preset = BiomePreset::parse(preset_str).ok_or_else(|| {
            DaemonError::InvalidParams(format!("unknown biome preset '{preset_str}'"))
        })?;
        let seed = args
            .get("seed")
            .and_then(Value::as_u64)
            .ok_or_else(|| DaemonError::InvalidParams("seed must be an unsigned integer".into()))?;
        let layer_id = LayerId(req_u32_default(args, "layer_id", 1)?);
        let frame_id = FrameId(req_u32_default(args, "frame_id", 1)?);

        let (width, height, color_mode) = {
            let doc = self.get_doc(&doc_id)?.doc();
            (doc.size().width(), doc.size().height(), doc.color_mode())
        };
        let generated = generate_preset(
            preset,
            seed,
            width,
            height,
            color_mode,
            BayerMatrix::Bayer4x4,
        )?;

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
                        buffer: generated.buffer,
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
                "batch_id": batch_id.0,
                "revision": revision,
                "dirty_rect": commit_ev.dirty_rect.map(DirtyRectJson::from),
            }),
            vec![notif],
        ))
    }

    fn cmd_undo(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args, true)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let bus = self.get_doc_mut(&doc_id)?;
        let ev = bus.undo(actor)?;
        let revision = bus.revision();
        let undo_len = bus.undo_len();
        let redo_len = bus.redo_len();
        let notif = self.build_event_notif(&doc_id, &ev, None, None, Some("undo".into()));

        Ok((
            json!({
                "doc_id": doc_id,
                "revision": revision,
                "undo_len": undo_len,
                "redo_len": redo_len,
                "dirty_rect": ev.dirty_rect.map(DirtyRectJson::from),
            }),
            vec![notif],
        ))
    }

    fn cmd_redo(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args, true)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let bus = self.get_doc_mut(&doc_id)?;
        let ev = bus.redo(actor)?;
        let revision = bus.revision();
        let undo_len = bus.undo_len();
        let redo_len = bus.redo_len();
        let notif = self.build_event_notif(&doc_id, &ev, None, None, Some("redo".into()));

        Ok((
            json!({
                "doc_id": doc_id,
                "revision": revision,
                "undo_len": undo_len,
                "redo_len": redo_len,
                "dirty_rect": ev.dirty_rect.map(DirtyRectJson::from),
            }),
            vec![notif],
        ))
    }

    fn cmd_export_workspace(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args, true)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let raw_path = req_str(args, "path")?;
        let format = args.get("format").and_then(Value::as_str).unwrap_or("opix");

        let (confined_root, resolved) =
            resolve_workspace_path(&self.allowed_roots, Path::new(raw_path))?;
        let bus = self.get_doc(&doc_id)?;
        let doc = bus.doc();
        let revision = bus.revision();

        match format {
            "opix" => {
                save_opix_atomic(
                    &resolved,
                    doc,
                    &OpixMetadata::default(),
                    Some(&confined_root),
                )?;
            }
            "png" => {
                if doc.frames().is_empty() {
                    return Err(DaemonError::InvalidParams("document has no frames".into()));
                }
                export_png_atomic(&resolved, doc, 0, Some(&confined_root))?;
            }
            other => {
                return Err(DaemonError::InvalidParams(format!(
                    "unsupported export format '{other}' (expected 'opix' or 'png')"
                )));
            }
        }

        let notif = PixelEventNotification {
            topic: "pixel.doc.changed".to_owned(),
            seq: self.alloc_event_seq(),
            doc_id: Some(doc_id.clone()),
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

        Ok((
            json!({
                "doc_id": doc_id,
                "format": format,
                "path": resolved.to_string_lossy(),
                "revision": revision,
            }),
            vec![notif],
        ))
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
            topic: "pixel.dirty_rect".to_owned(),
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

fn parse_actor(args: &Map<String, Value>, default_agent: bool) -> Result<ActorId, DaemonError> {
    match args.get("actor").and_then(Value::as_str) {
        None => {
            if default_agent {
                Ok(ActorId::agent("default")?)
            } else {
                Ok(ActorId::Human)
            }
        }
        Some("human") => Ok(ActorId::Human),
        Some(raw) => {
            let session = raw.strip_prefix("agent:").unwrap_or(raw);
            Ok(ActorId::agent(session)?)
        }
    }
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
