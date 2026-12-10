use std::collections::{BTreeMap, BTreeSet};

use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, Document, DocumentLimits, FrameId, Indexed4Buffer,
    Indexed8Buffer, LayerId, LayerKind, MAX_CANVAS_DIM, MAX_PALETTE_INDEXED8, MAX_TAGS,
    MIN_CANVAS_DIM, Palette, PixelBuffer, Rgba8, Rgba32Buffer, TagDirection,
};

use crate::IoError;

/// Canonical 6-byte versioned magic prefix for `.opix` v1 files (`OPIX\0\x01`).
pub const OPIX_MAGIC_V1: &[u8; 6] = b"OPIX\0\x01";
/// Default cumulative decompressed cel byte budget (64 MiB).
pub const DEFAULT_MAX_DECOMPRESSED_CEL_BYTES: usize = 64 * 1024 * 1024;
/// Default maximum `.opix` file size accepted by `load_opix` / `decode_opix` (64 MiB).
pub const DEFAULT_MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
/// Default maximum metadata entries per `.opix` project.
pub const DEFAULT_MAX_METADATA_ENTRIES: usize = 256;
/// Default maximum total metadata UTF-8 bytes per `.opix` project (64 KiB).
pub const DEFAULT_MAX_METADATA_BYTES: usize = 64 * 1024;
/// Maximum UTF-8 byte length for a single layer or tag name.
pub const MAX_NAME_BYTES: usize = 256;
/// Maximum UTF-8 byte length for a single metadata key.
pub const MAX_METADATA_KEY_BYTES: usize = 256;
/// Maximum UTF-8 byte length for a single metadata value.
pub const MAX_METADATA_VALUE_BYTES: usize = 4096;

const HEADER_BODY_LEN: usize = 28;
const DIGEST_LEN: usize = 32;
const MIN_FILE_LEN: usize = OPIX_MAGIC_V1.len() + HEADER_BODY_LEN + DIGEST_LEN;

const FLAG_WRAP_X: u8 = 0x01;
const FLAG_WRAP_Y: u8 = 0x02;
const LAYER_FLAG_VISIBLE: u8 = 0x01;
const LAYER_FLAG_LOCKED: u8 = 0x02;

/// Canonical deterministic key-value project metadata (e.g., procgen seed/preset).
pub type OpixMetadata = BTreeMap<String, String>;

/// Decoded `.opix` project containing the core [`Document`] and canonical metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpixProject {
    pub document: Document,
    pub metadata: OpixMetadata,
}

/// Fail-closed pre-allocation limits enforced before decoding untrusted `.opix` payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpixDecodeLimits {
    pub document: DocumentLimits,
    pub max_decompressed_cel_bytes: usize,
    pub max_file_bytes: usize,
    pub max_tags: usize,
    pub max_metadata_entries: usize,
    pub max_metadata_bytes: usize,
}

impl Default for OpixDecodeLimits {
    fn default() -> Self {
        Self {
            document: DocumentLimits::strict_max(),
            max_decompressed_cel_bytes: DEFAULT_MAX_DECOMPRESSED_CEL_BYTES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_tags: MAX_TAGS,
            max_metadata_entries: DEFAULT_MAX_METADATA_ENTRIES,
            max_metadata_bytes: DEFAULT_MAX_METADATA_BYTES,
        }
    }
}

/// Encode a [`Document`] with empty metadata into canonical `.opix` v1 bytes.
pub fn encode_document(doc: &Document) -> Result<Vec<u8>, IoError> {
    encode_opix(doc, &OpixMetadata::new())
}

