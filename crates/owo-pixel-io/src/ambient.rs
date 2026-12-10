//! OwO Mux custom ambient animation bundle (`owo_mux_ambient`) validator and deterministic exporter.
//!
//! Matches `owo-mux-core::ambient` sliver invariants:
//! - Default dimensions: `160x18`, bounded strictly to `1..=256 x 1..=64`
//! - Default cadence: `24 FPS` (`41 ms` per frame), bounded strictly to `1..=60 FPS`
//! - Horizontal sprite-sheet PNG (`(W * N) x H`) + canonical JSON frame manifest + optional GIF preview.

use std::path::Path;

use owo_pixel_core::Document;

use crate::IoError;
use crate::fs::write_atomic_batch;
use crate::gif::{GifExportOptions, GifLoopCount, encode_gif};
use crate::json::{JsonValue, format_blake3_hex};
use crate::png::{MAX_EXPORT_PIXELS, MAX_EXPORT_SHEET_DIM, encode_png_rgba};

/// Canonical schema version written to `owo_mux_ambient` JSON manifests.
pub const OWO_MUX_AMBIENT_SCHEMA_VERSION: u32 = 1;
/// Default ambient sliver width matching `owo-mux-core::ambient::AMBIENT_FRAME_WIDTH`.
pub const OWO_MUX_AMBIENT_DEFAULT_WIDTH: u16 = 160;
/// Default ambient sliver height matching `owo-mux-core::ambient::AMBIENT_FRAME_HEIGHT`.
pub const OWO_MUX_AMBIENT_DEFAULT_HEIGHT: u16 = 18;
/// Minimum allowed ambient width in pixels.
pub const OWO_MUX_AMBIENT_MIN_WIDTH: u16 = 1;
/// Minimum allowed ambient height in pixels.
pub const OWO_MUX_AMBIENT_MIN_HEIGHT: u16 = 1;
/// Maximum allowed ambient width matching `owo-mux-core::ambient::MAX_AMBIENT_WIDTH`.
pub const OWO_MUX_AMBIENT_MAX_WIDTH: u16 = 256;
/// Maximum allowed ambient height matching `owo-mux-core::ambient::MAX_AMBIENT_HEIGHT`.
pub const OWO_MUX_AMBIENT_MAX_HEIGHT: u16 = 64;
/// Default ambient animation cadence matching `owo-mux-core::ambient::AMBIENT_TARGET_FPS`.
pub const OWO_MUX_AMBIENT_DEFAULT_FPS: u32 = 24;
/// Default per-frame duration matching `owo-mux-core::ambient::AMBIENT_FRAME_INTERVAL_MS` (`1000 / 24 = 41`).
pub const OWO_MUX_AMBIENT_DEFAULT_FRAME_DURATION_MS: u32 = 41;
/// Minimum allowed ambient FPS.
pub const OWO_MUX_AMBIENT_MIN_FPS: u32 = 1;
/// Maximum allowed ambient FPS.
pub const OWO_MUX_AMBIENT_MAX_FPS: u32 = 60;
/// Maximum UTF-8 byte length for ambient animation slug IDs.
pub const OWO_MUX_AMBIENT_MAX_ID_BYTES: usize = 64;
/// Maximum UTF-8 byte length for ambient animation human labels.
pub const OWO_MUX_AMBIENT_MAX_LABEL_BYTES: usize = 128;

/// Options controlling `owo_mux_ambient` bundle encoding and atomic export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwoMuxAmbientOptions {
    /// Slug identifier (`1..=64` ASCII `[a-z0-9_-]`, starting with `[a-z0-9]`).
    pub id: String,
    /// Human-readable display label (`1..=128` bytes, no ASCII control characters).
    pub label: String,
    /// Target animation cadence in frames per second (`1..=60`, default `24`).
    pub fps: u32,
    /// Optional animation tag name; when `Some`, exports that tag's playback sequence.
    pub tag_name: Option<String>,
    /// Whether the ambient animation loops continuously (default `true`).
    pub loop_animation: bool,
    /// Relative PNG filename written into manifest `sheet_png` (basename only, no path separators).
    pub sheet_png_name: String,
    /// When `true`, also encode a palette-exact animated GIF89a preview.
    pub include_gif_preview: bool,
}

