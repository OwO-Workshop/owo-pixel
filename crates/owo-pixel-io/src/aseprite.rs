//! Clean-room `.aseprite` binary importer and deterministic exporter.
//!
//! Supports Layer (`0x2004`), Cel (`0x2005`: raw, linked, zlib-compressed),
//! Tags (`0x2018`), and Palette (`0x2019`) chunks with fail-closed pre-allocation
//! bounds, bounded zlib decompression, linked-cel cycle rejection, and graceful
//! non-fatal warnings for unsupported post-MVP chunks.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use owo_pixel_core::{
    BlendMode, CanvasSize, CelDataId, ColorMode, Document, DocumentLimits, FrameId, Indexed8Buffer,
    LayerId, LayerKind, MAX_PALETTE_INDEXED8, MAX_TAGS, MIN_CANVAS_DIM, Palette, PixelBuffer,
    Rgba8, Rgba32Buffer, TagDirection,
};

use crate::{
    DEFAULT_MAX_DECOMPRESSED_CEL_BYTES, DEFAULT_MAX_FILE_BYTES, IoError, MAX_NAME_BYTES,
    fs::read_bounded, write_atomic,
};

/// Aseprite file header magic (`0xA5E0`).
pub const ASEPRITE_HEADER_MAGIC: u16 = 0xA5E0;
/// Aseprite frame header magic (`0xF1FA`).
pub const ASEPRITE_FRAME_MAGIC: u16 = 0xF1FA;

/// Chunk type: Old palette (`0x0004`).
pub const CHUNK_OLD_PALETTE_0004: u16 = 0x0004;
/// Chunk type: Old palette (`0x0011`).
pub const CHUNK_OLD_PALETTE_0011: u16 = 0x0011;
/// Chunk type: Layer (`0x2004`).
pub const CHUNK_LAYER: u16 = 0x2004;
/// Chunk type: Cel (`0x2005`).
pub const CHUNK_CEL: u16 = 0x2005;
/// Chunk type: Cel Extra (`0x2006`).
pub const CHUNK_CEL_EXTRA: u16 = 0x2006;
/// Chunk type: Color Profile (`0x2007`).
pub const CHUNK_COLOR_PROFILE: u16 = 0x2007;
/// Chunk type: External Files (`0x2008`).
pub const CHUNK_EXTERNAL_FILES: u16 = 0x2008;
/// Chunk type: Mask (`0x2016`, deprecated).
pub const CHUNK_MASK: u16 = 0x2016;
/// Chunk type: Path (`0x2017`, unused).
pub const CHUNK_PATH: u16 = 0x2017;
/// Chunk type: Tags (`0x2018`).
pub const CHUNK_TAGS: u16 = 0x2018;
/// Chunk type: Palette (`0x2019`).
pub const CHUNK_PALETTE: u16 = 0x2019;
/// Chunk type: User Data (`0x2020`).
pub const CHUNK_USER_DATA: u16 = 0x2020;
/// Chunk type: Slice (`0x2022`).
pub const CHUNK_SLICE: u16 = 0x2022;
/// Chunk type: Tileset (`0x2023`).
pub const CHUNK_TILESET: u16 = 0x2023;

/// Default hard cap on chunks permitted in a single `.aseprite` frame.
pub const DEFAULT_MAX_ASEPRITE_CHUNKS_PER_FRAME: usize = 4_096;
/// Default hard cap on cumulative chunks permitted across an entire `.aseprite` file.
pub const DEFAULT_MAX_ASEPRITE_TOTAL_CHUNKS: usize = 65_536;

const ASEPRITE_HEADER_LEN: usize = 128;
const ASEPRITE_FRAME_HEADER_LEN: usize = 16;
const ASEPRITE_CHUNK_HEADER_LEN: usize = 6;
const ASEPRITE_ZLIB_LEVEL: u8 = 6;

const HEADER_FLAG_LAYER_OPACITY_VALID: u32 = 0x0001;
const LAYER_FLAG_VISIBLE: u16 = 0x0001;
const LAYER_FLAG_EDITABLE: u16 = 0x0002;

const LAYER_TYPE_NORMAL: u16 = 0;
const LAYER_TYPE_GROUP: u16 = 1;
const LAYER_TYPE_TILEMAP: u16 = 2;

const CEL_TYPE_RAW: u16 = 0;
const CEL_TYPE_LINKED: u16 = 1;
const CEL_TYPE_COMPRESSED: u16 = 2;
const CEL_TYPE_COMPRESSED_TILEMAP: u16 = 3;

/// Fail-closed pre-allocation limits enforced before decoding untrusted `.aseprite` payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsepriteDecodeLimits {
    pub document: DocumentLimits,
    pub max_decompressed_cel_bytes: usize,
    pub max_file_bytes: usize,
    pub max_tags: usize,
    pub max_palette_entries: usize,
    pub max_chunks_per_frame: usize,
    pub max_total_chunks: usize,
}

impl Default for AsepriteDecodeLimits {
    fn default() -> Self {
        Self {
            document: DocumentLimits::strict_max(),
            max_decompressed_cel_bytes: DEFAULT_MAX_DECOMPRESSED_CEL_BYTES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_tags: MAX_TAGS,
            max_palette_entries: MAX_PALETTE_INDEXED8,
            max_chunks_per_frame: DEFAULT_MAX_ASEPRITE_CHUNKS_PER_FRAME,
            max_total_chunks: DEFAULT_MAX_ASEPRITE_TOTAL_CHUNKS,
        }
    }
}

/// Non-fatal warnings recorded when encountering unsupported post-MVP `.aseprite` constructs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsepriteWarning {
    /// Post-MVP or unknown chunk skipped after validating frame bounds.
    UnsupportedChunk { frame_index: usize, chunk_type: u16 },
    /// Tilemap layer (`layer_type == 2`) skipped while preserving layer-index alignment.
    UnsupportedLayerType { layer_index: usize, layer_type: u16 },
    /// Unsupported Aseprite blend mode mapped to `BlendMode::Normal`.
    UnsupportedBlendMode { layer_index: usize, blend_mode: u16 },
    /// Unsupported cel type (e.g. compressed tilemap `3`) or cel on a skipped tilemap layer.
    UnsupportedCelType {
        frame_index: usize,
        layer_index: u16,
        cel_type: u16,
    },
    /// Non-zero cel z-index ignored (OwO Pixel composites in layer stack order).
    NonZeroCelZIndex {
        frame_index: usize,
        layer_index: u16,
        z_index: i16,
    },
    /// Aseprite ping-pong-reverse direction (`3`) mapped to `TagDirection::PingPong`.
    UnsupportedTagDirection { tag_name: String, direction: u8 },
    /// 16-bit grayscale `.aseprite` promoted to `ColorMode::Rgba32`.
    GrayscaleConvertedToRgba,
}

/// Decoded `.aseprite` document together with any non-fatal interop warnings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsepriteDecodeOutput {
    pub document: Document,
    pub warnings: Vec<AsepriteWarning>,
}