/// Encode a [`Document`] and canonical [`OpixMetadata`] into deterministic `.opix` v1 bytes.
pub fn encode_opix(doc: &Document, metadata: &OpixMetadata) -> Result<Vec<u8>, IoError> {
    doc.validate_invariants()?;

    if metadata.len() > DEFAULT_MAX_METADATA_ENTRIES {
        return Err(IoError::LimitExceeded {
            kind: "metadata_entries",
            limit: DEFAULT_MAX_METADATA_ENTRIES,
            requested: metadata.len(),
        });
    }
    let mut total_meta_bytes: usize = 0;
    for (k, v) in metadata {
        if k.is_empty() || k.len() > MAX_METADATA_KEY_BYTES {
            return Err(IoError::InvalidFormat {
                context: "metadata_key_length",
            });
        }
        if v.len() > MAX_METADATA_VALUE_BYTES {
            return Err(IoError::LimitExceeded {
                kind: "metadata_value_bytes",
                limit: MAX_METADATA_VALUE_BYTES,
                requested: v.len(),
            });
        }
        total_meta_bytes = total_meta_bytes
            .checked_add(k.len())
            .and_then(|n| n.checked_add(v.len()))
            .ok_or(IoError::InvalidFormat {
                context: "metadata_size_overflow",
            })?;
        if total_meta_bytes > DEFAULT_MAX_METADATA_BYTES {
            return Err(IoError::LimitExceeded {
                kind: "metadata_total_bytes",
                limit: DEFAULT_MAX_METADATA_BYTES,
                requested: total_meta_bytes,
            });
        }
    }

    // Collect layers in deterministic pre-order so parent index always precedes children.
    let mut ordered_layers: Vec<(LayerId, i32)> = Vec::with_capacity(doc.layer_count());
    collect_layers_preorder(doc, doc.root_layers(), -1, &mut ordered_layers)?;

    // Validate layer & tag name lengths before emitting header.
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

    // Collect sparse cel data pool and cel placements in canonical (layer_idx, frame_idx) order.
    let frames = doc.frames();
    let mut cel_data_map: BTreeMap<owo_pixel_core::CelDataId, u32> = BTreeMap::new();
    let mut cel_data_buffers: Vec<&PixelBuffer> = Vec::new();
    let mut cel_placements: Vec<(u16, u16, i32, i32, u8, u32)> = Vec::new();

    for (layer_idx, &(lid, _)) in ordered_layers.iter().enumerate() {
        let layer_idx_u16 = u16::try_from(layer_idx).map_err(|_| IoError::InvalidFormat {
            context: "layer_count_overflow",
        })?;
        for (frame_idx, frame) in frames.iter().enumerate() {
            let frame_idx_u16 = u16::try_from(frame_idx).map_err(|_| IoError::InvalidFormat {
                context: "frame_count_overflow",
            })?;
            if let Some(cel) = doc.cel(lid, frame.id) {
                let buf = doc.cel_buffer(cel.data_id).ok_or(IoError::InvalidFormat {
                    context: "missing_cel_buffer",
                })?;
                // Skip all-transparent cels so decode_opix never drops a cel silently.
                if buf.non_empty_bounds(doc.palette()).is_none() {
                    continue;
                }
                let data_index = if let Some(&existing) = cel_data_map.get(&cel.data_id) {
                    existing
                } else {
                    let idx = u32::try_from(cel_data_buffers.len()).map_err(|_| {
                        IoError::InvalidFormat {
                            context: "cel_data_count_overflow",
                        }
                    })?;
                    cel_data_map.insert(cel.data_id, idx);
                    cel_data_buffers.push(buf);
                    idx
                };
                cel_placements.push((
                    layer_idx_u16,
                    frame_idx_u16,
                    cel.x,
                    cel.y,
                    cel.opacity,
                    data_index,
                ));
            }
        }
    }

    let palette = doc.palette();
    let max_palette = doc
        .color_mode()
        .max_palette_entries()
        .unwrap_or(MAX_PALETTE_INDEXED8);
    if palette.entries().len() > max_palette {
        return Err(IoError::LimitExceeded {
            kind: "palette_entries",
            limit: max_palette,
            requested: palette.entries().len(),
        });
    }
    let palette_len =
        u16::try_from(palette.entries().len()).map_err(|_| IoError::InvalidFormat {
            context: "palette_len_overflow",
        })?;
    let layer_count = u16::try_from(ordered_layers.len()).map_err(|_| IoError::InvalidFormat {
        context: "layer_count_overflow",
    })?;
    let frame_count = u16::try_from(frames.len()).map_err(|_| IoError::InvalidFormat {
        context: "frame_count_overflow",
    })?;
    let tag_count = u16::try_from(doc.tags().len()).map_err(|_| IoError::InvalidFormat {
        context: "tag_count_overflow",
    })?;
    let cel_data_count =
        u32::try_from(cel_data_buffers.len()).map_err(|_| IoError::InvalidFormat {
            context: "cel_data_count_overflow",
        })?;
    let cel_count = u32::try_from(cel_placements.len()).map_err(|_| IoError::InvalidFormat {
        context: "cel_count_overflow",
    })?;
    let metadata_count = u32::try_from(metadata.len()).map_err(|_| IoError::InvalidFormat {
        context: "metadata_count_overflow",
    })?;

    let mut out = Vec::with_capacity(MIN_FILE_LEN + 256);

    // 1. Magic + version.
    out.extend_from_slice(OPIX_MAGIC_V1);

    // 2. Fixed canonical little-endian header (28 bytes).
    out.extend_from_slice(&doc.size().width().to_le_bytes());
    out.extend_from_slice(&doc.size().height().to_le_bytes());
    out.push(encode_color_mode(doc.color_mode()));
    let mut flags = 0u8;
    if doc.wrap_x() {
        flags |= FLAG_WRAP_X;
    }
    if doc.wrap_y() {
        flags |= FLAG_WRAP_Y;
    }
    out.push(flags);
    match palette.transparent_index() {
        Some(idx) => {
            out.push(1);
            out.push(idx);
        }
        None => {
            out.push(0);
            out.push(0);
        }
    }
    out.extend_from_slice(&palette_len.to_le_bytes());
    out.extend_from_slice(&layer_count.to_le_bytes());
    out.extend_from_slice(&frame_count.to_le_bytes());
    out.extend_from_slice(&tag_count.to_le_bytes());
    out.extend_from_slice(&cel_data_count.to_le_bytes());
    out.extend_from_slice(&cel_count.to_le_bytes());
    out.extend_from_slice(&metadata_count.to_le_bytes());

    // 3. Palette entries.
    for color in palette.entries() {
        out.extend_from_slice(&color.to_bytes());
    }

    // 4. Layers (pre-order).
    for &(lid, parent_idx) in &ordered_layers {
        let layer = doc.layer(lid).ok_or(IoError::InvalidFormat {
            context: "missing_layer",
        })?;
        out.extend_from_slice(&parent_idx.to_le_bytes());
        out.push(encode_layer_kind(layer.kind()));
        let mut lflags = 0u8;
        if layer.visible() {
            lflags |= LAYER_FLAG_VISIBLE;
        }
        if layer.locked() {
            lflags |= LAYER_FLAG_LOCKED;
        }
        out.push(lflags);
        out.push(layer.opacity());
        out.push(encode_blend_mode(layer.blend_mode()));
        let name_bytes = layer.name().as_bytes();
        let name_len = u16::try_from(name_bytes.len()).map_err(|_| IoError::InvalidFormat {
            context: "layer_name_len",
        })?;
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(name_bytes);
    }

    // 5. Frames.
    for frame in frames {
        out.extend_from_slice(&frame.duration_ms.to_le_bytes());
    }

    // 6. Animation tags.
    for tag in doc.tags() {
        let from_f = u16::try_from(tag.from_frame).map_err(|_| IoError::InvalidFormat {
            context: "tag_from_frame",
        })?;
        let to_f = u16::try_from(tag.to_frame).map_err(|_| IoError::InvalidFormat {
            context: "tag_to_frame",
        })?;
        out.extend_from_slice(&from_f.to_le_bytes());
        out.extend_from_slice(&to_f.to_le_bytes());
        out.push(encode_tag_direction(tag.direction));
        let name_bytes = tag.name.as_bytes();
        let name_len = u16::try_from(name_bytes.len()).map_err(|_| IoError::InvalidFormat {
            context: "tag_name_len",
        })?;
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(name_bytes);
    }

    // 7. LZ4-compressed sparse cel data pool.
    for buf in &cel_data_buffers {
        let raw = pixel_buffer_raw_bytes(buf);
        let uncompressed_len = u32::try_from(raw.len()).map_err(|_| IoError::InvalidFormat {
            context: "cel_uncompressed_len",
        })?;
        let compressed = lz4_flex::block::compress(raw);
        let compressed_len =
            u32::try_from(compressed.len()).map_err(|_| IoError::InvalidFormat {
                context: "cel_compressed_len",
            })?;
        out.extend_from_slice(&buf.width().to_le_bytes());
        out.extend_from_slice(&buf.height().to_le_bytes());
        out.extend_from_slice(&uncompressed_len.to_le_bytes());
        out.extend_from_slice(&compressed_len.to_le_bytes());
        out.extend_from_slice(&compressed);
    }

    // 8. Cel placements.
    for &(layer_idx, frame_idx, x, y, opacity, data_index) in &cel_placements {
        out.extend_from_slice(&layer_idx.to_le_bytes());
        out.extend_from_slice(&frame_idx.to_le_bytes());
        out.extend_from_slice(&x.to_le_bytes());
        out.extend_from_slice(&y.to_le_bytes());
        out.push(opacity);
        out.extend_from_slice(&data_index.to_le_bytes());
    }

    // 9. Canonical sorted UTF-8 metadata.
    for (k, v) in metadata {
        let k_len = u16::try_from(k.len()).map_err(|_| IoError::InvalidFormat {
            context: "metadata_key_len",
        })?;
        let v_len = u32::try_from(v.len()).map_err(|_| IoError::InvalidFormat {
            context: "metadata_val_len",
        })?;
        out.extend_from_slice(&k_len.to_le_bytes());
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(&v_len.to_le_bytes());
        out.extend_from_slice(v.as_bytes());
    }

    // 10. Trailing 32-byte BLAKE3 integrity digest over all preceding bytes.
    let digest = blake3::hash(&out);
    out.extend_from_slice(digest.as_bytes());

    Ok(out)
}

