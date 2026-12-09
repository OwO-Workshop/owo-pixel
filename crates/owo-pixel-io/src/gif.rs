//! Pure-Rust palette-exact animated GIF89a exporter.

use std::collections::BTreeMap;
use std::path::Path;

use owo_pixel_core::{Document, Rgba8};

use crate::png::{MAX_EXPORT_PIXELS, try_map_frames_to_doc_palette};
use crate::{IoError, write_atomic};

/// GIF89a file header magic.
pub const GIF89A_HEADER: &[u8; 6] = b"GIF89a";

/// Loop behavior for animated GIF89a exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GifLoopCount {
    /// Loop forever (`NETSCAPE2.0` repeat count = `0`).
    #[default]
    Infinite,
    /// Play once and stop (omits `NETSCAPE2.0` application extension).
    Once,
    /// Repeat `n` additional times after the first playthrough (`NETSCAPE2.0` repeat count = `n`).
    Finite(u16),
}

/// Options controlling animated GIF89a export.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GifExportOptions {
    /// Optional animation tag name; when `Some`, exports the tag's playback sequence
    /// (`Forward`, `Reverse`, or `PingPong`). When `None`, exports all frames in order.
    pub tag_name: Option<String>,
    /// Animation loop count written to the `NETSCAPE2.0` application extension.
    pub loop_count: GifLoopCount,
}

/// Convert a frame duration in milliseconds to GIF89a centiseconds (`1/100 s`) using pure integer
/// arithmetic (rounded to nearest centisecond; non-zero durations clamp to `[1, u16::MAX]`).
pub const fn duration_ms_to_centiseconds(duration_ms: u32) -> u16 {
    if duration_ms == 0 {
        return 0;
    }
    let rounded = ((duration_ms as u64) + 5) / 10;
    if rounded == 0 {
        1
    } else if rounded > (u16::MAX as u64) {
        u16::MAX
    } else {
        rounded as u16
    }
}

/// Encode `doc` into a deterministic, palette-exact GIF89a byte stream.
pub fn encode_gif(doc: &Document, options: &GifExportOptions) -> Result<Vec<u8>, IoError> {
    let width = doc.size().width();
    let height = doc.size().height();

    let frame_indices: Vec<usize> = match &options.tag_name {
        Some(tag_name) => {
            let tag = doc
                .tag(tag_name)
                .ok_or(owo_pixel_core::CoreError::TagNotFound)?;
            tag.frame_sequence()
        }
        None => (0..doc.frames().len()).collect(),
    };

    if frame_indices.is_empty() {
        return Err(IoError::ExportValidation {
            reason: "gif_no_frames",
        });
    }

    // Fail-closed pre-allocation budget across all exported frames before compositing.
    let frame_pixels =
        usize::from(width)
            .checked_mul(usize::from(height))
            .ok_or(IoError::LimitExceeded {
                kind: "gif_total_pixels",
                limit: MAX_EXPORT_PIXELS,
                requested: usize::MAX,
            })?;
    let total_pixels =
        frame_pixels
            .checked_mul(frame_indices.len())
            .ok_or(IoError::LimitExceeded {
                kind: "gif_total_pixels",
                limit: MAX_EXPORT_PIXELS,
                requested: usize::MAX,
            })?;
    if total_pixels > MAX_EXPORT_PIXELS {
        return Err(IoError::LimitExceeded {
            kind: "gif_total_pixels",
            limit: MAX_EXPORT_PIXELS,
            requested: total_pixels,
        });
    }

    let mut composited = Vec::with_capacity(frame_indices.len());
    let mut delays_cs = Vec::with_capacity(frame_indices.len());
    for &idx in &frame_indices {
        let frame = doc.frames().get(idx).ok_or(IoError::ExportValidation {
            reason: "gif_frame_index_out_of_bounds",
        })?;
        composited.push(doc.composite_frame(idx)?);
        delays_cs.push(duration_ms_to_centiseconds(frame.duration_ms));
    }

    let ExactGifData {
        gct: gct_rgb,
        transparent_index,
        frames: frames_indexed,
    } = build_exact_gif_palette_and_frames(doc, &composited)?;

    // Global Color Table size must be a power of 2 in 2..=256.
    let color_count = gct_rgb.len().max(2);
    let gct_bits: u8 = if color_count <= 2 {
        1
    } else {
        let pow = color_count.next_power_of_two();
        pow.trailing_zeros() as u8
    };
    let gct_entries = 1usize << gct_bits;
    let min_code_size = gct_bits.max(2);

    let mut out = Vec::with_capacity(128 + gct_entries * 3 + frame_indices.len() * 64);

    // Header
    out.extend_from_slice(GIF89A_HEADER);

    // Logical Screen Descriptor
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    // GCT flag = 1, Color Resolution = 7 (8 bits/channel), Sort = 0, Size of GCT = gct_bits - 1.
    let packed_lsd = 0x80 | (7 << 4) | (gct_bits - 1);
    out.push(packed_lsd);
    out.push(transparent_index.unwrap_or(0)); // Background Color Index
    out.push(0); // Pixel Aspect Ratio

    // Global Color Table (padded with [0, 0, 0] to 2^gct_bits entries)
    for i in 0..gct_entries {
        if let Some(&rgb) = gct_rgb.get(i) {
            out.extend_from_slice(&rgb);
        } else {
            out.extend_from_slice(&[0, 0, 0]);
        }
    }

    // Optional NETSCAPE2.0 Application Extension for looping.
    // Note: GIF89a treats repeat count 0 as infinite, so `Finite(0)` omits the extension (play once).
    match options.loop_count {
        GifLoopCount::Once | GifLoopCount::Finite(0) => {}
        GifLoopCount::Infinite => write_netscape_loop_ext(&mut out, 0),
        GifLoopCount::Finite(n) => write_netscape_loop_ext(&mut out, n),
    }

    let mut lzw = LzwEncoder::new();
    for (frame_pixels, &delay_cs) in frames_indexed.iter().zip(delays_cs.iter()) {
        // Graphic Control Extension (8 bytes)
        let disposal: u8 = if transparent_index.is_some() { 2 } else { 1 };
        let trans_flag: u8 = u8::from(transparent_index.is_some());
        let gce_packed = (disposal << 2) | trans_flag;
        out.extend_from_slice(&[0x21, 0xF9, 0x04, gce_packed]);
        out.extend_from_slice(&delay_cs.to_le_bytes());
        out.push(transparent_index.unwrap_or(0));
        out.push(0x00);

        // Image Descriptor (10 bytes)
        out.push(0x2C);
        out.extend_from_slice(&0u16.to_le_bytes()); // left
        out.extend_from_slice(&0u16.to_le_bytes()); // top
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.push(0x00); // no local color table, not interlaced

        // Image Data: LZW minimum code size + sub-blocks + block terminator
        out.push(min_code_size);
        let compressed = lzw.encode(frame_pixels, min_code_size);
        for chunk in compressed.chunks(255) {
            out.push(chunk.len() as u8);
            out.extend_from_slice(chunk);
        }
        out.push(0x00);
    }

    // GIF Trailer
    out.push(0x3B);
    Ok(out)
}