/// Encoding options for `.aseprite` binary serialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsepriteEncodeOptions {
    /// When `true` (default), image cels are zlib-compressed (type `2`); when `false`, raw (type `0`).
    pub compress_cels: bool,
}

impl Default for AsepriteEncodeOptions {
    fn default() -> Self {
        Self {
            compress_cels: true,
        }
    }
}

/// Encode a [`Document`] into deterministic `.aseprite` binary bytes (zlib-compressed cels).
pub fn encode_aseprite(doc: &Document) -> Result<Vec<u8>, IoError> {
    encode_aseprite_with_options(doc, &AsepriteEncodeOptions::default())
}

/// Encode a [`Document`] into deterministic `.aseprite` binary bytes using `options`.
pub fn encode_aseprite_with_options(
    doc: &Document,
    options: &AsepriteEncodeOptions,
) -> Result<Vec<u8>, IoError> {
    doc.validate_invariants()?;

    let frames = doc.frames();
    if frames.is_empty() {
        return Err(IoError::ExportValidation {
            reason: "document_has_no_frames",
        });
    }
    let frame_count_u16 = u16::try_from(frames.len()).map_err(|_| IoError::ExportValidation {
        reason: "aseprite_frame_count_overflow",
    })?;

    let bpp: u16 = match doc.color_mode() {
        ColorMode::Rgba32 => 32,
        ColorMode::Indexed4 | ColorMode::Indexed8 => 8,
    };

    // Collect layers in pre-order matching Aseprite's bottom-to-top + group child_level layout.
    let mut ordered_layers: Vec<(LayerId, u16)> = Vec::with_capacity(doc.layer_count());
    collect_layers_preorder(doc, doc.root_layers(), 0, &mut ordered_layers)?;

    for &(lid, _) in &ordered_layers {
        let layer = doc.layer(lid).ok_or(IoError::InvalidFormat {
            context: "missing_layer",
        })?;
        if layer.name().len() > MAX_NAME_BYTES {
            return Err(IoError::LimitExceeded {
                kind: "layer_name_bytes",
                limit: MAX_NAME_BYTES,
                requested: layer.name().len(),
            });
        }
    }
    for tag in doc.tags() {
        if tag.name.len() > MAX_NAME_BYTES {
            return Err(IoError::LimitExceeded {
                kind: "tag_name_bytes",
                limit: MAX_NAME_BYTES,
                requested: tag.name.len(),
            });
        }
    }

    let palette = doc.palette();
    if palette.entries().len() > MAX_PALETTE_INDEXED8 {
        return Err(IoError::LimitExceeded {
            kind: "palette_entries",
            limit: MAX_PALETTE_INDEXED8,
            requested: palette.entries().len(),
        });
    }

    // Reserve 128-byte header; file_size is backpatched after all frames are written.
    let mut out = Vec::with_capacity(ASEPRITE_HEADER_LEN + 256);
    let transparent_index = palette.transparent_index().unwrap_or(0);
    let color_count = u16::try_from(palette.entries().len()).unwrap_or(0);
    let default_speed =
        u16::try_from(frames[0].duration_ms).map_err(|_| IoError::ExportValidation {
            reason: "aseprite_frame_duration_overflow",
        })?;

    out.extend_from_slice(&0u32.to_le_bytes()); // file_size placeholder
    out.extend_from_slice(&ASEPRITE_HEADER_MAGIC.to_le_bytes());
    out.extend_from_slice(&frame_count_u16.to_le_bytes());
    out.extend_from_slice(&doc.size().width().to_le_bytes());
    out.extend_from_slice(&doc.size().height().to_le_bytes());
    out.extend_from_slice(&bpp.to_le_bytes());
    out.extend_from_slice(&HEADER_FLAG_LAYER_OPACITY_VALID.to_le_bytes());
    out.extend_from_slice(&default_speed.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.push(transparent_index);
    out.extend_from_slice(&[0u8; 3]);
    out.extend_from_slice(&color_count.to_le_bytes());
    out.push(1); // pixel width ratio
    out.push(1); // pixel height ratio
    out.extend_from_slice(&0i16.to_le_bytes()); // grid x
    out.extend_from_slice(&0i16.to_le_bytes()); // grid y
    out.extend_from_slice(&16u16.to_le_bytes()); // grid width
    out.extend_from_slice(&16u16.to_le_bytes()); // grid height
    out.extend_from_slice(&[0u8; 84]);
    debug_assert_eq!(out.len(), ASEPRITE_HEADER_LEN);

    // Track first emitted (layer_idx, CelDataId) -> (frame_idx, x, y) so subsequent frames emit linked cels.
    let mut emitted_cels: BTreeMap<(u16, CelDataId), (u16, i32, i32)> = BTreeMap::new();

    for (frame_idx, frame) in frames.iter().enumerate() {
        let frame_idx_u16 = u16::try_from(frame_idx).map_err(|_| IoError::ExportValidation {
            reason: "aseprite_frame_index_overflow",
        })?;
        let duration_ms =
            u16::try_from(frame.duration_ms).map_err(|_| IoError::ExportValidation {
                reason: "aseprite_frame_duration_overflow",
            })?;

        let mut chunks: Vec<Vec<u8>> = Vec::new();

        if frame_idx == 0 {
            if !palette.entries().is_empty() {
                chunks.push(encode_palette_chunk(palette.entries())?);
            }
            for &(lid, child_level) in &ordered_layers {
                let layer = doc.layer(lid).ok_or(IoError::InvalidFormat {
                    context: "missing_layer",
                })?;
                chunks.push(encode_layer_chunk(layer, child_level)?);
            }
            if !doc.tags().is_empty() {
                chunks.push(encode_tags_chunk(doc.tags())?);
            }
        }

        for (layer_idx, &(lid, _)) in ordered_layers.iter().enumerate() {
            let layer_idx_u16 =
                u16::try_from(layer_idx).map_err(|_| IoError::ExportValidation {
                    reason: "aseprite_layer_index_overflow",
                })?;
            let Some(cel) = doc.cel(lid, frame.id) else {
                continue;
            };
            let buf = doc.cel_buffer(cel.data_id).ok_or(IoError::InvalidFormat {
                context: "missing_cel_buffer",
            })?;
            if buf.non_empty_bounds(palette).is_none() {
                continue;
            }
            let x = i16::try_from(cel.x).map_err(|_| IoError::ExportValidation {
                reason: "aseprite_cel_x_overflow",
            })?;
            let y = i16::try_from(cel.y).map_err(|_| IoError::ExportValidation {
                reason: "aseprite_cel_y_overflow",
            })?;

            if let Some(&(src_frame_idx, src_x, src_y)) =
                emitted_cels.get(&(layer_idx_u16, cel.data_id))
                && src_x == cel.x
                && src_y == cel.y
            {
                chunks.push(encode_linked_cel_chunk(
                    layer_idx_u16,
                    x,
                    y,
                    cel.opacity,
                    src_frame_idx,
                )?);
            } else {
                chunks.push(encode_image_cel_chunk(
                    layer_idx_u16,
                    x,
                    y,
                    cel.opacity,
                    buf,
                    options.compress_cels,
                )?);
                emitted_cels.insert((layer_idx_u16, cel.data_id), (frame_idx_u16, cel.x, cel.y));
            }
        }

        write_frame(&mut out, duration_ms, &chunks)?;
    }

    let file_size = u32::try_from(out.len()).map_err(|_| IoError::ExportValidation {
        reason: "aseprite_file_size_overflow",
    })?;
    out[0..4].copy_from_slice(&file_size.to_le_bytes());

    Ok(out)
}

/// Decode an `.aseprite` binary payload into a validated [`Document`] with fail-closed limits.
pub fn decode_aseprite(
    bytes: &[u8],
    limits: &AsepriteDecodeLimits,
) -> Result<AsepriteDecodeOutput, IoError> {
    if bytes.len() > limits.max_file_bytes {
        return Err(IoError::LimitExceeded {
            kind: "file_bytes",
            limit: limits.max_file_bytes,
            requested: bytes.len(),
        });
    }
    if bytes.len() < ASEPRITE_HEADER_LEN {
        return Err(IoError::Truncated {
            context: "aseprite_header",
        });
    }

    let mut r = Reader::new(bytes);
    let declared_size = r.read_u32("aseprite_file_size")? as usize;
    if declared_size != bytes.len() {
        return Err(IoError::InvalidFormat {
            context: "aseprite_file_size_mismatch",
        });
    }
    let magic = r.read_u16("aseprite_magic")?;
    if magic != ASEPRITE_HEADER_MAGIC {
        return Err(IoError::InvalidMagic);
    }

    let frame_count = usize::from(r.read_u16("aseprite_frame_count")?);
    let width = r.read_u16("aseprite_width")?;
    let height = r.read_u16("aseprite_height")?;
    let color_depth = r.read_u16("aseprite_color_depth")?;
    let header_flags = r.read_u32("aseprite_header_flags")?;
    let header_speed = r.read_u16("aseprite_speed")?;
    let _reserved0 = r.read_u32("aseprite_reserved0")?;
    let _reserved1 = r.read_u32("aseprite_reserved1")?;
    let transparent_index = r.read_u8("aseprite_transparent_index")?;
    let _ignore3 = r.read_bytes(3, "aseprite_ignore3")?;
    let _num_colors = r.read_u16("aseprite_num_colors")?;
    let _pixel_w = r.read_u8("aseprite_pixel_width")?;
    let _pixel_h = r.read_u8("aseprite_pixel_height")?;
    let _grid_x = r.read_i16("aseprite_grid_x")?;
    let _grid_y = r.read_i16("aseprite_grid_y")?;
    let _grid_w = r.read_u16("aseprite_grid_w")?;
    let _grid_h = r.read_u16("aseprite_grid_h")?;
    let _future84 = r.read_bytes(84, "aseprite_header_future")?;

    // Validate dimensions and frame counts before any allocation.
    if width < MIN_CANVAS_DIM || height < MIN_CANVAS_DIM {
        return Err(IoError::InvalidFormat {
            context: "aseprite_dimensions_below_minimum",
        });
    }
    if width > limits.document.max_width {
        return Err(IoError::LimitExceeded {
            kind: "canvas_width",
            limit: usize::from(limits.document.max_width),
            requested: usize::from(width),
        });
    }
    if height > limits.document.max_height {
        return Err(IoError::LimitExceeded {
            kind: "canvas_height",
            limit: usize::from(limits.document.max_height),
            requested: usize::from(height),
        });
    }
    if frame_count == 0 {
        return Err(IoError::InvalidFormat {
            context: "aseprite_zero_frames",
        });
    }
    if frame_count > limits.document.max_frames {
        return Err(IoError::LimitExceeded {
            kind: "frames",
            limit: limits.document.max_frames,
            requested: frame_count,
        });
    }

    let mut warnings: Vec<AsepriteWarning> = Vec::new();
    let (color_mode, source_bpp) = match color_depth {
        32 => (ColorMode::Rgba32, SourceBpp::Rgba32),
        8 => (ColorMode::Indexed8, SourceBpp::Indexed8),
        16 => {
            warnings.push(AsepriteWarning::GrayscaleConvertedToRgba);
            (ColorMode::Rgba32, SourceBpp::Grayscale16)
        }
        _ => {
            return Err(IoError::InvalidFormat {
                context: "aseprite_unsupported_color_depth",
            });
        }
    };

    let layer_opacity_valid = (header_flags & HEADER_FLAG_LAYER_OPACITY_VALID) != 0;

    let mut frame_durations: Vec<u32> = Vec::with_capacity(frame_count);
    let mut parsed_layers: Vec<ParsedLayer> = Vec::new();
    let mut parsed_tags: Vec<ParsedTag> = Vec::new();
    let mut parsed_palette: Option<Vec<Rgba8>> = None;
    let mut parsed_cels: BTreeMap<(u16, usize), ParsedCel> = BTreeMap::new();
    let mut total_chunks: usize = 0;
    let mut total_decompressed_cel_bytes: usize = 0;

    for frame_index in 0..frame_count {
        let frame_start = r.pos;
        let frame_bytes = r.read_u32("aseprite_frame_bytes")? as usize;
        if frame_bytes < ASEPRITE_FRAME_HEADER_LEN {
            return Err(IoError::InvalidFormat {
                context: "aseprite_frame_bytes_too_small",
            });
        }
        let frame_end = frame_start
            .checked_add(frame_bytes)
            .ok_or(IoError::InvalidFormat {
                context: "aseprite_frame_bytes_overflow",
            })?;
        if frame_end > bytes.len() {
            return Err(IoError::Truncated {
                context: "aseprite_frame_body",
            });
        }

        let frame_magic = r.read_u16("aseprite_frame_magic")?;
        if frame_magic != ASEPRITE_FRAME_MAGIC {
            return Err(IoError::InvalidFormat {
                context: "aseprite_frame_magic",
            });
        }
        let old_chunk_count = usize::from(r.read_u16("aseprite_old_chunk_count")?);
        let raw_duration = r.read_u16("aseprite_frame_duration")?;
        let _frame_future = r.read_bytes(2, "aseprite_frame_future")?;
        let new_chunk_count = r.read_u32("aseprite_new_chunk_count")? as usize;

        let chunk_count = if new_chunk_count == 0 {
            old_chunk_count
        } else {
            new_chunk_count
        };
        if chunk_count > limits.max_chunks_per_frame {
            return Err(IoError::LimitExceeded {
                kind: "chunks_per_frame",
                limit: limits.max_chunks_per_frame,
                requested: chunk_count,
            });
        }
        total_chunks = total_chunks
            .checked_add(chunk_count)
            .ok_or(IoError::LimitExceeded {
                kind: "total_chunks",
                limit: limits.max_total_chunks,
                requested: usize::MAX,
            })?;
        if total_chunks > limits.max_total_chunks {
            return Err(IoError::LimitExceeded {
                kind: "total_chunks",
                limit: limits.max_total_chunks,
                requested: total_chunks,
            });
        }

        let duration_ms = if raw_duration > 0 {
            u32::from(raw_duration)
        } else if header_speed > 0 {
            u32::from(header_speed)
        } else {
            100
        };
        frame_durations.push(duration_ms);

        for _ in 0..chunk_count {
            if r.pos + ASEPRITE_CHUNK_HEADER_LEN > frame_end {
                return Err(IoError::Truncated {
                    context: "aseprite_chunk_header",
                });
            }
            let chunk_start = r.pos;
            let chunk_size = r.read_u32("aseprite_chunk_size")? as usize;
            if chunk_size < ASEPRITE_CHUNK_HEADER_LEN {
                return Err(IoError::InvalidFormat {
                    context: "aseprite_chunk_size_too_small",
                });
            }
            let chunk_end = chunk_start
                .checked_add(chunk_size)
                .ok_or(IoError::InvalidFormat {
                    context: "aseprite_chunk_size_overflow",
                })?;
            if chunk_end > frame_end {
                return Err(IoError::InvalidFormat {
                    context: "aseprite_chunk_exceeds_frame",
                });
            }
            let chunk_type = r.read_u16("aseprite_chunk_type")?;
            let payload = &bytes[r.pos..chunk_end];
            r.pos = chunk_end;

            match chunk_type {
                CHUNK_LAYER => {
                    let layer = parse_layer_chunk(
                        payload,
                        parsed_layers.len(),
                        layer_opacity_valid,
                        limits,
                        &mut warnings,
                    )?;
                    parsed_layers.push(layer);
                }
                CHUNK_CEL => {
                    if let Some((layer_index, cel)) = parse_cel_chunk(
                        payload,
                        frame_index,
                        source_bpp,
                        limits,
                        &mut total_decompressed_cel_bytes,
                        &mut warnings,
                    )? {
                        if parsed_cels.contains_key(&(layer_index, frame_index)) {
                            return Err(IoError::InvalidFormat {
                                context: "duplicate_cel_at_layer_frame",
                            });
                        }
                        parsed_cels.insert((layer_index, frame_index), cel);
                    }
                }
                CHUNK_TAGS => {
                    parse_tags_chunk(payload, limits, &mut parsed_tags, &mut warnings)?;
                }
                CHUNK_PALETTE => {
                    parse_palette_chunk(payload, limits, &mut parsed_palette)?;
                }
                _ => {
                    warnings.push(AsepriteWarning::UnsupportedChunk {
                        frame_index,
                        chunk_type,
                    });
                }
            }
        }

        if r.pos != frame_end {
            return Err(IoError::InvalidFormat {
                context: "aseprite_frame_trailing_bytes",
            });
        }
    }

    if r.remaining() != 0 {
        return Err(IoError::TrailingBytes {
            remaining: r.remaining(),
        });
    }

    // Assemble validated core Document.
    let active_layer_count = parsed_layers.iter().filter(|l| l.kind.is_some()).count();
    if active_layer_count == 0 {
        return Err(IoError::InvalidFormat {
            context: "aseprite_no_layers",
        });
    }
    if active_layer_count > limits.document.max_layers {
        return Err(IoError::LimitExceeded {
            kind: "layers",
            limit: limits.document.max_layers,
            requested: active_layer_count,
        });
    }

    let size = CanvasSize::new(width, height)?;
    let mut doc = Document::new_with_limits(size, color_mode, limits.document)?;

    // 1. Palette (must be set before put_cel so transparency bounds are accurate).
    if let Some(entries) = parsed_palette {
        let transp = match color_mode {
            ColorMode::Indexed8 | ColorMode::Indexed4 => Some(transparent_index),
            ColorMode::Rgba32 => None,
        };
        doc.set_palette(Palette::new(color_mode, entries, transp)?)?;
    } else if matches!(color_mode, ColorMode::Indexed8) {
        let mut pal = doc.palette().clone();
        pal.set_transparent_index(ColorMode::Indexed8, Some(transparent_index))?;
        doc.set_palette(pal)?;
    }

    // 2. Frames.
    let mut frame_ids: Vec<FrameId> = Vec::with_capacity(frame_count);
    for (idx, &duration_ms) in frame_durations.iter().enumerate() {
        if idx == 0 {
            doc.set_frame_duration(0, duration_ms)?;
            frame_ids.push(doc.frames()[0].id);
        } else {
            frame_ids.push(doc.add_frame(duration_ms)?);
        }
    }

    // 3. Layers & group hierarchy (defer locked=true until cels are populated).
    let placeholder_layer = doc.root_layers()[0];
    let mut layer_ids: Vec<Option<LayerId>> = Vec::with_capacity(parsed_layers.len());
    let mut group_stack: Vec<LayerId> = Vec::new();
    let mut locked_layers: Vec<LayerId> = Vec::new();
    let mut replaced_placeholder = false;

    for parsed in &parsed_layers {
        let level = usize::from(parsed.child_level);
        if level > group_stack.len() {
            return Err(IoError::InvalidFormat {
                context: "invalid_layer_child_level",
            });
        }
        group_stack.truncate(level);
        let parent = group_stack.last().copied();

        let Some(kind) = parsed.kind else {
            layer_ids.push(None);
            continue;
        };

        // Remove the default placeholder before adding the last layer if we are at capacity.
        if !replaced_placeholder && doc.layer_count() >= limits.document.max_layers {
            doc.remove_layer(placeholder_layer)?;
            replaced_placeholder = true;
        }

        let lid = doc.add_layer(parsed.name.clone(), kind, parent)?;
        doc.set_layer_visible(lid, parsed.visible)?;
        doc.set_layer_opacity(lid, parsed.opacity)?;
        doc.set_layer_blend_mode(lid, parsed.blend_mode)?;
        if parsed.locked {
            locked_layers.push(lid);
        }
        if kind == LayerKind::Group {
            group_stack.push(lid);
        }
        layer_ids.push(Some(lid));
    }

    if !replaced_placeholder {
        doc.remove_layer(placeholder_layer)?;
    }

    // 4. Animation tags.
    for tag in parsed_tags {
        doc.add_tag(tag.name, tag.from_frame, tag.to_frame, tag.direction)?;
    }

    // 5. Image cels first, recording non-empty status for linked-cel resolution.
    let mut placed_image_non_empty: BTreeMap<(u16, usize), bool> = BTreeMap::new();
    for (&(layer_idx, frame_idx), cel) in &parsed_cels {
        let ParsedCel::Image {
            x,
            y,
            opacity,
            buffer,
        } = cel
        else {
            continue;
        };

        let Some(opt_lid) = layer_ids.get(usize::from(layer_idx)) else {
            return Err(IoError::InvalidFormat {
                context: "cel_layer_index_oob",
            });
        };
        let Some(lid) = *opt_lid else {
            warnings.push(AsepriteWarning::UnsupportedCelType {
                frame_index: frame_idx,
                layer_index: layer_idx,
                cel_type: CEL_TYPE_RAW,
            });
            continue;
        };
        let fid = frame_ids[frame_idx];
        let placed = doc.put_cel(lid, fid, i32::from(*x), i32::from(*y), buffer.clone())?;
        if placed.is_some() {
            doc.set_cel_opacity(lid, fid, *opacity)?;
            placed_image_non_empty.insert((layer_idx, frame_idx), true);
        } else {
            placed_image_non_empty.insert((layer_idx, frame_idx), false);
        }
    }

    // 6. Resolve linked cels with strict cycle detection and target validation.
    for (&(layer_idx, frame_idx), cel) in &parsed_cels {
        let ParsedCel::Linked {
            opacity,
            target_frame,
        } = cel
        else {
            continue;
        };

        let Some(opt_lid) = layer_ids.get(usize::from(layer_idx)) else {
            return Err(IoError::InvalidFormat {
                context: "cel_layer_index_oob",
            });
        };
        let Some(lid) = *opt_lid else {
            warnings.push(AsepriteWarning::UnsupportedCelType {
                frame_index: frame_idx,
                layer_index: layer_idx,
                cel_type: CEL_TYPE_LINKED,
            });
            continue;
        };

        let mut curr = usize::from(*target_frame);
        let mut visited = BTreeSet::new();
        visited.insert(frame_idx);

        let root_frame_idx = loop {
            if curr >= frame_count {
                return Err(IoError::InvalidFormat {
                    context: "linked_cel_frame_oob",
                });
            }
            if !visited.insert(curr) {
                return Err(IoError::InvalidFormat {
                    context: "cyclic_linked_cel",
                });
            }
            match parsed_cels.get(&(layer_idx, curr)) {
                Some(ParsedCel::Image { .. }) => break curr,
                Some(ParsedCel::Linked {
                    target_frame: next, ..
                }) => {
                    curr = usize::from(*next);
                }
                None => {
                    return Err(IoError::InvalidFormat {
                        context: "linked_cel_missing_target",
                    });
                }
            }
        };

        if *placed_image_non_empty
            .get(&(layer_idx, root_frame_idx))
            .unwrap_or(&false)
        {
            doc.link_cel(lid, frame_ids[root_frame_idx], frame_ids[frame_idx])?;
            doc.set_cel_opacity(lid, frame_ids[frame_idx], *opacity)?;
        }
    }

    // 7. Apply layer locks after all cels are placed.
    for lid in locked_layers {
        doc.set_layer_locked(lid, true)?;
    }

    doc.validate_invariants()?;
    Ok(AsepriteDecodeOutput {
        document: doc,
        warnings,
    })
}

/// Encode `doc` into `.aseprite` binary bytes and persist atomically via `fs::write_atomic`.
pub fn save_aseprite_atomic(
    path: &Path,
    doc: &Document,
    confined_root: Option<&Path>,
) -> Result<(), IoError> {
    let bytes = encode_aseprite(doc)?;
    write_atomic(path, &bytes, confined_root)
}

/// Load and decode an `.aseprite` file with bounded read size, symlink/traversal rejection,
/// and optional root confinement.
pub fn load_aseprite(
    path: &Path,
    limits: &AsepriteDecodeLimits,
    confined_root: Option<&Path>,
) -> Result<AsepriteDecodeOutput, IoError> {
    let bytes = read_bounded(path, limits.max_file_bytes, confined_root)?;
    decode_aseprite(&bytes, limits)
}

// -----------------------------------------------------------------------------
// Internal parsing & encoding helpers
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceBpp {
    Rgba32,
    Grayscale16,
    Indexed8,
}

impl SourceBpp {
    const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgba32 => 4,
            Self::Grayscale16 => 2,
            Self::Indexed8 => 1,
        }
    }
}