/// Decode and verify `.opix` v1 bytes with strict pre-allocation and integrity checks.
pub fn decode_opix(bytes: &[u8], limits: &OpixDecodeLimits) -> Result<OpixProject, IoError> {
    if bytes.len() > limits.max_file_bytes {
        return Err(IoError::LimitExceeded {
            kind: "file_bytes",
            limit: limits.max_file_bytes,
            requested: bytes.len(),
        });
    }
    if bytes.len() < MIN_FILE_LEN {
        return Err(IoError::Truncated {
            context: "header_and_digest",
        });
    }

    let payload_len = bytes.len() - DIGEST_LEN;
    let payload = &bytes[..payload_len];
    let mut stored_digest = [0u8; DIGEST_LEN];
    stored_digest.copy_from_slice(&bytes[payload_len..]);

    // Verify trailing BLAKE3 digest in constant time before parsing any untrusted field.
    let computed_digest = blake3::hash(payload);
    if computed_digest != blake3::Hash::from_bytes(stored_digest) {
        return Err(IoError::DigestMismatch);
    }

    let mut r = Reader::new(payload);
    let magic = r.read_bytes(OPIX_MAGIC_V1.len(), "magic")?;
    if magic != OPIX_MAGIC_V1 {
        return Err(IoError::InvalidMagic);
    }

    // Parse & validate fixed header before any allocation.
    let width = r.read_u16("width")?;
    let height = r.read_u16("height")?;
    if width < MIN_CANVAS_DIM || width > limits.document.max_width {
        return Err(IoError::LimitExceeded {
            kind: "canvas_width",
            limit: usize::from(limits.document.max_width),
            requested: usize::from(width),
        });
    }
    if height < MIN_CANVAS_DIM || height > limits.document.max_height {
        return Err(IoError::LimitExceeded {
            kind: "canvas_height",
            limit: usize::from(limits.document.max_height),
            requested: usize::from(height),
        });
    }
    let size = CanvasSize::new(width, height)?;

    let color_mode = decode_color_mode(r.read_u8("color_mode")?)?;
    let flags = r.read_u8("flags")?;
    if (flags & !(FLAG_WRAP_X | FLAG_WRAP_Y)) != 0 {
        return Err(IoError::InvalidFormat {
            context: "reserved_header_flags",
        });
    }
    let wrap_x = (flags & FLAG_WRAP_X) != 0;
    let wrap_y = (flags & FLAG_WRAP_Y) != 0;

    let transparent_flag = r.read_u8("transparent_index_flag")?;
    let transparent_raw = r.read_u8("transparent_index")?;
    let transparent_index = match transparent_flag {
        0 => {
            if transparent_raw != 0 {
                return Err(IoError::InvalidFormat {
                    context: "non_zero_absent_transparent_index",
                });
            }
            None
        }
        1 => Some(transparent_raw),
        _ => {
            return Err(IoError::InvalidFormat {
                context: "transparent_index_flag",
            });
        }
    };

    let palette_len = usize::from(r.read_u16("palette_len")?);
    let max_palette = color_mode
        .max_palette_entries()
        .unwrap_or(MAX_PALETTE_INDEXED8);
    if palette_len > max_palette {
        return Err(IoError::LimitExceeded {
            kind: "palette_entries",
            limit: max_palette,
            requested: palette_len,
        });
    }

    let layer_count = usize::from(r.read_u16("layer_count")?);
    if layer_count == 0 {
        return Err(IoError::InvalidFormat {
            context: "opix_no_layers",
        });
    }
    if layer_count > limits.document.max_layers {
        return Err(IoError::LimitExceeded {
            kind: "layers",
            limit: limits.document.max_layers,
            requested: layer_count,
        });
    }

    let frame_count = usize::from(r.read_u16("frame_count")?);
    if frame_count == 0 || frame_count > limits.document.max_frames {
        return Err(IoError::LimitExceeded {
            kind: "frames",
            limit: limits.document.max_frames,
            requested: frame_count,
        });
    }

    let tag_count = usize::from(r.read_u16("tag_count")?);
    let max_tags = limits.max_tags.min(MAX_TAGS);
    if tag_count > max_tags {
        return Err(IoError::LimitExceeded {
            kind: "tags",
            limit: max_tags,
            requested: tag_count,
        });
    }

    let max_cels = layer_count
        .checked_mul(frame_count)
        .ok_or(IoError::InvalidFormat {
            context: "max_cels_overflow",
        })?;
    let cel_data_count = r.read_u32("cel_data_count")? as usize;
    if cel_data_count > max_cels {
        return Err(IoError::LimitExceeded {
            kind: "cel_data_count",
            limit: max_cels,
            requested: cel_data_count,
        });
    }
    let cel_count = r.read_u32("cel_count")? as usize;
    if cel_count > max_cels {
        return Err(IoError::LimitExceeded {
            kind: "cel_count",
            limit: max_cels,
            requested: cel_count,
        });
    }
    let metadata_count = r.read_u32("metadata_count")? as usize;
    if metadata_count > limits.max_metadata_entries {
        return Err(IoError::LimitExceeded {
            kind: "metadata_entries",
            limit: limits.max_metadata_entries,
            requested: metadata_count,
        });
    }

    // Verify minimum remaining bytes before allocating any section Vec.
    let min_required = palette_len
        .saturating_mul(4)
        .saturating_add(layer_count.saturating_mul(10))
        .saturating_add(frame_count.saturating_mul(4))
        .saturating_add(tag_count.saturating_mul(7))
        .saturating_add(cel_data_count.saturating_mul(12))
        .saturating_add(cel_count.saturating_mul(17))
        .saturating_add(metadata_count.saturating_mul(6));
    if min_required > r.remaining() {
        return Err(IoError::Truncated {
            context: "section_counts_exceed_payload",
        });
    }

    // 3. Palette.
    let mut palette_entries = Vec::with_capacity(palette_len);
    for _ in 0..palette_len {
        let rgba = r.read_bytes(4, "palette_entry")?;
        palette_entries.push(Rgba8::from_bytes([rgba[0], rgba[1], rgba[2], rgba[3]]));
    }
    let palette = Palette::new(color_mode, palette_entries, transparent_index)?;

    let mut doc = Document::new_with_limits(size, color_mode, limits.document)?;
    doc.set_palette(palette)?;
    doc.set_wrap(wrap_x, wrap_y);

    // Track the default initial layer so we remove it once the first decoded layer is added.
    let mut initial_layer = doc.root_layers().first().copied();

    // 4. Layers.
    let mut layer_ids: Vec<LayerId> = Vec::with_capacity(layer_count);
    let mut locked_layers: Vec<LayerId> = Vec::new();
    for idx in 0..layer_count {
        let parent_raw = r.read_i32("layer_parent")?;
        let parent = if parent_raw == -1 {
            None
        } else if parent_raw >= 0 && (parent_raw as usize) < idx {
            Some(layer_ids[parent_raw as usize])
        } else {
            return Err(IoError::InvalidFormat {
                context: "layer_parent_out_of_order",
            });
        };
        let kind = decode_layer_kind(r.read_u8("layer_kind")?)?;
        let lflags = r.read_u8("layer_flags")?;
        if (lflags & !(LAYER_FLAG_VISIBLE | LAYER_FLAG_LOCKED)) != 0 {
            return Err(IoError::InvalidFormat {
                context: "reserved_layer_flags",
            });
        }
        let visible = (lflags & LAYER_FLAG_VISIBLE) != 0;
        let locked = (lflags & LAYER_FLAG_LOCKED) != 0;
        let opacity = r.read_u8("layer_opacity")?;
        let blend_mode = decode_blend_mode(r.read_u8("layer_blend_mode")?)?;
        let name_len = usize::from(r.read_u16("layer_name_len")?);
        if name_len > MAX_NAME_BYTES {
            return Err(IoError::LimitExceeded {
                kind: "layer_name_bytes",
                limit: MAX_NAME_BYTES,
                requested: name_len,
            });
        }
        let name_bytes = r.read_bytes(name_len, "layer_name")?;
        let name = core::str::from_utf8(name_bytes).map_err(|_| IoError::InvalidUtf8 {
            context: "layer_name",
        })?;

        let lid = if initial_layer.is_some()
            && doc.layer_count() >= limits.document.max_layers
            && kind == LayerKind::Image
            && parent.is_none()
            && !name.trim().is_empty()
        {
            let init = initial_layer.take().expect("checked is_some");
            doc.rename_layer(init, name)?;
            init
        } else {
            let added = doc.add_layer(name, kind, parent)?;
            if let Some(init) = initial_layer.take() {
                doc.remove_layer(init)?;
            }
            added
        };
        doc.set_layer_visible(lid, visible)?;
        doc.set_layer_opacity(lid, opacity)?;
        doc.set_layer_blend_mode(lid, blend_mode)?;
        if locked {
            locked_layers.push(lid);
        }
        layer_ids.push(lid);
    }

    // 5. Frames.
    let mut frame_ids: Vec<FrameId> = Vec::with_capacity(frame_count);
    for idx in 0..frame_count {
        let duration_ms = r.read_u32("frame_duration_ms")?;
        if idx == 0 {
            doc.set_frame_duration(0, duration_ms)?;
            frame_ids.push(doc.frame_id(0)?);
        } else {
            frame_ids.push(doc.add_frame(duration_ms)?);
        }
    }

    // 6. Animation tags.
    for _ in 0..tag_count {
        let from_frame = usize::from(r.read_u16("tag_from_frame")?);
        let to_frame = usize::from(r.read_u16("tag_to_frame")?);
        let direction = decode_tag_direction(r.read_u8("tag_direction")?)?;
        let name_len = usize::from(r.read_u16("tag_name_len")?);
        if name_len > MAX_NAME_BYTES {
            return Err(IoError::LimitExceeded {
                kind: "tag_name_bytes",
                limit: MAX_NAME_BYTES,
                requested: name_len,
            });
        }
        let name_bytes = r.read_bytes(name_len, "tag_name")?;
        let name = core::str::from_utf8(name_bytes).map_err(|_| IoError::InvalidUtf8 {
            context: "tag_name",
        })?;
        doc.add_tag(name, from_frame, to_frame, direction)?;
    }

    // 7. LZ4-compressed sparse cel data pool with strict pre-allocation & zip-bomb guards.
    let mut cel_buffers: Vec<Option<PixelBuffer>> = Vec::with_capacity(cel_data_count);
    let mut total_decompressed: usize = 0;
    for _ in 0..cel_data_count {
        let cw = r.read_u16("cel_width")?;
        let ch = r.read_u16("cel_height")?;
        if cw == 0 || ch == 0 || cw > limits.document.max_width || ch > limits.document.max_height {
            return Err(IoError::LimitExceeded {
                kind: "cel_dimensions",
                limit: usize::from(limits.document.max_width.max(limits.document.max_height)),
                requested: usize::from(cw.max(ch)),
            });
        }
        let expected_len = expected_cel_byte_len(color_mode, cw, ch)?;
        let declared_uncompressed = r.read_u32("cel_uncompressed_len")? as usize;
        if declared_uncompressed != expected_len {
            return Err(IoError::InvalidFormat {
                context: "cel_uncompressed_len_mismatch",
            });
        }
        total_decompressed =
            total_decompressed
                .checked_add(expected_len)
                .ok_or(IoError::LimitExceeded {
                    kind: "decompressed_cel_bytes",
                    limit: limits.max_decompressed_cel_bytes,
                    requested: usize::MAX,
                })?;
        if total_decompressed > limits.max_decompressed_cel_bytes {
            return Err(IoError::LimitExceeded {
                kind: "decompressed_cel_bytes",
                limit: limits.max_decompressed_cel_bytes,
                requested: total_decompressed,
            });
        }
        let compressed_len = r.read_u32("cel_compressed_len")? as usize;
        let compressed = r.read_bytes(compressed_len, "cel_compressed_bytes")?;
        let raw = lz4_flex::block::decompress(compressed, expected_len).map_err(|_| {
            IoError::DecompressionFailed {
                context: "lz4_cel_payload",
            }
        })?;
        if raw.len() != expected_len {
            return Err(IoError::DecompressionFailed {
                context: "lz4_output_size_mismatch",
            });
        }
        cel_buffers.push(Some(pixel_buffer_from_raw(color_mode, cw, ch, raw)?));
    }

    // 8. Cel placements (reconstructing linked cels without cloning buffers).
    let mut prev_key: Option<(u16, u16)> = None;
    let mut referenced_data: BTreeSet<usize> = BTreeSet::new();
    let mut data_owners: Vec<Option<(LayerId, FrameId, i32, i32)>> = vec![None; cel_data_count];

    for _ in 0..cel_count {
        let layer_idx = r.read_u16("cel_layer_index")?;
        let frame_idx = r.read_u16("cel_frame_index")?;
        let x = r.read_i32("cel_x")?;
        let y = r.read_i32("cel_y")?;
        let opacity = r.read_u8("cel_opacity")?;
        let data_idx = r.read_u32("cel_data_index")? as usize;

        if let Some(prev) = prev_key
            && (layer_idx, frame_idx) <= prev
        {
            return Err(IoError::InvalidFormat {
                context: "cel_placement_order_or_duplicate",
            });
        }
        prev_key = Some((layer_idx, frame_idx));

        let lid = *layer_ids
            .get(usize::from(layer_idx))
            .ok_or(IoError::InvalidFormat {
                context: "cel_layer_index_oob",
            })?;
        let fid = *frame_ids
            .get(usize::from(frame_idx))
            .ok_or(IoError::InvalidFormat {
                context: "cel_frame_index_oob",
            })?;
        if data_idx >= cel_buffers.len() {
            return Err(IoError::InvalidFormat {
                context: "cel_data_index_oob",
            });
        }
        referenced_data.insert(data_idx);

        if let Some((owner_lid, src_fid, owner_x, owner_y)) = data_owners[data_idx] {
            if owner_lid != lid || owner_x != x || owner_y != y {
                return Err(IoError::InvalidFormat {
                    context: "cel_data_reused_across_layers_or_offsets",
                });
            }
            doc.link_cel(lid, src_fid, fid)?;
            doc.set_cel_opacity(lid, fid, opacity)?;
        } else {
            let buf = cel_buffers[data_idx].take().ok_or(IoError::InvalidFormat {
                context: "cel_data_already_consumed",
            })?;
            let placed = doc.put_cel(lid, fid, x, y, buf)?;
            if placed.is_none() {
                return Err(IoError::InvalidFormat {
                    context: "empty_cel_buffer",
                });
            }
            doc.set_cel_opacity(lid, fid, opacity)?;
            data_owners[data_idx] = Some((lid, fid, x, y));
        }
    }

    if referenced_data.len() != cel_buffers.len() {
        return Err(IoError::InvalidFormat {
            context: "orphaned_cel_data",
        });
    }

    // Apply layer lock flags after all cels have been populated.
    for lid in locked_layers {
        doc.set_layer_locked(lid, true)?;
    }

    // 9. Canonical sorted UTF-8 metadata.
    let mut metadata = OpixMetadata::new();
    let mut total_meta_bytes: usize = 0;
    for _ in 0..metadata_count {
        let k_len = usize::from(r.read_u16("metadata_key_len")?);
        if k_len == 0 || k_len > MAX_METADATA_KEY_BYTES {
            return Err(IoError::InvalidFormat {
                context: "metadata_key_length",
            });
        }
        let k_bytes = r.read_bytes(k_len, "metadata_key")?;
        let key = core::str::from_utf8(k_bytes)
            .map_err(|_| IoError::InvalidUtf8 {
                context: "metadata_key",
            })?
            .to_string();

        let v_len = r.read_u32("metadata_val_len")? as usize;
        if v_len > MAX_METADATA_VALUE_BYTES {
            return Err(IoError::LimitExceeded {
                kind: "metadata_value_bytes",
                limit: MAX_METADATA_VALUE_BYTES,
                requested: v_len,
            });
        }
        total_meta_bytes = total_meta_bytes
            .checked_add(k_len)
            .and_then(|n| n.checked_add(v_len))
            .ok_or(IoError::LimitExceeded {
                kind: "metadata_total_bytes",
                limit: limits.max_metadata_bytes,
                requested: usize::MAX,
            })?;
        if total_meta_bytes > limits.max_metadata_bytes {
            return Err(IoError::LimitExceeded {
                kind: "metadata_total_bytes",
                limit: limits.max_metadata_bytes,
                requested: total_meta_bytes,
            });
        }
        let v_bytes = r.read_bytes(v_len, "metadata_value")?;
        let val = core::str::from_utf8(v_bytes)
            .map_err(|_| IoError::InvalidUtf8 {
                context: "metadata_value",
            })?
            .to_string();

        if let Some(prev) = metadata.keys().next_back()
            && key <= *prev
        {
            return Err(IoError::InvalidFormat {
                context: "metadata_order_or_duplicate",
            });
        }
        metadata.insert(key, val);
    }

    if r.remaining() != 0 {
        return Err(IoError::TrailingBytes {
            remaining: r.remaining(),
        });
    }

    doc.validate_invariants()?;
    Ok(OpixProject {
        document: doc,
        metadata,
    })
}