impl Default for OwoMuxAmbientOptions {
    fn default() -> Self {
        Self {
            id: String::from("custom_ambient"),
            label: String::from("Custom Ambient"),
            fps: OWO_MUX_AMBIENT_DEFAULT_FPS,
            tag_name: None,
            loop_animation: true,
            sheet_png_name: String::from("custom_ambient.png"),
            include_gif_preview: false,
        }
    }
}

/// Deterministic in-memory `owo_mux_ambient` bundle produced by [`encode_owo_mux_ambient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwoMuxAmbientBundle {
    pub width: u16,
    pub height: u16,
    pub sheet_width: u32,
    pub sheet_height: u32,
    pub fps: u32,
    pub frame_count: usize,
    pub frame_durations_ms: Vec<u32>,
    pub sheet_png_bytes: Vec<u8>,
    pub manifest_json: String,
    pub gif_preview_bytes: Option<Vec<u8>>,
    pub sheet_blake3: String,
    pub manifest_blake3: String,
    pub bundle_blake3: String,
}

/// Summary returned by [`export_owo_mux_ambient_atomic`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwoMuxAmbientExportResult {
    pub width: u16,
    pub height: u16,
    pub sheet_width: u32,
    pub sheet_height: u32,
    pub fps: u32,
    pub frame_count: usize,
    pub frame_durations_ms: Vec<u32>,
    pub sheet_blake3: String,
    pub manifest_blake3: String,
    pub bundle_blake3: String,
    pub gif_preview_written: bool,
}

/// Validate ambient sliver dimensions against `owo-mux-core` bounds (`1..=256 x 1..=64`).
pub const fn validate_owo_mux_ambient_dimensions(width: u16, height: u16) -> Result<(), IoError> {
    if width < OWO_MUX_AMBIENT_MIN_WIDTH
        || width > OWO_MUX_AMBIENT_MAX_WIDTH
        || height < OWO_MUX_AMBIENT_MIN_HEIGHT
        || height > OWO_MUX_AMBIENT_MAX_HEIGHT
    {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_invalid_dimensions",
        });
    }
    Ok(())
}

/// Validate a custom ambient slug (`1..=64` ASCII `[a-z0-9_-]`, starting with `[a-z0-9]`).
pub fn validate_owo_mux_ambient_id(id: &str) -> Result<(), IoError> {
    if id.is_empty() || id.len() > OWO_MUX_AMBIENT_MAX_ID_BYTES {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_invalid_id",
        });
    }
    let bytes = id.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_invalid_id",
        });
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
    {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_invalid_id",
        });
    }
    Ok(())
}

fn validate_label(label: &str) -> Result<(), IoError> {
    if label.trim().is_empty()
        || label.len() > OWO_MUX_AMBIENT_MAX_LABEL_BYTES
        || label.bytes().any(|b| b < 0x20 || b == 0x7F)
    {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_invalid_label",
        });
    }
    Ok(())
}

fn validate_sheet_png_name(name: &str) -> Result<(), IoError> {
    if name.len() <= 4
        || name.len() > 128
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.bytes().any(|b| b < 0x20 || b == 0x7F)
        || !name[name.len() - 4..].eq_ignore_ascii_case(".png")
    {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_invalid_sheet_png_name",
        });
    }
    Ok(())
}