struct ParsedLayer {
    name: String,
    kind: Option<LayerKind>,
    child_level: u16,
    visible: bool,
    locked: bool,
    opacity: u8,
    blend_mode: BlendMode,
}

struct ParsedTag {
    name: String,
    from_frame: usize,
    to_frame: usize,
    direction: TagDirection,
}

enum ParsedCel {
    Image {
        x: i16,
        y: i16,
        opacity: u8,
        buffer: PixelBuffer,
    },
    Linked {
        opacity: u8,
        target_frame: u16,
    },
}

fn parse_layer_chunk(
    payload: &[u8],
    layer_index: usize,
    layer_opacity_valid: bool,
    limits: &AsepriteDecodeLimits,
    warnings: &mut Vec<AsepriteWarning>,
) -> Result<ParsedLayer, IoError> {
    // Reject absurd layer counts early (allow small slack for skipped tilemap layers).
    if layer_index >= limits.document.max_layers.saturating_add(64) {
        return Err(IoError::LimitExceeded {
            kind: "layers",
            limit: limits.document.max_layers,
            requested: layer_index + 1,
        });
    }

    let mut r = Reader::new(payload);
    let flags = r.read_u16("layer_flags")?;
    let layer_type = r.read_u16("layer_type")?;
    let child_level = r.read_u16("layer_child_level")?;
    let _default_w = r.read_u16("layer_default_w")?;
    let _default_h = r.read_u16("layer_default_h")?;
    let raw_blend = r.read_u16("layer_blend_mode")?;
    let raw_opacity = r.read_u8("layer_opacity")?;
    let _future = r.read_bytes(3, "layer_future")?;
    let name = read_aseprite_string(&mut r, "layer_name")?;

    let kind = match layer_type {
        LAYER_TYPE_NORMAL => Some(LayerKind::Image),
        LAYER_TYPE_GROUP => Some(LayerKind::Group),
        LAYER_TYPE_TILEMAP => {
            let _tileset_index = r.read_u32("layer_tileset_index")?;
            warnings.push(AsepriteWarning::UnsupportedLayerType {
                layer_index,
                layer_type,
            });
            None
        }
        _ => {
            return Err(IoError::InvalidFormat {
                context: "unknown_layer_type",
            });
        }
    };

    if r.remaining() != 0 {
        return Err(IoError::InvalidFormat {
            context: "layer_chunk_trailing_bytes",
        });
    }

    let blend_mode = match decode_blend_mode(raw_blend) {
        Some(m) => m,
        None => {
            warnings.push(AsepriteWarning::UnsupportedBlendMode {
                layer_index,
                blend_mode: raw_blend,
            });
            BlendMode::Normal
        }
    };

    Ok(ParsedLayer {
        name,
        kind,
        child_level,
        visible: (flags & LAYER_FLAG_VISIBLE) != 0,
        locked: (flags & LAYER_FLAG_EDITABLE) == 0,
        opacity: if layer_opacity_valid {
            raw_opacity
        } else {
            255
        },
        blend_mode,
    })
}