fn collect_layers_preorder(
    doc: &Document,
    ids: &[LayerId],
    parent_idx: i32,
    out: &mut Vec<(LayerId, i32)>,
) -> Result<(), IoError> {
    for &id in ids {
        let current_idx = i32::try_from(out.len()).map_err(|_| IoError::InvalidFormat {
            context: "layer_index_overflow",
        })?;
        out.push((id, parent_idx));
        let layer = doc.layer(id).ok_or(IoError::InvalidFormat {
            context: "missing_layer",
        })?;
        collect_layers_preorder(doc, layer.children(), current_idx, out)?;
    }
    Ok(())
}

fn expected_cel_byte_len(mode: ColorMode, width: u16, height: u16) -> Result<usize, IoError> {
    if width == 0 || height == 0 || width > MAX_CANVAS_DIM || height > MAX_CANVAS_DIM {
        return Err(IoError::InvalidFormat {
            context: "invalid_cel_dimensions",
        });
    }
    let pixels =
        usize::from(width)
            .checked_mul(usize::from(height))
            .ok_or(IoError::InvalidFormat {
                context: "cel_pixel_count_overflow",
            })?;
    match mode {
        ColorMode::Indexed4 => Ok(pixels.div_ceil(2)),
        ColorMode::Indexed8 => Ok(pixels),
        ColorMode::Rgba32 => pixels.checked_mul(4).ok_or(IoError::InvalidFormat {
            context: "cel_rgba_len_overflow",
        }),
    }
}