/// Atomically export an animated GIF89a to `path`, honoring optional `confined_root`.
pub fn export_gif_atomic(
    path: &Path,
    doc: &Document,
    options: &GifExportOptions,
    confined_root: Option<&Path>,
) -> Result<(), IoError> {
    let bytes = encode_gif(doc, options)?;
    write_atomic(path, &bytes, confined_root)
}

fn write_netscape_loop_ext(out: &mut Vec<u8>, repeat_count: u16) {
    out.extend_from_slice(&[0x21, 0xFF, 0x0B]);
    out.extend_from_slice(b"NETSCAPE2.0");
    out.extend_from_slice(&[0x03, 0x01]);
    out.extend_from_slice(&repeat_count.to_le_bytes());
    out.push(0x00);
}

struct ExactGifData {
    gct: Vec<[u8; 3]>,
    transparent_index: Option<u8>,
    frames: Vec<Vec<u8>>,
}

fn build_exact_gif_palette_and_frames(
    doc: &Document,
    composited: &[owo_pixel_core::Rgba32Buffer],
) -> Result<ExactGifData, IoError> {
    // GIF89a supports 1-bit transparency only; reject semi-transparent pixels fail-closed.
    for buf in composited {
        for &px in buf.as_bytes().as_chunks::<4>().0 {
            if px[3] != 0 && px[3] != 255 {
                return Err(IoError::ExportValidation {
                    reason: "gif_forbids_semi_transparent_pixels",
                });
            }
        }
    }

    // Fast path: preserve exact palette order and transparent index for indexed documents
    // when all composited frames match the document palette.
    if let Some((_, transparent_slot, all_frames)) = try_map_frames_to_doc_palette(doc, composited)
    {
        let palette = doc.palette();
        let mut max_idx = palette.entries().len().saturating_sub(1);
        if let Some(tidx) = palette.transparent_index() {
            max_idx = max_idx.max(usize::from(tidx));
        }
        for frame in &all_frames {
            for &idx in frame {
                max_idx = max_idx.max(usize::from(idx));
            }
        }
        let count = (max_idx + 1).clamp(2, 256);
        let mut gct = Vec::with_capacity(count);
        for i in 0..count {
            let c = palette.resolve(i as u8);
            gct.push([c.r, c.g, c.b]);
        }
        let trans = transparent_slot.or_else(|| {
            let bound = palette.entries().len().min(count);
            (0..bound).find_map(|i| {
                if palette.is_transparent_index(i as u8) {
                    Some(i as u8)
                } else {
                    None
                }
            })
        });
        return Ok(ExactGifData {
            gct,
            transparent_index: trans,
            frames: all_frames,
        });
    }

    // General palette-exact path for RGBA32 or blended frames: collect unique colors deterministically.
    let mut has_transparent = false;
    for buf in composited {
        for &px in buf.as_bytes().as_chunks::<4>().0 {
            if px[3] == 0 {
                has_transparent = true;
                break;
            }
        }
        if has_transparent {
            break;
        }
    }

    let mut gct: Vec<[u8; 3]> = Vec::new();
    let mut color_to_idx: BTreeMap<[u8; 3], u8> = BTreeMap::new();
    let transparent_index = if has_transparent {
        gct.push([0, 0, 0]);
        Some(0u8)
    } else {
        None
    };

    let mut all_frames = Vec::with_capacity(composited.len());
    for buf in composited {
        let raw = buf.as_bytes();
        let mut frame_indices = Vec::with_capacity(raw.len() / 4);
        for &px in raw.as_chunks::<4>().0 {
            let rgba = Rgba8::from_bytes(px);
            if rgba.a == 0 {
                frame_indices.push(0u8);
            } else {
                let rgb = [rgba.r, rgba.g, rgba.b];
                if let Some(&idx) = color_to_idx.get(&rgb) {
                    frame_indices.push(idx);
                } else {
                    if gct.len() >= 256 {
                        return Err(IoError::ExportValidation {
                            reason: "gif_palette_exceeds_256_colors",
                        });
                    }
                    let idx = gct.len() as u8;
                    gct.push(rgb);
                    color_to_idx.insert(rgb, idx);
                    frame_indices.push(idx);
                }
            }
        }
        all_frames.push(frame_indices);
    }

    if gct.is_empty() {
        gct.push([0, 0, 0]);
    }
    Ok(ExactGifData {
        gct,
        transparent_index,
        frames: all_frames,
    })
}