fn parse_cel_chunk(
    payload: &[u8],
    frame_index: usize,
    source_bpp: SourceBpp,
    limits: &AsepriteDecodeLimits,
    total_decompressed: &mut usize,
    warnings: &mut Vec<AsepriteWarning>,
) -> Result<Option<(u16, ParsedCel)>, IoError> {
    let mut r = Reader::new(payload);
    let layer_index = r.read_u16("cel_layer_index")?;
    let x = r.read_i16("cel_x")?;
    let y = r.read_i16("cel_y")?;
    let opacity = r.read_u8("cel_opacity")?;
    let cel_type = r.read_u16("cel_type")?;
    let z_index = r.read_i16("cel_z_index")?;
    let _future = r.read_bytes(5, "cel_future")?;

    if z_index != 0 {
        warnings.push(AsepriteWarning::NonZeroCelZIndex {
            frame_index,
            layer_index,
            z_index,
        });
    }

    match cel_type {
        CEL_TYPE_RAW | CEL_TYPE_COMPRESSED => {
            let cw = r.read_u16("cel_width")?;
            let ch = r.read_u16("cel_height")?;
            if cw == 0
                || ch == 0
                || cw > limits.document.max_width
                || ch > limits.document.max_height
            {
                return Err(IoError::LimitExceeded {
                    kind: "cel_dimensions",
                    limit: usize::from(limits.document.max_width.max(limits.document.max_height)),
                    requested: usize::from(cw.max(ch)),
                });
            }

            let expected_source_len = usize::from(cw)
                .checked_mul(usize::from(ch))
                .and_then(|px| px.checked_mul(source_bpp.bytes_per_pixel()))
                .ok_or(IoError::LimitExceeded {
                    kind: "decompressed_cel_bytes",
                    limit: limits.max_decompressed_cel_bytes,
                    requested: usize::MAX,
                })?;

            // Account for the final stored pixel buffer size (grayscale16 expands 2x to RGBA32).
            let stored_len = if source_bpp == SourceBpp::Grayscale16 {
                expected_source_len
                    .checked_mul(2)
                    .ok_or(IoError::LimitExceeded {
                        kind: "decompressed_cel_bytes",
                        limit: limits.max_decompressed_cel_bytes,
                        requested: usize::MAX,
                    })?
            } else {
                expected_source_len
            };

            let next_total =
                total_decompressed
                    .checked_add(stored_len)
                    .ok_or(IoError::LimitExceeded {
                        kind: "decompressed_cel_bytes",
                        limit: limits.max_decompressed_cel_bytes,
                        requested: usize::MAX,
                    })?;
            if next_total > limits.max_decompressed_cel_bytes {
                return Err(IoError::LimitExceeded {
                    kind: "decompressed_cel_bytes",
                    limit: limits.max_decompressed_cel_bytes,
                    requested: next_total,
                });
            }
            *total_decompressed = next_total;

            let raw_bytes: Vec<u8> = if cel_type == CEL_TYPE_RAW {
                let slice = r.read_bytes(expected_source_len, "cel_raw_pixels")?;
                if r.remaining() != 0 {
                    return Err(IoError::InvalidFormat {
                        context: "cel_raw_trailing_bytes",
                    });
                }
                slice.to_vec()
            } else {
                let compressed = r.read_bytes(r.remaining(), "cel_zlib_pixels")?;
                let inflated = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
                    compressed,
                    expected_source_len,
                )
                .map_err(|_| IoError::DecompressionFailed {
                    context: "aseprite_zlib_cel",
                })?;
                if inflated.len() != expected_source_len {
                    return Err(IoError::DecompressionFailed {
                        context: "aseprite_zlib_cel_size_mismatch",
                    });
                }
                inflated
            };

            let buffer = pixel_buffer_from_aseprite(source_bpp, cw, ch, raw_bytes)?;
            Ok(Some((
                layer_index,
                ParsedCel::Image {
                    x,
                    y,
                    opacity,
                    buffer,
                },
            )))
        }
        CEL_TYPE_LINKED => {
            let target_frame = r.read_u16("cel_linked_frame")?;
            if r.remaining() != 0 {
                return Err(IoError::InvalidFormat {
                    context: "cel_linked_trailing_bytes",
                });
            }
            Ok(Some((
                layer_index,
                ParsedCel::Linked {
                    opacity,
                    target_frame,
                },
            )))
        }
        CEL_TYPE_COMPRESSED_TILEMAP => {
            warnings.push(AsepriteWarning::UnsupportedCelType {
                frame_index,
                layer_index,
                cel_type,
            });
            Ok(None)
        }
        _ => Err(IoError::InvalidFormat {
            context: "unknown_cel_type",
        }),
    }
}