fn pixel_buffer_raw_bytes(buf: &PixelBuffer) -> &[u8] {
    match buf {
        PixelBuffer::Indexed4(b) => b.as_packed_bytes(),
        PixelBuffer::Indexed8(b) => b.as_bytes(),
        PixelBuffer::Rgba32(b) => b.as_bytes(),
    }
}

fn pixel_buffer_from_raw(
    mode: ColorMode,
    width: u16,
    height: u16,
    raw: Vec<u8>,
) -> Result<PixelBuffer, IoError> {
    match mode {
        ColorMode::Indexed4 => {
            let pixels = usize::from(width) * usize::from(height);
            if (pixels & 1) == 1
                && let Some(&last) = raw.last()
                && (last & 0xF0) != 0
            {
                return Err(IoError::InvalidFormat {
                    context: "indexed4_non_zero_padding_nibble",
                });
            }
            let mut buf = Indexed4Buffer::new_filled(width, height, 0)?;
            for y in 0..height {
                for x in 0..width {
                    let idx = usize::from(y) * usize::from(width) + usize::from(x);
                    let byte = raw[idx >> 1];
                    let val = if (idx & 1) == 0 {
                        byte & 0x0F
                    } else {
                        (byte >> 4) & 0x0F
                    };
                    buf.set(x, y, val)?;
                }
            }
            Ok(PixelBuffer::Indexed4(buf))
        }
        ColorMode::Indexed8 => {
            let mut buf = Indexed8Buffer::new_filled(width, height, 0)?;
            for y in 0..height {
                for x in 0..width {
                    let idx = usize::from(y) * usize::from(width) + usize::from(x);
                    buf.set(x, y, raw[idx])?;
                }
            }
            Ok(PixelBuffer::Indexed8(buf))
        }
        ColorMode::Rgba32 => Ok(PixelBuffer::Rgba32(Rgba32Buffer::from_raw(
            width, height, raw,
        )?)),
    }
}

