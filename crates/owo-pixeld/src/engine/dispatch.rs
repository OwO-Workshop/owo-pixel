//! Command dispatch, document/layer/frame/palette mutations, history, and inspection handlers.

use owo_pixel_core::{
    CanvasSize, CommandBus, Document, FrameId, LayerId, LayerKind, PixelCommand, PixelValue,
    TagDirection,
};
use owo_pixel_io::encode_frame_png;
use owo_pixel_procgen::BiomePreset;
use serde_json::{Map, Value, json};

use crate::abilities::{TOPIC_DOC_CHANGED, TOPIC_LOCK_CHANGED};
use crate::error::DaemonError;

use super::export::encode_base64_std;
use super::parse::{
    format_actor, format_color_mode, opt_bool_default, opt_str_default, optional_bounded_str,
    parse_actor, parse_blend_mode, parse_color_mode, parse_optional_core_bayer,
    parse_optional_parent_id, parse_palette_field, parse_rgba_field, req_bool, req_str, req_u8,
    req_u16, req_u32, req_u32_default, validate_doc_id,
};
use super::tools::{
    collect_image_layer_ids_recursive, collect_layers_recursive, resize_document_deterministic,
};
use super::{
    DirtyRectJson, MAX_INLINE_PREVIEW_B64_BYTES, MAX_OPEN_DOCUMENTS, MAX_READ_REGION_DIM,
    MAX_RESIZE_SNAPSHOTS, PixelEngine, PixelEventNotification, ResizeSnapshot,
};

impl PixelEngine {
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
    pub(super) fn cmd_doc_create(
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

    pub(super) fn cmd_doc_list(&self) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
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

    pub(super) fn cmd_doc_close(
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

    pub(super) fn cmd_set_wrap(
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

    pub(super) fn cmd_doc_inspect(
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

    pub(super) fn cmd_layer_list(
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

    pub(super) fn cmd_palette_get(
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

    pub(super) fn cmd_frame_render(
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

    pub(super) fn cmd_preset_list(&self) -> Value {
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

    pub(super) fn cmd_history_list(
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

    pub(super) fn cmd_lock_engage(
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

    pub(super) fn cmd_lock_release(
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

    pub(super) fn cmd_layer_mutate(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = req_str(args, "op")?;

        let mut add_parent: Option<LayerId> = None;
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
                add_parent = parent;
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
            let children = match add_parent {
                Some(pid) => bus.doc().layer(pid).map(|l| l.children()),
                None => Some(bus.doc().root_layers()),
            };
            children
                .and_then(|list| list.last().copied())
                .map(|id| id.0)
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

    pub(super) fn cmd_frame_mutate(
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
                    if doc.is_layer_effectively_locked(lid)? {
                        continue;
                    }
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

    pub(super) fn cmd_palette_set(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let actor = parse_actor(args)?;
        self.takeover.check_write_allowed(&actor, now_ms)?;
        let doc_id = req_str(args, "doc_id")?.to_owned();
        let op = opt_str_default(args, "op", "set_entry")?;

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
                let remap_pixels = opt_bool_default(args, "remap_pixels", false)?;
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
        // Keep canonical `"palette_set"` label so `owo ui pixel` live-syncs all palette mutations.
        let notif = self.build_event_notif(&doc_id, &ev, None, None, Some("palette_set".into()));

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

    pub(super) fn cmd_undo_redo(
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

    pub(super) fn cmd_doc_resize(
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

    pub(super) fn cmd_read_region(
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

    pub(super) fn cmd_undo_redo_dispatch(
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
}