/// Validate and encode `doc` into a deterministic `owo_mux_ambient` horizontal strip PNG,
/// canonical JSON frame manifest, and optional animated GIF89a preview.
pub fn encode_owo_mux_ambient(
    doc: &Document,
    options: &OwoMuxAmbientOptions,
) -> Result<OwoMuxAmbientBundle, IoError> {
    let width = doc.size().width();
    let height = doc.size().height();
    validate_owo_mux_ambient_dimensions(width, height)?;
    validate_owo_mux_ambient_id(&options.id)?;
    validate_label(&options.label)?;
    validate_sheet_png_name(&options.sheet_png_name)?;

    if options.fps < OWO_MUX_AMBIENT_MIN_FPS || options.fps > OWO_MUX_AMBIENT_MAX_FPS {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_invalid_fps",
        });
    }

    let frame_indices: Vec<usize> = match &options.tag_name {
        Some(tag_name) => {
            if tag_name.is_empty()
                || tag_name.len() > 64
                || tag_name.bytes().any(|b| b < 0x20 || b == 0x7F)
            {
                return Err(IoError::ExportValidation {
                    reason: "owo_mux_ambient_invalid_tag_name",
                });
            }
            let tag = doc.tag(tag_name).ok_or(IoError::ExportValidation {
                reason: "owo_mux_ambient_tag_not_found",
            })?;
            if tag.from_frame > tag.to_frame || tag.to_frame >= doc.frames().len() {
                return Err(IoError::ExportValidation {
                    reason: "owo_mux_ambient_tag_out_of_bounds",
                });
            }
            tag.frame_sequence()
        }
        None => (0..doc.frames().len()).collect(),
    };

    if frame_indices.is_empty() {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_no_frames",
        });
    }

    let frame_count_u32 =
        u32::try_from(frame_indices.len()).map_err(|_| IoError::LimitExceeded {
            kind: "ambient_frames",
            limit: MAX_EXPORT_SHEET_DIM as usize,
            requested: frame_indices.len(),
        })?;
    let fw = u32::from(width);
    let fh = u32::from(height);
    let sheet_width = fw
        .checked_mul(frame_count_u32)
        .ok_or(IoError::LimitExceeded {
            kind: "sheet_width",
            limit: MAX_EXPORT_SHEET_DIM as usize,
            requested: usize::MAX,
        })?;
    if sheet_width > MAX_EXPORT_SHEET_DIM {
        return Err(IoError::LimitExceeded {
            kind: "sheet_width",
            limit: MAX_EXPORT_SHEET_DIM as usize,
            requested: sheet_width as usize,
        });
    }
    let total_pixels =
        (sheet_width as usize)
            .checked_mul(fh as usize)
            .ok_or(IoError::LimitExceeded {
                kind: "export_pixels",
                limit: MAX_EXPORT_PIXELS,
                requested: usize::MAX,
            })?;
    if total_pixels > MAX_EXPORT_PIXELS {
        return Err(IoError::LimitExceeded {
            kind: "export_pixels",
            limit: MAX_EXPORT_PIXELS,
            requested: total_pixels,
        });
    }

    let mut frame_durations_ms = Vec::with_capacity(frame_indices.len());
    for &idx in &frame_indices {
        let frame = doc.frames().get(idx).ok_or(IoError::ExportValidation {
            reason: "owo_mux_ambient_frame_out_of_bounds",
        })?;
        if frame.duration_ms == 0 {
            return Err(IoError::ExportValidation {
                reason: "owo_mux_ambient_zero_frame_duration",
            });
        }
        frame_durations_ms.push(frame.duration_ms);
    }

    let sheet_w_usize = sheet_width as usize;
    let fw_usize = fw as usize;
    let fh_usize = fh as usize;
    let mut sheet_rgba = vec![0u8; total_pixels * 4];

    for (slot, &frame_idx) in frame_indices.iter().enumerate() {
        let comp = doc.composite_frame(frame_idx)?;
        let src = comp.as_bytes();
        let ox = slot * fw_usize;
        for y in 0..fh_usize {
            let src_row = y * fw_usize * 4;
            let dst_row = (y * sheet_w_usize + ox) * 4;
            sheet_rgba[dst_row..dst_row + fw_usize * 4]
                .copy_from_slice(&src[src_row..src_row + fw_usize * 4]);
        }
    }

    let sheet_png_bytes = encode_png_rgba(sheet_width, fh, &sheet_rgba)?;
    let sheet_blake3 = format_blake3_hex(blake3::hash(&sheet_png_bytes).as_bytes());

    let gif_preview_bytes = if options.include_gif_preview {
        let gif_opts = GifExportOptions {
            tag_name: options.tag_name.clone(),
            loop_count: if options.loop_animation {
                GifLoopCount::Infinite
            } else {
                GifLoopCount::Once
            },
        };
        Some(encode_gif(doc, &gif_opts)?)
    } else {
        None
    };

    let durations_json: Vec<JsonValue> = frame_durations_ms
        .iter()
        .map(|&d| JsonValue::Uint(u64::from(d)))
        .collect();

    let manifest = JsonValue::obj(vec![
        (
            "schema_version",
            JsonValue::Uint(u64::from(OWO_MUX_AMBIENT_SCHEMA_VERSION)),
        ),
        ("id", JsonValue::str(options.id.as_str())),
        ("label", JsonValue::str(options.label.as_str())),
        ("width", JsonValue::Uint(u64::from(width))),
        ("height", JsonValue::Uint(u64::from(height))),
        ("fps", JsonValue::Uint(u64::from(options.fps))),
        ("frame_count", JsonValue::Uint(frame_indices.len() as u64)),
        ("frame_durations_ms", JsonValue::Array(durations_json)),
        ("loop", JsonValue::Bool(options.loop_animation)),
        ("sheet_png", JsonValue::str(options.sheet_png_name.as_str())),
        ("blake3", JsonValue::str(sheet_blake3.as_str())),
    ]);
    let manifest_json = manifest.to_pretty_string();
    let manifest_blake3 = format_blake3_hex(blake3::hash(manifest_json.as_bytes()).as_bytes());

    let mut bundle_hasher = blake3::Hasher::new();
    bundle_hasher.update(b"OWO_MUX_AMBIENT_V1\n");
    bundle_hasher.update(&(sheet_png_bytes.len() as u64).to_le_bytes());
    bundle_hasher.update(&sheet_png_bytes);
    bundle_hasher.update(&(manifest_json.len() as u64).to_le_bytes());
    bundle_hasher.update(manifest_json.as_bytes());
    if let Some(ref gif) = gif_preview_bytes {
        bundle_hasher.update(b"GIF\n");
        bundle_hasher.update(&(gif.len() as u64).to_le_bytes());
        bundle_hasher.update(gif);
    }
    let bundle_blake3 = format_blake3_hex(bundle_hasher.finalize().as_bytes());

    Ok(OwoMuxAmbientBundle {
        width,
        height,
        sheet_width,
        sheet_height: fh,
        fps: options.fps,
        frame_count: frame_indices.len(),
        frame_durations_ms,
        sheet_png_bytes,
        manifest_json,
        gif_preview_bytes,
        sheet_blake3,
        manifest_blake3,
        bundle_blake3,
    })
}

