//! Workspace/privileged exports, config writes, and Pillar 5 micro-approval execution.

use std::path::{Path, PathBuf};

use owo_pixel_core::{ActorId, ColorMode, Document, LayerId, MAX_CANVAS_DIM, TagDirection};
use owo_pixel_io::{
    AsepriteJsonOptions, ClutExportOptions, GifExportOptions, GifLoopCount,
    OWO_BUDDY_FRAMES_PER_POSE, OWO_BUDDY_LOGICAL_SIZE, OWO_BUDDY_MAX_COLORS_PER_FRAME,
    OWO_BUDDY_POSE_COUNT, OWO_MUX_AMBIENT_DEFAULT_FPS, OpixMetadata, OwoBuddyOptions,
    OwoMuxAmbientOptions, SpriteSheetLayout, encode_document, encode_frame_png,
    encode_owo_engine_clut, export_aseprite_spritesheet_atomic, export_gif_atomic,
    export_owo_buddy_atomic, export_owo_engine_clut_atomic, export_owo_mux_ambient_atomic,
    export_png_atomic, export_spritesheet_png_atomic, save_aseprite_atomic, save_opix_atomic,
    write_atomic,
};
use serde_json::{Map, Value, json};

use crate::abilities::TOPIC_DOC_CHANGED;
use crate::config::PixelConfig;
use crate::error::DaemonError;
use crate::paths::{
    default_config_path, expand_tilde, reject_traversal_or_control, resolve_workspace_path,
};
use crate::policy::ApprovalRequirements;

use super::parse::{
    format_actor, format_color_mode, optional_bounded_str, parse_actor, req_str, req_u32_default,
};
use super::tools::mirror_layer_tree;
use super::{MAX_BEFORE_HASH_BYTES, PixelEngine, PixelEventNotification};

impl PixelEngine {
    pub(super) fn cmd_export_workspace(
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

    pub(super) fn cmd_baseline_overwrite(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        self.execute_approved_export("baseline_overwrite", args, now_ms, true)
    }

    pub(super) fn cmd_export_outside_workspace(
        &mut self,
        args: &Map<String, Value>,
        now_ms: u64,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        self.execute_approved_export("export_outside_workspace", args, now_ms, false)
    }

    pub(super) fn require_or_consume_approval(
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

    pub(super) fn execute_approved_export(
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

    pub(super) fn cmd_config_write(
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

    pub(super) fn cmd_approved_invoke(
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

    pub(super) fn cmd_approval_list(
        &self,
    ) -> Result<(Value, Vec<PixelEventNotification>), DaemonError> {
        let cards = self.approvals.list();
        Ok((json!({ "approvals": cards }), Vec::new()))
    }

    pub(super) fn cmd_approval_confirm(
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

    pub(super) fn cmd_approval_deny(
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
}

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

pub(super) fn encode_base64_std(input: &[u8]) -> String {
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