fn parse_tags_chunk(
    payload: &[u8],
    limits: &AsepriteDecodeLimits,
    out_tags: &mut Vec<ParsedTag>,
    warnings: &mut Vec<AsepriteWarning>,
) -> Result<(), IoError> {
    let mut r = Reader::new(payload);
    let count = usize::from(r.read_u16("tags_count")?);
    let _future = r.read_bytes(8, "tags_future")?;

    let new_total = out_tags.len().saturating_add(count);
    if new_total > limits.max_tags {
        return Err(IoError::LimitExceeded {
            kind: "tags",
            limit: limits.max_tags,
            requested: new_total,
        });
    }

    for _ in 0..count {
        let from_frame = usize::from(r.read_u16("tag_from_frame")?);
        let to_frame = usize::from(r.read_u16("tag_to_frame")?);
        let raw_dir = r.read_u8("tag_direction")?;
        let _repeat = r.read_u16("tag_repeat")?;
        let _future6 = r.read_bytes(6, "tag_future6")?;
        let _color3 = r.read_bytes(3, "tag_color")?;
        let _extra = r.read_u8("tag_extra")?;
        let name = read_aseprite_string(&mut r, "tag_name")?;

        let direction = match raw_dir {
            0 => TagDirection::Forward,
            1 => TagDirection::Reverse,
            2 => TagDirection::PingPong,
            3 => {
                warnings.push(AsepriteWarning::UnsupportedTagDirection {
                    tag_name: name.clone(),
                    direction: raw_dir,
                });
                TagDirection::PingPong
            }
            _ => {
                return Err(IoError::InvalidFormat {
                    context: "invalid_tag_direction",
                });
            }
        };

        out_tags.push(ParsedTag {
            name,
            from_frame,
            to_frame,
            direction,
        });
    }

    if r.remaining() != 0 {
        return Err(IoError::InvalidFormat {
            context: "tags_chunk_trailing_bytes",
        });
    }

    Ok(())
}

