//! `OwO Engine` 4-bit / 8-bit CLUT texture + 256-entry 1D Palette LUT exporter.

use std::path::Path;

use owo_pixel_core::{ColorMode, Document};

use crate::json::{JsonValue, format_blake3_hex, format_rgb_hex};
use crate::png::{encode_png_indexed, try_map_rgba_to_doc_palette};
use crate::{IoError, write_atomic};

/// Exact byte length of the `OwO Engine` 256-entry 1D RGBA8 Palette LUT (`256 * 4`).
pub const OWO_ENGINE_LUT_BYTES: usize = 256 * 4;

/// Options controlling `OwO Engine` CLUT texture & 256-entry Palette LUT export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClutExportOptions {
    /// Frame index to export (defaults to `0`).
    pub frame_index: usize,
    /// Texture filename recorded in the CLUT JSON manifest.
    pub texture_filename: String,
    /// When `true` (default), enforces `doc.wrap_x() && doc.wrap_y()` for seamless toroidal tiling.
    pub require_toroidal_wrap: bool,
}

impl Default for ClutExportOptions {
    fn default() -> Self {
        Self {
            frame_index: 0,
            texture_filename: String::from("texture.png"),
            require_toroidal_wrap: true,
        }
    }
}

/// Deterministic in-memory output of an `OwO Engine` CLUT export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClutExportOutput {
    pub width: u16,
    pub height: u16,
    pub bit_depth: u8,
    pub texture_png: Vec<u8>,
    pub palette_lut_rgba: [u8; OWO_ENGINE_LUT_BYTES],
    pub metadata_json: String,
    pub texture_blake3: [u8; 32],
    pub palette_lut_blake3: [u8; 32],
}