const fn encode_color_mode(mode: ColorMode) -> u8 {
    match mode {
        ColorMode::Indexed4 => 0,
        ColorMode::Indexed8 => 1,
        ColorMode::Rgba32 => 2,
    }
}

const fn decode_color_mode(raw: u8) -> Result<ColorMode, IoError> {
    match raw {
        0 => Ok(ColorMode::Indexed4),
        1 => Ok(ColorMode::Indexed8),
        2 => Ok(ColorMode::Rgba32),
        _ => Err(IoError::InvalidFormat {
            context: "color_mode",
        }),
    }
}

const fn encode_layer_kind(kind: LayerKind) -> u8 {
    match kind {
        LayerKind::Image => 0,
        LayerKind::Group => 1,
    }
}

const fn decode_layer_kind(raw: u8) -> Result<LayerKind, IoError> {
    match raw {
        0 => Ok(LayerKind::Image),
        1 => Ok(LayerKind::Group),
        _ => Err(IoError::InvalidFormat {
            context: "layer_kind",
        }),
    }
}

const fn encode_blend_mode(mode: BlendMode) -> u8 {
    match mode {
        BlendMode::Normal => 0,
        BlendMode::Multiply => 1,
        BlendMode::Screen => 2,
        BlendMode::Overlay => 3,
        BlendMode::Add => 4,
        BlendMode::Subtract => 5,
    }
}