fn parse_palette_chunk(
    payload: &[u8],
    limits: &AsepriteDecodeLimits,
    palette_slot: &mut Option<Vec<Rgba8>>,
) -> Result<(), IoError> {
    let mut r = Reader::new(payload);
    let new_size = r.read_u32("palette_size")? as usize;
    let first_idx = r.read_u32("palette_first_index")? as usize;
    let last_idx = r.read_u32("palette_last_index")? as usize;
    let _future = r.read_bytes(8, "palette_future")?;

    if new_size > limits.max_palette_entries {
        return Err(IoError::LimitExceeded {
            kind: "palette_entries",
            limit: limits.max_palette_entries,
            requested: new_size,
        });
    }

    let entries = palette_slot.get_or_insert_with(Vec::new);
    entries.resize(new_size, Rgba8::TRANSPARENT);

    if new_size == 0 {
        if r.remaining() != 0 {
            return Err(IoError::InvalidFormat {
                context: "palette_chunk_trailing_bytes",
            });
        }
        return Ok(());
    }

    if first_idx > last_idx || last_idx >= new_size {
        return Err(IoError::InvalidFormat {
            context: "palette_index_range_oob",
        });
    }

    for entry in entries.iter_mut().take(last_idx + 1).skip(first_idx) {
        let entry_flags = r.read_u16("palette_entry_flags")?;
        let red = r.read_u8("palette_r")?;
        let green = r.read_u8("palette_g")?;
        let blue = r.read_u8("palette_b")?;
        let alpha = r.read_u8("palette_a")?;
        if (entry_flags & 0x0001) != 0 {
            let _name = read_aseprite_string(&mut r, "palette_entry_name")?;
        }
        *entry = Rgba8::new(red, green, blue, alpha);
    }

    if r.remaining() != 0 {
        return Err(IoError::InvalidFormat {
            context: "palette_chunk_trailing_bytes",
        });
    }

    Ok(())
}

