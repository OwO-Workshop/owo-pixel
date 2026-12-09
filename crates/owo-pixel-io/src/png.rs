//! Deterministic PNG encoder (fixed pure-Rust zlib level 6, stripped timestamps).

use std::collections::BTreeMap;
use std::path::Path;

use owo_pixel_core::{ColorMode, Document, Palette, Rgba8, Rgba32Buffer};

use crate::{IoError, write_atomic};

/// Standard 8-byte PNG signature.
pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// Maximum permitted exported sprite-sheet edge length in pixels.
pub const MAX_EXPORT_SHEET_DIM: u32 = 16_384;
/// Maximum permitted total pixels in an exported PNG or sprite-sheet (`8192 * 8192`).
pub const MAX_EXPORT_PIXELS: usize = 67_108_864;
/// Fixed deterministic zlib compression level for all PNG `IDAT` payloads.
const PNG_ZLIB_LEVEL: u8 = 6;
/// Maximum bytes per `IDAT` chunk (64 KiB) for deterministic chunk framing.
const IDAT_CHUNK_SIZE: usize = 65_536;

/// Packing layout for multi-frame sprite sheets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpriteSheetLayout {
    /// All frames laid out left-to-right in a single row.
    HorizontalStrip,
    /// All frames laid out top-to-bottom in a single column.
    VerticalStrip,
    /// Row-major grid with the given non-zero column count.
    Grid { columns: u32 },
}

/// Rectangle placement of one frame inside a packed sprite sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpriteSheetFrameRect {
    pub frame_index: usize,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub duration_ms: u32,
}

/// Computed dimensions and frame rectangles of a packed sprite sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpriteSheetGeometry {
    pub sheet_width: u32,
    pub sheet_height: u32,
    pub columns: u32,
    pub rows: u32,
    pub frames: Vec<SpriteSheetFrameRect>,
}

/// Compute bounded sprite-sheet geometry for `doc` under `layout`.
pub fn compute_spritesheet_geometry(
    doc: &Document,
    layout: SpriteSheetLayout,
) -> Result<SpriteSheetGeometry, IoError> {
    let frame_count = doc.frames().len();
    if frame_count == 0 {
        return Err(IoError::ExportValidation {
            reason: "document_has_no_frames",
        });
    }
    let frame_count_u32 = u32::try_from(frame_count).map_err(|_| IoError::LimitExceeded {
        kind: "sheet_frames",
        limit: u32::MAX as usize,
        requested: frame_count,
    })?;

    let fw = u32::from(doc.size().width());
    let fh = u32::from(doc.size().height());

    let (columns, rows) = match layout {
        SpriteSheetLayout::HorizontalStrip => (frame_count_u32, 1u32),
        SpriteSheetLayout::VerticalStrip => (1u32, frame_count_u32),
        SpriteSheetLayout::Grid { columns } => {
            if columns == 0 {
                return Err(IoError::ExportValidation {
                    reason: "grid_columns_zero",
                });
            }
            let cols = columns.min(frame_count_u32);
            let rows = frame_count_u32.div_ceil(cols);
            (cols, rows)
        }
    };

    let sheet_width = fw.checked_mul(columns).ok_or(IoError::LimitExceeded {
        kind: "sheet_width",
        limit: MAX_EXPORT_SHEET_DIM as usize,
        requested: usize::MAX,
    })?;
    let sheet_height = fh.checked_mul(rows).ok_or(IoError::LimitExceeded {
        kind: "sheet_height",
        limit: MAX_EXPORT_SHEET_DIM as usize,
        requested: usize::MAX,
    })?;

    validate_export_dimensions(sheet_width, sheet_height)?;

    let mut frames = Vec::with_capacity(frame_count);
    for (idx, frame) in doc.frames().iter().enumerate() {
        let idx_u32 = idx as u32;
        let col = idx_u32 % columns;
        let row = idx_u32 / columns;
        frames.push(SpriteSheetFrameRect {
            frame_index: idx,
            x: col * fw,
            y: row * fh,
            w: fw,
            h: fh,
            duration_ms: frame.duration_ms,
        });
    }

    Ok(SpriteSheetGeometry {
        sheet_width,
        sheet_height,
        columns,
        rows,
        frames,
    })
}