const fn decode_blend_mode(raw: u8) -> Result<BlendMode, IoError> {
    match raw {
        0 => Ok(BlendMode::Normal),
        1 => Ok(BlendMode::Multiply),
        2 => Ok(BlendMode::Screen),
        3 => Ok(BlendMode::Overlay),
        4 => Ok(BlendMode::Add),
        5 => Ok(BlendMode::Subtract),
        _ => Err(IoError::InvalidFormat {
            context: "blend_mode",
        }),
    }
}

const fn encode_tag_direction(dir: TagDirection) -> u8 {
    match dir {
        TagDirection::Forward => 0,
        TagDirection::Reverse => 1,
        TagDirection::PingPong => 2,
    }
}

const fn decode_tag_direction(raw: u8) -> Result<TagDirection, IoError> {
    match raw {
        0 => Ok(TagDirection::Forward),
        1 => Ok(TagDirection::Reverse),
        2 => Ok(TagDirection::PingPong),
        _ => Err(IoError::InvalidFormat {
            context: "tag_direction",
        }),
    }
}

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pub(crate) pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub(crate) const fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub(crate) fn read_bytes(
        &mut self,
        len: usize,
        context: &'static str,
    ) -> Result<&'a [u8], IoError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(IoError::Truncated { context })?;
        if end > self.data.len() {
            return Err(IoError::Truncated { context });
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn read_u8(&mut self, context: &'static str) -> Result<u8, IoError> {
        Ok(self.read_bytes(1, context)?[0])
    }

    pub(crate) fn read_u16(&mut self, context: &'static str) -> Result<u16, IoError> {
        let b = self.read_bytes(2, context)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub(crate) fn read_i16(&mut self, context: &'static str) -> Result<i16, IoError> {
        let b = self.read_bytes(2, context)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    pub(crate) fn read_u32(&mut self, context: &'static str) -> Result<u32, IoError> {
        let b = self.read_bytes(4, context)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn read_i32(&mut self, context: &'static str) -> Result<i32, IoError> {
        let b = self.read_bytes(4, context)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}