fn pixel_buffer_from_aseprite(
    source_bpp: SourceBpp,
    width: u16,
    height: u16,
    raw: Vec<u8>,
) -> Result<PixelBuffer, IoError> {
    match source_bpp {
        SourceBpp::Rgba32 => {
            let mut buf = Rgba32Buffer::new_filled(width, height, Rgba8::TRANSPARENT)?;
            for y in 0..height {
                for x in 0..width {
                    let off = (usize::from(y) * usize::from(width) + usize::from(x)) * 4;
                    buf.set(
                        x,
                        y,
                        Rgba8::new(raw[off], raw[off + 1], raw[off + 2], raw[off + 3]),
                    )?;
                }
            }
            Ok(PixelBuffer::Rgba32(buf))
        }
        SourceBpp::Grayscale16 => {
            let mut buf = Rgba32Buffer::new_filled(width, height, Rgba8::TRANSPARENT)?;
            for y in 0..height {
                for x in 0..width {
                    let off = (usize::from(y) * usize::from(width) + usize::from(x)) * 2;
                    let v = raw[off];
                    let a = raw[off + 1];
                    buf.set(x, y, Rgba8::new(v, v, v, a))?;
                }
            }
            Ok(PixelBuffer::Rgba32(buf))
        }
        SourceBpp::Indexed8 => {
            let mut buf = Indexed8Buffer::new_filled(width, height, 0)?;
            for y in 0..height {
                for x in 0..width {
                    let off = usize::from(y) * usize::from(width) + usize::from(x);
                    buf.set(x, y, raw[off])?;
                }
            }
            Ok(PixelBuffer::Indexed8(buf))
        }
    }
}

fn collect_layers_preorder(
    doc: &Document,
    layer_ids: &[LayerId],
    depth: u16,
    out: &mut Vec<(LayerId, u16)>,
) -> Result<(), IoError> {
    for &lid in layer_ids {
        let layer = doc.layer(lid).ok_or(IoError::InvalidFormat {
            context: "missing_layer",
        })?;
        out.push((lid, depth));
        if !layer.children().is_empty() {
            let next_depth = depth.checked_add(1).ok_or(IoError::InvalidFormat {
                context: "layer_depth_overflow",
            })?;
            collect_layers_preorder(doc, layer.children(), next_depth, out)?;
        }
    }
    Ok(())
}