/// Encode raw 32-bit straight-alpha RGBA8 pixels into a deterministic PNG byte stream.
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, IoError> {
    let pixel_count = validate_export_dimensions(width, height)?;
    let expected = pixel_count.checked_mul(4).ok_or(IoError::LimitExceeded {
        kind: "png_rgba_bytes",
        limit: MAX_EXPORT_PIXELS.saturating_mul(4),
        requested: usize::MAX,
    })?;
    if rgba.len() != expected {
        return Err(IoError::ExportValidation {
            reason: "png_rgba_length_mismatch",
        });
    }

    let row_bytes = (width as usize) * 4;
    let mut scanlines = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..(height as usize) {
        scanlines.push(0u8); // Filter type 0 (None) for determinism
        let start = y * row_bytes;
        scanlines.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    encode_png_chunks(width, height, 8, 6, None, None, &scanlines)
}

/// Encode 4-bit or 8-bit indexed pixels + `Palette` into a deterministic PLTE(+tRNS) PNG.
///
/// `indices` contains 1 byte per pixel (`0..16` for `bit_depth == 4`, `0..=255` for `bit_depth == 8`).
pub fn encode_png_indexed(
    width: u32,
    height: u32,
    bit_depth: u8,
    indices: &[u8],
    palette: &Palette,
) -> Result<Vec<u8>, IoError> {
    let pixel_count = validate_export_dimensions(width, height)?;
    if bit_depth != 4 && bit_depth != 8 {
        return Err(IoError::ExportValidation {
            reason: "png_unsupported_indexed_bit_depth",
        });
    }
    if indices.len() != pixel_count {
        return Err(IoError::ExportValidation {
            reason: "png_indexed_length_mismatch",
        });
    }

    let max_entries: usize = if bit_depth == 4 { 16 } else { 256 };
    let entries = palette.entries();
    if entries.is_empty() || entries.len() > max_entries {
        return Err(IoError::ExportValidation {
            reason: "png_palette_size_invalid",
        });
    }

    // Validate all indices fit within the bit depth and compute effective PLTE length.
    let mut max_used_idx = entries.len().saturating_sub(1);
    if let Some(tidx) = palette.transparent_index() {
        let tidx_usize = usize::from(tidx);
        if tidx_usize >= max_entries {
            return Err(IoError::ExportValidation {
                reason: "png_transparent_index_out_of_range",
            });
        }
        max_used_idx = max_used_idx.max(tidx_usize);
    }
    for &idx in indices {
        let idx_usize = usize::from(idx);
        if idx_usize >= max_entries {
            return Err(IoError::ExportValidation {
                reason: "png_pixel_index_out_of_range",
            });
        }
        max_used_idx = max_used_idx.max(idx_usize);
    }
    let plte_count = (max_used_idx + 1).min(max_entries);

    let mut plte = Vec::with_capacity(plte_count * 3);
    let mut alphas = Vec::with_capacity(plte_count);
    for i in 0..plte_count {
        let resolved = palette.resolve(i as u8);
        plte.push(resolved.r);
        plte.push(resolved.g);
        plte.push(resolved.b);
        alphas.push(resolved.a);
    }

    // Trim trailing 255 alpha entries per PNG tRNS spec; omit chunk if all entries are opaque.
    while alphas.last() == Some(&255) {
        alphas.pop();
    }
    let trns_opt = if alphas.is_empty() {
        None
    } else {
        Some(alphas.as_slice())
    };

    let w = width as usize;
    let h = height as usize;
    let scanlines = if bit_depth == 8 {
        let mut buf = Vec::with_capacity((w + 1) * h);
        for y in 0..h {
            buf.push(0u8);
            let start = y * w;
            buf.extend_from_slice(&indices[start..start + w]);
        }
        buf
    } else {
        // 4-bit PNG packs 2 pixels per byte: high nibble = even x, low nibble = odd x.
        let packed_row = w.div_ceil(2);
        let mut buf = Vec::with_capacity((packed_row + 1) * h);
        for y in 0..h {
            buf.push(0u8);
            let row_start = y * w;
            let mut x = 0usize;
            while x < w {
                let hi = indices[row_start + x] & 0x0F;
                let lo = if x + 1 < w {
                    indices[row_start + x + 1] & 0x0F
                } else {
                    0
                };
                buf.push((hi << 4) | lo);
                x += 2;
            }
        }
        buf
    };

    encode_png_chunks(
        width,
        height,
        bit_depth,
        3,
        Some(&plte),
        trns_opt,
        &scanlines,
    )
}

/// Encode a single composited frame of `doc` into a deterministic PNG.
///
/// Emits 4-bit or 8-bit indexed PLTE PNG when `doc` is indexed and every composited pixel matches
/// the document palette; otherwise emits 32-bit RGBA8 PNG.
pub fn encode_frame_png(doc: &Document, frame_index: usize) -> Result<Vec<u8>, IoError> {
    let width = u32::from(doc.size().width());
    let height = u32::from(doc.size().height());
    let rgba = doc.composite_frame(frame_index)?;

    if let Some((bit_depth, indices)) = try_map_rgba_to_doc_palette(doc, &rgba) {
        encode_png_indexed(width, height, bit_depth, &indices, doc.palette())
    } else {
        encode_png_rgba(width, height, rgba.as_bytes())
    }
}

/// Pack all frames of `doc` into a deterministic sprite-sheet PNG and return its geometry.
pub fn encode_spritesheet_png(
    doc: &Document,
    layout: SpriteSheetLayout,
) -> Result<(Vec<u8>, SpriteSheetGeometry), IoError> {
    let geom = compute_spritesheet_geometry(doc, layout)?;
    let sw = geom.sheet_width as usize;
    let sh = geom.sheet_height as usize;

    let mut frames_rgba = Vec::with_capacity(geom.frames.len());
    for rect in &geom.frames {
        frames_rgba.push(doc.composite_frame(rect.frame_index)?);
    }

    // Attempt palette-indexed packing if document is Indexed4/Indexed8 and all frames are palette-exact.
    let has_empty_grid_cells = (geom.columns as usize) * (geom.rows as usize) > geom.frames.len();
    if let Some((bit_depth, transparent_slot, all_indexed)) =
        try_map_frames_to_doc_palette(doc, &frames_rgba)
        && (!has_empty_grid_cells || transparent_slot.is_some())
    {
        let fill = transparent_slot.unwrap_or(0);
        let mut sheet = vec![fill; sw * sh];
        for (rect, frame_indices) in geom.frames.iter().zip(all_indexed.iter()) {
            let fw = rect.w as usize;
            let fh = rect.h as usize;
            let ox = rect.x as usize;
            let oy = rect.y as usize;
            for y in 0..fh {
                let src = y * fw;
                let dst = (oy + y) * sw + ox;
                sheet[dst..dst + fw].copy_from_slice(&frame_indices[src..src + fw]);
            }
        }
        let bytes = encode_png_indexed(
            geom.sheet_width,
            geom.sheet_height,
            bit_depth,
            &sheet,
            doc.palette(),
        )?;
        return Ok((bytes, geom));
    }

    let mut sheet_rgba = vec![0u8; sw * sh * 4];
    for (rect, frame_buf) in geom.frames.iter().zip(frames_rgba.iter()) {
        let fw = rect.w as usize;
        let fh = rect.h as usize;
        let ox = rect.x as usize;
        let oy = rect.y as usize;
        let src_bytes = frame_buf.as_bytes();
        for y in 0..fh {
            let src = y * fw * 4;
            let dst = ((oy + y) * sw + ox) * 4;
            sheet_rgba[dst..dst + fw * 4].copy_from_slice(&src_bytes[src..src + fw * 4]);
        }
    }

    let bytes = encode_png_rgba(geom.sheet_width, geom.sheet_height, &sheet_rgba)?;
    Ok((bytes, geom))
}

/// Atomically export a single frame PNG to `path`, honoring optional `confined_root`.
pub fn export_png_atomic(
    path: &Path,
    doc: &Document,
    frame_index: usize,
    confined_root: Option<&Path>,
) -> Result<(), IoError> {
    let bytes = encode_frame_png(doc, frame_index)?;
    write_atomic(path, &bytes, confined_root)
}

/// Atomically export a packed sprite-sheet PNG to `path`, honoring optional `confined_root`.
pub fn export_spritesheet_png_atomic(
    path: &Path,
    doc: &Document,
    layout: SpriteSheetLayout,
    confined_root: Option<&Path>,
) -> Result<SpriteSheetGeometry, IoError> {
    let (bytes, geom) = encode_spritesheet_png(doc, layout)?;
    write_atomic(path, &bytes, confined_root)?;
    Ok(geom)
}

/// Validate export dimensions against `MAX_EXPORT_SHEET_DIM` and `MAX_EXPORT_PIXELS`.
pub(crate) fn validate_export_dimensions(width: u32, height: u32) -> Result<usize, IoError> {
    if width == 0 || height == 0 {
        return Err(IoError::ExportValidation {
            reason: "export_dimensions_zero",
        });
    }
    if width > MAX_EXPORT_SHEET_DIM {
        return Err(IoError::LimitExceeded {
            kind: "export_width",
            limit: MAX_EXPORT_SHEET_DIM as usize,
            requested: width as usize,
        });
    }
    if height > MAX_EXPORT_SHEET_DIM {
        return Err(IoError::LimitExceeded {
            kind: "export_height",
            limit: MAX_EXPORT_SHEET_DIM as usize,
            requested: height as usize,
        });
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or(IoError::LimitExceeded {
            kind: "export_pixels",
            limit: MAX_EXPORT_PIXELS,
            requested: usize::MAX,
        })?;
    if pixels > MAX_EXPORT_PIXELS {
        return Err(IoError::LimitExceeded {
            kind: "export_pixels",
            limit: MAX_EXPORT_PIXELS,
            requested: pixels,
        });
    }
    Ok(pixels)
}

pub(crate) fn indexed_bit_depth(mode: ColorMode) -> Option<u8> {
    match mode {
        ColorMode::Indexed4 => Some(4),
        ColorMode::Indexed8 => Some(8),
        ColorMode::Rgba32 => None,
    }
}

/// Map a single composited `Rgba32Buffer` back to exact palette indices when `doc` is indexed and
/// every pixel resolves cleanly to an entry in `doc.palette()`.
pub(crate) fn try_map_rgba_to_doc_palette(
    doc: &Document,
    rgba: &Rgba32Buffer,
) -> Option<(u8, Vec<u8>)> {
    let (bit_depth, _, mut mapped) =
        try_map_frames_to_doc_palette(doc, std::slice::from_ref(rgba))?;
    Some((bit_depth, mapped.pop()?))
}

/// Map multiple composited frames back to exact palette indices using a single palette LUT build.
///
/// Returns `(bit_depth, resolved_transparent_index, per_frame_indices)`.
pub(crate) fn try_map_frames_to_doc_palette(
    doc: &Document,
    frames: &[Rgba32Buffer],
) -> Option<(u8, Option<u8>, Vec<Vec<u8>>)> {
    let bit_depth = indexed_bit_depth(doc.color_mode())?;
    let palette = doc.palette();
    let max_entries = if bit_depth == 4 { 16usize } else { 256usize };
    let entry_count = palette.entries().len().min(max_entries);
    if entry_count == 0 {
        return None;
    }

    let mut lut: BTreeMap<[u8; 4], u8> = BTreeMap::new();
    let mut transparent_slot = palette.transparent_index();
    for i in 0..entry_count {
        let idx = i as u8;
        let color = palette.resolve(idx);
        if color.a == 0 {
            if transparent_slot.is_none() {
                transparent_slot = Some(idx);
            }
            continue;
        }
        lut.entry(color.to_bytes()).or_insert(idx);
    }

    let mut all_indices = Vec::with_capacity(frames.len());
    for rgba in frames {
        let raw = rgba.as_bytes();
        let pixel_count = raw.len() / 4;
        let mut indices = Vec::with_capacity(pixel_count);
        for &px in raw.as_chunks::<4>().0 {
            let rgba_px = Rgba8::from_bytes(px);
            if rgba_px.a == 0 {
                let tidx = transparent_slot?;
                if usize::from(tidx) >= max_entries {
                    return None;
                }
                indices.push(tidx);
            } else {
                let &idx = lut.get(&rgba_px.to_bytes())?;
                indices.push(idx);
            }
        }
        all_indices.push(indices);
    }

    Some((bit_depth, transparent_slot, all_indices))
}

fn encode_png_chunks(
    width: u32,
    height: u32,
    bit_depth: u8,
    color_type: u8,
    plte: Option<&[u8]>,
    trns: Option<&[u8]>,
    scanlines: &[u8],
) -> Result<Vec<u8>, IoError> {
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(scanlines, PNG_ZLIB_LEVEL);

    let mut out = Vec::with_capacity(64 + compressed.len() + plte.map_or(0, <[u8]>::len));
    out.extend_from_slice(&PNG_SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = bit_depth;
    ihdr[9] = color_type;
    ihdr[10] = 0; // compression: deflate
    ihdr[11] = 0; // filter: adaptive
    ihdr[12] = 0; // interlace: none
    write_chunk(&mut out, *b"IHDR", &ihdr)?;

    if let Some(p) = plte {
        write_chunk(&mut out, *b"PLTE", p)?;
    }
    if let Some(t) = trns {
        write_chunk(&mut out, *b"tRNS", t)?;
    }

    for chunk in compressed.chunks(IDAT_CHUNK_SIZE) {
        write_chunk(&mut out, *b"IDAT", chunk)?;
    }

    write_chunk(&mut out, *b"IEND", &[])?;
    Ok(out)
}

fn write_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) -> Result<(), IoError> {
    let len = u32::try_from(data.len()).map_err(|_| IoError::LimitExceeded {
        kind: "png_chunk_bytes",
        limit: u32::MAX as usize,
        requested: data.len(),
    })?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_chunk(&chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
    Ok(())
}

/// Standard IEEE 802.3 CRC-32 used by PNG chunks.
fn crc32_chunk(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