/// Validate and encode an `OwO Engine` 4-bit or 8-bit CLUT texture + 256-entry Palette LUT.
///
/// Enforces fail-closed `OwO Engine` §4 invariants:
/// - Dimensions must be power-of-two `64` or `128` (`64x64`, `64x128`, `128x64`, `128x128`).
/// - Color mode must be `Indexed4` (max 16 entries) or `Indexed8` (max 256 entries).
/// - Toroidal wrap (`wrap_x && wrap_y`) must be enabled when `options.require_toroidal_wrap` is set.
/// - Every composited pixel must resolve exactly to an in-budget CLUT palette index.
pub fn encode_owo_engine_clut(
    doc: &Document,
    options: &ClutExportOptions,
) -> Result<ClutExportOutput, IoError> {
    let width = doc.size().width();
    let height = doc.size().height();
    if !is_valid_clut_dim(width) || !is_valid_clut_dim(height) {
        return Err(IoError::ExportValidation {
            reason: "clut_dimensions_must_be_64_or_128_pot",
        });
    }

    let (bit_depth, max_entries) = match doc.color_mode() {
        ColorMode::Indexed4 => (4u8, 16usize),
        ColorMode::Indexed8 => (8u8, 256usize),
        ColorMode::Rgba32 => {
            return Err(IoError::ExportValidation {
                reason: "clut_requires_indexed_color_mode",
            });
        }
    };

    if options.require_toroidal_wrap && !(doc.wrap_x() && doc.wrap_y()) {
        return Err(IoError::ExportValidation {
            reason: "clut_requires_toroidal_wrap",
        });
    }

    let palette = doc.palette();
    if palette.entries().is_empty() || palette.entries().len() > max_entries {
        return Err(IoError::ExportValidation {
            reason: "clut_palette_budget_exceeded",
        });
    }

    let rgba = doc.composite_frame(options.frame_index)?;
    let Some((mapped_depth, indices)) = try_map_rgba_to_doc_palette(doc, &rgba) else {
        return Err(IoError::ExportValidation {
            reason: "clut_composite_not_palette_exact",
        });
    };
    if mapped_depth != bit_depth {
        return Err(IoError::ExportValidation {
            reason: "clut_bit_depth_mismatch",
        });
    }

    let texture_png = encode_png_indexed(
        u32::from(width),
        u32::from(height),
        bit_depth,
        &indices,
        palette,
    )?;

    // Build canonical 256-entry 1D RGBA8 Palette LUT (unused entries deterministically zeroed).
    let mut palette_lut_rgba = [0u8; OWO_ENGINE_LUT_BYTES];
    let mut entries_json = Vec::with_capacity(palette.entries().len());
    for idx in 0..max_entries {
        let c = palette.resolve(idx as u8);
        let offset = idx * 4;
        palette_lut_rgba[offset..offset + 4].copy_from_slice(&c.to_bytes());
        if idx < palette.entries().len() {
            entries_json.push(JsonValue::obj(vec![
                ("index", JsonValue::Uint(idx as u64)),
                ("hex", JsonValue::str(format_rgb_hex(c.r, c.g, c.b))),
                (
                    "rgba",
                    JsonValue::Array(vec![
                        JsonValue::Uint(u64::from(c.r)),
                        JsonValue::Uint(u64::from(c.g)),
                        JsonValue::Uint(u64::from(c.b)),
                        JsonValue::Uint(u64::from(c.a)),
                    ]),
                ),
            ]));
        }
    }

    let texture_blake3 = *blake3::hash(&texture_png).as_bytes();
    let palette_lut_blake3 = *blake3::hash(&palette_lut_rgba).as_bytes();

    let transparent_json = match palette.transparent_index() {
        Some(idx) => JsonValue::Uint(u64::from(idx)),
        None => JsonValue::Null,
    };

    let root = JsonValue::obj(vec![
        ("schemaVersion", JsonValue::str("1.0.0")),
        ("format", JsonValue::str("owo-engine-clut")),
        ("width", JsonValue::Uint(u64::from(width))),
        ("height", JsonValue::Uint(u64::from(height))),
        ("bitDepth", JsonValue::Uint(u64::from(bit_depth))),
        ("maxPaletteEntries", JsonValue::Uint(max_entries as u64)),
        ("filtering", JsonValue::str("Nearest")),
        (
            "toroidalWrap",
            JsonValue::Bool(doc.wrap_x() && doc.wrap_y()),
        ),
        ("transparentIndex", transparent_json),
        (
            "texturePng",
            JsonValue::str(options.texture_filename.as_str()),
        ),
        (
            "textureBlake3",
            JsonValue::str(format_blake3_hex(&texture_blake3)),
        ),
        ("paletteLutEntries", JsonValue::Uint(256)),
        (
            "paletteLutBlake3",
            JsonValue::str(format_blake3_hex(&palette_lut_blake3)),
        ),
        (
            "paletteEntryCount",
            JsonValue::Uint(palette.entries().len() as u64),
        ),
        ("palette", JsonValue::Array(entries_json)),
    ]);

    Ok(ClutExportOutput {
        width,
        height,
        bit_depth,
        texture_png,
        palette_lut_rgba,
        metadata_json: root.to_pretty_string(),
        texture_blake3,
        palette_lut_blake3,
    })
}

/// Atomically export the `OwO Engine` CLUT PNG, JSON manifest, and 1024-byte 256-entry LUT file.
pub fn export_owo_engine_clut_atomic(
    png_path: &Path,
    json_path: &Path,
    lut_path: &Path,
    doc: &Document,
    options: &ClutExportOptions,
    confined_root: Option<&Path>,
) -> Result<ClutExportOutput, IoError> {
    let output = encode_owo_engine_clut(doc, options)?;
    write_atomic(png_path, &output.texture_png, confined_root)?;
    write_atomic(json_path, output.metadata_json.as_bytes(), confined_root)?;
    write_atomic(lut_path, &output.palette_lut_rgba, confined_root)?;
    Ok(output)
}

const fn is_valid_clut_dim(dim: u16) -> bool {
    (dim == 64 || dim == 128) && dim.is_power_of_two()
}