fn wrap_chunk(chunk_type: u16, payload: &[u8]) -> Result<Vec<u8>, IoError> {
    let size = ASEPRITE_CHUNK_HEADER_LEN
        .checked_add(payload.len())
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(IoError::ExportValidation {
            reason: "aseprite_chunk_size_overflow",
        })?;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&chunk_type.to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

fn write_frame(out: &mut Vec<u8>, duration_ms: u16, chunks: &[Vec<u8>]) -> Result<(), IoError> {
    let body_bytes: usize = chunks.iter().map(Vec::len).sum();
    let frame_bytes = ASEPRITE_FRAME_HEADER_LEN
        .checked_add(body_bytes)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(IoError::ExportValidation {
            reason: "aseprite_frame_size_overflow",
        })?;
    let chunk_count_u32 = u32::try_from(chunks.len()).map_err(|_| IoError::ExportValidation {
        reason: "aseprite_chunk_count_overflow",
    })?;
    let old_chunk_count = u16::try_from(chunks.len()).unwrap_or(0xFFFF);

    out.extend_from_slice(&frame_bytes.to_le_bytes());
    out.extend_from_slice(&ASEPRITE_FRAME_MAGIC.to_le_bytes());
    out.extend_from_slice(&old_chunk_count.to_le_bytes());
    out.extend_from_slice(&duration_ms.to_le_bytes());
    out.extend_from_slice(&[0u8; 2]);
    out.extend_from_slice(&chunk_count_u32.to_le_bytes());
    for chunk in chunks {
        out.extend_from_slice(chunk);
    }
    Ok(())
}

fn encode_palette_chunk(entries: &[Rgba8]) -> Result<Vec<u8>, IoError> {
    let count = u32::try_from(entries.len()).map_err(|_| IoError::ExportValidation {
        reason: "aseprite_palette_overflow",
    })?;
    let mut p = Vec::with_capacity(20 + entries.len() * 6);
    p.extend_from_slice(&count.to_le_bytes());
    p.extend_from_slice(&0u32.to_le_bytes());
    p.extend_from_slice(&count.saturating_sub(1).to_le_bytes());
    p.extend_from_slice(&[0u8; 8]);
    for c in entries {
        p.extend_from_slice(&0u16.to_le_bytes()); // entry flags (no name)
        p.push(c.r);
        p.push(c.g);
        p.push(c.b);
        p.push(c.a);
    }
    wrap_chunk(CHUNK_PALETTE, &p)
}

fn encode_layer_chunk(layer: &owo_pixel_core::Layer, child_level: u16) -> Result<Vec<u8>, IoError> {
    let mut flags: u16 = 0;
    if layer.visible() {
        flags |= LAYER_FLAG_VISIBLE;
    }
    if !layer.locked() {
        flags |= LAYER_FLAG_EDITABLE;
    }
    let layer_type = match layer.kind() {
        LayerKind::Image => LAYER_TYPE_NORMAL,
        LayerKind::Group => LAYER_TYPE_GROUP,
    };
    let name_bytes = layer.name().as_bytes();
    let name_len = u16::try_from(name_bytes.len()).map_err(|_| IoError::ExportValidation {
        reason: "aseprite_layer_name_overflow",
    })?;

    let mut p = Vec::with_capacity(18 + name_bytes.len());
    p.extend_from_slice(&flags.to_le_bytes());
    p.extend_from_slice(&layer_type.to_le_bytes());
    p.extend_from_slice(&child_level.to_le_bytes());
    p.extend_from_slice(&0u16.to_le_bytes());
    p.extend_from_slice(&0u16.to_le_bytes());
    p.extend_from_slice(&encode_blend_mode(layer.blend_mode()).to_le_bytes());
    p.push(layer.opacity());
    p.extend_from_slice(&[0u8; 3]);
    p.extend_from_slice(&name_len.to_le_bytes());
    p.extend_from_slice(name_bytes);
    wrap_chunk(CHUNK_LAYER, &p)
}

fn encode_tags_chunk(tags: &[owo_pixel_core::AnimationTag]) -> Result<Vec<u8>, IoError> {
    let count = u16::try_from(tags.len()).map_err(|_| IoError::ExportValidation {
        reason: "aseprite_tag_count_overflow",
    })?;
    let mut p = Vec::with_capacity(10 + tags.len() * 24);
    p.extend_from_slice(&count.to_le_bytes());
    p.extend_from_slice(&[0u8; 8]);
    for tag in tags {
        let from = u16::try_from(tag.from_frame).map_err(|_| IoError::ExportValidation {
            reason: "aseprite_tag_frame_overflow",
        })?;
        let to = u16::try_from(tag.to_frame).map_err(|_| IoError::ExportValidation {
            reason: "aseprite_tag_frame_overflow",
        })?;
        let dir: u8 = match tag.direction {
            TagDirection::Forward => 0,
            TagDirection::Reverse => 1,
            TagDirection::PingPong => 2,
        };
        let name_bytes = tag.name.as_bytes();
        let name_len = u16::try_from(name_bytes.len()).map_err(|_| IoError::ExportValidation {
            reason: "aseprite_tag_name_overflow",
        })?;
        p.extend_from_slice(&from.to_le_bytes());
        p.extend_from_slice(&to.to_le_bytes());
        p.push(dir);
        p.extend_from_slice(&0u16.to_le_bytes()); // repeat infinite
        p.extend_from_slice(&[0u8; 6]);
        p.extend_from_slice(&[0u8; 3]); // deprecated rgb
        p.push(0); // extra byte
        p.extend_from_slice(&name_len.to_le_bytes());
        p.extend_from_slice(name_bytes);
    }
    wrap_chunk(CHUNK_TAGS, &p)
}

fn encode_linked_cel_chunk(
    layer_index: u16,
    x: i16,
    y: i16,
    opacity: u8,
    linked_frame_index: u16,
) -> Result<Vec<u8>, IoError> {
    let mut p = Vec::with_capacity(18);
    p.extend_from_slice(&layer_index.to_le_bytes());
    p.extend_from_slice(&x.to_le_bytes());
    p.extend_from_slice(&y.to_le_bytes());
    p.push(opacity);
    p.extend_from_slice(&CEL_TYPE_LINKED.to_le_bytes());
    p.extend_from_slice(&0i16.to_le_bytes()); // z-index
    p.extend_from_slice(&[0u8; 5]);
    p.extend_from_slice(&linked_frame_index.to_le_bytes());
    wrap_chunk(CHUNK_CEL, &p)
}

fn encode_image_cel_chunk(
    layer_index: u16,
    x: i16,
    y: i16,
    opacity: u8,
    buf: &PixelBuffer,
    compress: bool,
) -> Result<Vec<u8>, IoError> {
    let w = buf.width();
    let h = buf.height();
    let raw = pixel_buffer_to_aseprite_bytes(buf)?;
    let (cel_type, pixel_payload) = if compress {
        (
            CEL_TYPE_COMPRESSED,
            miniz_oxide::deflate::compress_to_vec_zlib(&raw, ASEPRITE_ZLIB_LEVEL),
        )
    } else {
        (CEL_TYPE_RAW, raw)
    };

    let mut p = Vec::with_capacity(20 + pixel_payload.len());
    p.extend_from_slice(&layer_index.to_le_bytes());
    p.extend_from_slice(&x.to_le_bytes());
    p.extend_from_slice(&y.to_le_bytes());
    p.push(opacity);
    p.extend_from_slice(&cel_type.to_le_bytes());
    p.extend_from_slice(&0i16.to_le_bytes()); // z-index
    p.extend_from_slice(&[0u8; 5]);
    p.extend_from_slice(&w.to_le_bytes());
    p.extend_from_slice(&h.to_le_bytes());
    p.extend_from_slice(&pixel_payload);
    wrap_chunk(CHUNK_CEL, &p)
}

fn pixel_buffer_to_aseprite_bytes(buf: &PixelBuffer) -> Result<Vec<u8>, IoError> {
    match buf {
        PixelBuffer::Rgba32(b) => Ok(b.as_bytes().to_vec()),
        PixelBuffer::Indexed8(b) => Ok(b.as_bytes().to_vec()),
        PixelBuffer::Indexed4(b) => {
            let w = b.width();
            let h = b.height();
            let mut out = Vec::with_capacity(usize::from(w) * usize::from(h));
            for y in 0..h {
                for x in 0..w {
                    out.push(b.get(x, y)?);
                }
            }
            Ok(out)
        }
    }
}

const fn encode_blend_mode(mode: BlendMode) -> u16 {
    match mode {
        BlendMode::Normal => 0,
        BlendMode::Multiply => 1,
        BlendMode::Screen => 2,
        BlendMode::Overlay => 3,
        BlendMode::Add => 14,
        BlendMode::Subtract => 15,
    }
}

const fn decode_blend_mode(raw: u16) -> Option<BlendMode> {
    match raw {
        0 => Some(BlendMode::Normal),
        1 => Some(BlendMode::Multiply),
        2 => Some(BlendMode::Screen),
        3 => Some(BlendMode::Overlay),
        14 => Some(BlendMode::Add),
        15 => Some(BlendMode::Subtract),
        _ => None,
    }
}

fn read_aseprite_string(r: &mut Reader<'_>, context: &'static str) -> Result<String, IoError> {
    let len = usize::from(r.read_u16(context)?);
    if len > MAX_NAME_BYTES {
        return Err(IoError::LimitExceeded {
            kind: context,
            limit: MAX_NAME_BYTES,
            requested: len,
        });
    }
    let bytes = r.read_bytes(len, context)?;
    let s = core::str::from_utf8(bytes).map_err(|_| IoError::InvalidUtf8 { context })?;
    Ok(s.to_owned())
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    const fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, len: usize, context: &'static str) -> Result<&'a [u8], IoError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(IoError::Truncated { context })?;
        if end > self.bytes.len() {
            return Err(IoError::Truncated { context });
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self, context: &'static str) -> Result<u8, IoError> {
        Ok(self.read_bytes(1, context)?[0])
    }

    fn read_u16(&mut self, context: &'static str) -> Result<u16, IoError> {
        let b = self.read_bytes(2, context)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_i16(&mut self, context: &'static str) -> Result<i16, IoError> {
        let b = self.read_bytes(2, context)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self, context: &'static str) -> Result<u32, IoError> {
        let b = self.read_bytes(4, context)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}
