//! Drawing tools, batch painting, cel transforms, selection operations, and procgen handlers.

use owo_pixel_core::{
    BrushFill, CanvasSize, ColorMode, Connectivity, Document, FlipAxis, FrameId, Indexed8Buffer,
    LayerId, LayerKind, MAX_CANVAS_DIM, MirrorMode, PixelBuffer, PixelCommand, PixelEdit,
    PixelValue, Rgba8, Rgba32Buffer, Rotate90, SelectionMask, SelectionOp, ToolOptions,
    expand_mirror_coords,
};
use owo_pixel_procgen::{BayerMatrix, BiomePreset, generate_preset, generate_preset_with_palette};
use serde_json::{Map, Value, json};

use crate::abilities::TOPIC_DOC_CHANGED;
use crate::error::DaemonError;

use super::parse::{
    build_cel_buffer_from_json, format_actor, format_blend_mode, opt_bool_default, opt_i32_default,
    optional_bounded_str, parse_actor, parse_brush_fill, parse_mirror_mode,
    parse_optional_core_bayer, parse_optional_secondary_value, parse_palette_field,
    parse_pixel_value, parse_points_array, parse_selection_combine_mode, parse_shape_fill_mode,
    parse_vertex, req_i32, req_str, req_u8, req_u16, req_u32, req_u32_default,
};
use super::{
    DirtyRectJson, MAX_BATCH_EDITS, MAX_LASSO_VERTICES, MAX_READ_REGION_DIM, PixelEngine,
    PixelEventNotification,
};

impl PixelEngine {
    pub(super) fn cmd_paint_batch(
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
        let dither_mode = parse_optional_core_bayer(args, "dither_mode")?;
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

            for (px, py) in expand_mirror_coords(x, y, canvas_size, mirror_mode, tile_wrap) {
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
                let value = match dither_mode {
                    None => primary,
                    Some(matrix) => {
                        let secondary = secondary_value.unwrap_or(match color_mode {
                            ColorMode::Rgba32 => PixelValue::Rgba(Rgba8::TRANSPARENT),
                            ColorMode::Indexed4 | ColorMode::Indexed8 => PixelValue::Index(0),
                        });
                        BrushFill::BayerDither {
                            matrix,
                            primary,
                            secondary,
                            density: dither_density,
                        }
                        .sample(ux, uy)?
                    }
                };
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

    pub(super) fn cmd_draw_tool(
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
                let pixel_perfect = opt_bool_default(args, "pixel_perfect", false)?;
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
                let pixel_perfect = opt_bool_default(args, "pixel_perfect", false)?;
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

    pub(super) fn cmd_cel_op(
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

        let (cmd, target_frame_id) = match op {
            "put" => {
                let x = opt_i32_default(args, "x", 0)?;
                let y = opt_i32_default(args, "y", 0)?;
                let w = req_u16(args, "w")?;
                let h = req_u16(args, "h")?;
                if w == 0 || h == 0 {
                    return Err(DaemonError::InvalidParams(
                        "cel_op put requires w >= 1 and h >= 1".into(),
                    ));
                }
                if w > MAX_READ_REGION_DIM || h > MAX_READ_REGION_DIM {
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
                (
                    PixelCommand::PutCel {
                        layer_id,
                        frame_id,
                        x,
                        y,
                        buffer,
                    },
                    frame_id,
                )
            }
            "remove" => (PixelCommand::RemoveCel { layer_id, frame_id }, frame_id),
            "link" => {
                let src_frame_id = FrameId(req_u32(args, "src_frame_id")?);
                let dst_frame_id = FrameId(req_u32(args, "dst_frame_id")?);
                (
                    PixelCommand::LinkCel {
                        layer_id,
                        src_frame_id,
                        dst_frame_id,
                    },
                    dst_frame_id,
                )
            }
            "unlink" => (PixelCommand::UnlinkCel { layer_id, frame_id }, frame_id),
            "set_opacity" => (
                PixelCommand::SetCelOpacity {
                    layer_id,
                    frame_id,
                    opacity: req_u8(args, "opacity")?,
                },
                frame_id,
            ),
            "trim" => (PixelCommand::TrimCel { layer_id, frame_id }, frame_id),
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
            Some(target_frame_id.0),
            Some(format!("cel.{op}")),
        );
        Ok((
            json!({
                "doc_id": doc_id,
                "op": op,
                "layer_id": layer_id.0,
                "frame_id": target_frame_id.0,
                "revision": revision,
                "dirty_rect": ev.dirty_rect.map(DirtyRectJson::from),
            }),
            vec![notif],
        ))
    }

    pub(super) fn cmd_transform_cel(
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

    pub(super) fn cmd_selection_op(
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
                let built = SelectionMask::from_magic_wand_with_wrap(
                    doc,
                    layer_id,
                    frame_id,
                    seed_x,
                    seed_y,
                    connectivity,
                    contiguous,
                    tolerance,
                    wrap || doc.wrap_x(),
                    wrap || doc.wrap_y(),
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

    pub(super) fn cmd_noise_generate(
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
}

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

pub(super) fn mirror_layer_tree(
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

pub(super) fn resize_document_deterministic(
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

pub(super) fn collect_layers_recursive(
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

pub(super) fn collect_image_layer_ids_recursive(
    doc: &Document,
    ids: &[LayerId],
    out: &mut Vec<LayerId>,
) {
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