/// Atomically export an `owo_mux_ambient` bundle (horizontal strip PNG + canonical JSON manifest
/// + optional GIF89a preview) strictly inside `confined_root` with zero partial writes on error.
pub fn export_owo_mux_ambient_atomic(
    manifest_path: &Path,
    png_path: &Path,
    gif_path: Option<&Path>,
    doc: &Document,
    options: &OwoMuxAmbientOptions,
    confined_root: Option<&Path>,
) -> Result<OwoMuxAmbientExportResult, IoError> {
    if options.include_gif_preview && gif_path.is_none() {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_missing_gif_path",
        });
    }
    if png_path.file_name().and_then(|n| n.to_str()) != Some(options.sheet_png_name.as_str()) {
        return Err(IoError::ExportValidation {
            reason: "owo_mux_ambient_sheet_png_name_mismatch",
        });
    }
    let bundle = encode_owo_mux_ambient(doc, options)?;
    let mut items: Vec<(&Path, &[u8])> = vec![
        (png_path, &bundle.sheet_png_bytes),
        (manifest_path, bundle.manifest_json.as_bytes()),
    ];
    let mut gif_preview_written = false;
    if let (Some(gp), Some(gif_bytes)) = (gif_path, bundle.gif_preview_bytes.as_deref()) {
        items.push((gp, gif_bytes));
        gif_preview_written = true;
    }
    write_atomic_batch(&items, confined_root)?;

    Ok(OwoMuxAmbientExportResult {
        width: bundle.width,
        height: bundle.height,
        sheet_width: bundle.sheet_width,
        sheet_height: bundle.sheet_height,
        fps: bundle.fps,
        frame_count: bundle.frame_count,
        frame_durations_ms: bundle.frame_durations_ms,
        sheet_blake3: bundle.sheet_blake3,
        manifest_blake3: bundle.manifest_blake3,
        bundle_blake3: bundle.bundle_blake3,
        gif_preview_written,
    })
}