/// Fast, deterministic O(1) open-addressed GIF LZW encoder with generation-stamped resets.
struct LzwEncoder {
    /// Table slots: `(generation, key = (prefix << 8) | pixel, code)`.
    table: Vec<(u32, u32, u16)>,
    generation: u32,
}

impl LzwEncoder {
    const TABLE_SIZE: usize = 8192; // power of 2, > 2x max 4096 entries
    const TABLE_MASK: usize = Self::TABLE_SIZE - 1;

    fn new() -> Self {
        Self {
            table: vec![(0, 0, 0); Self::TABLE_SIZE],
            generation: 0,
        }
    }

    fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.table.fill((0, 0, 0));
            self.generation = 1;
        }
    }

    fn hash(key: u32) -> usize {
        ((key.wrapping_mul(2_654_435_761)) >> 19) as usize & Self::TABLE_MASK
    }

    fn lookup(&self, prefix: u16, pixel: u8) -> Option<u16> {
        let key = (u32::from(prefix) << 8) | u32::from(pixel);
        let mut slot = Self::hash(key);
        loop {
            let (entry_gen, stored_key, code) = self.table[slot];
            if entry_gen != self.generation {
                return None;
            }
            if stored_key == key {
                return Some(code);
            }
            slot = (slot + 1) & Self::TABLE_MASK;
        }
    }

    fn insert(&mut self, prefix: u16, pixel: u8, code: u16) {
        let key = (u32::from(prefix) << 8) | u32::from(pixel);
        let mut slot = Self::hash(key);
        loop {
            let (entry_gen, stored_key, _) = self.table[slot];
            if entry_gen != self.generation || stored_key == key {
                self.table[slot] = (self.generation, key, code);
                return;
            }
            slot = (slot + 1) & Self::TABLE_MASK;
        }
    }

    fn encode(&mut self, pixels: &[u8], min_code_size: u8) -> Vec<u8> {
        let clear_code: u16 = 1u16 << min_code_size;
        let eoi_code: u16 = clear_code + 1;

        let mut packer = BitPacker::new();
        let mut code_size = min_code_size + 1;
        let mut next_code = eoi_code + 1;

        self.reset();
        packer.write_bits(clear_code, code_size);

        let Some((&first, rest)) = pixels.split_first() else {
            packer.write_bits(eoi_code, code_size);
            return packer.finish();
        };

        let mut prefix = u16::from(first);
        for &pixel in rest {
            if let Some(code) = self.lookup(prefix, pixel) {
                prefix = code;
            } else {
                packer.write_bits(prefix, code_size);
                if next_code < 4096 {
                    self.insert(prefix, pixel, next_code);
                    if next_code == (1u16 << code_size) && code_size < 12 {
                        code_size += 1;
                    }
                    next_code += 1;
                } else {
                    packer.write_bits(clear_code, code_size);
                    self.reset();
                    code_size = min_code_size + 1;
                    next_code = eoi_code + 1;
                }
                prefix = u16::from(pixel);
            }
        }

        packer.write_bits(prefix, code_size);
        packer.write_bits(eoi_code, code_size);
        packer.finish()
    }
}

struct BitPacker {
    bytes: Vec<u8>,
    acc: u32,
    bit_count: u8,
}

impl BitPacker {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            acc: 0,
            bit_count: 0,
        }
    }

    fn write_bits(&mut self, value: u16, width: u8) {
        self.acc |= u32::from(value) << self.bit_count;
        self.bit_count += width;
        while self.bit_count >= 8 {
            self.bytes.push((self.acc & 0xFF) as u8);
            self.acc >>= 8;
            self.bit_count -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bit_count > 0 {
            self.bytes.push((self.acc & 0xFF) as u8);
        }
        self.bytes
    }
}
