//! Ordered Bayer dithering (`2x2`, `4x4`, `8x8`) and pure-integer RGB CLUT quantization.

use owo_pixel_core::{
    ColorMode, Indexed4Buffer, Indexed8Buffer, MAX_PALETTE_INDEXED4, MAX_PALETTE_INDEXED8, Palette,
    PixelBuffer, Rgba8, Rgba32Buffer,
};

use crate::ProcgenError;

const BAYER_2X2: [[u8; 2]; 2] = [[0, 2], [3, 1]];

const BAYER_4X4: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

const BAYER_8X8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Ordered dithering threshold matrix selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BayerMatrix {
    None,
    Bayer2x2,
    #[default]
    Bayer4x4,
    Bayer8x8,
}

impl BayerMatrix {
    /// Side length `N` of the `N x N` threshold matrix (`1` for `None`).
    #[inline]
    pub const fn size(self) -> u16 {
        match self {
            Self::None => 1,
            Self::Bayer2x2 => 2,
            Self::Bayer4x4 => 4,
            Self::Bayer8x8 => 8,
        }
    }

    /// Raw Bayer threshold entry in `0..(N*N)` at periodic pixel `(x, y)`.
    #[inline]
    pub const fn threshold(self, x: u16, y: u16) -> u8 {
        match self {
            Self::None => 0,
            Self::Bayer2x2 => BAYER_2X2[(y & 1) as usize][(x & 1) as usize],
            Self::Bayer4x4 => BAYER_4X4[(y & 3) as usize][(x & 3) as usize],
            Self::Bayer8x8 => BAYER_8X8[(y & 7) as usize][(x & 7) as usize],
        }
    }

    /// Signed integer dither offset centered around `0` in `[-strength/2, +strength/2]`.
    #[inline]
    pub const fn signed_offset(self, x: u16, y: u16, strength: i16) -> i16 {
        if strength == 0 {
            return 0;
        }
        let denom = match self {
            Self::None => return 0,
            Self::Bayer2x2 => 4i32,
            Self::Bayer4x4 => 16i32,
            Self::Bayer8x8 => 64i32,
        };
        let t = self.threshold(x, y) as i32;
        // Centered numerator: (2*t + 1 - denom) in [-(denom-1), +(denom-1)].
        let centered = 2 * t + 1 - denom;
        ((centered * (strength as i32)) / (2 * denom)) as i16
    }
}

/// Quantize a single `Rgba8` color to the nearest opaque CLUT index for `mode`.
///
/// Uses exact integer squared RGB Euclidean distance with deterministic lowest-index tie-breaking.
/// Fails closed with `ProcgenError::EmptyOpaquePalette` if no opaque entry exists.
pub fn quantize_rgb_to_clut(
    color: Rgba8,
    palette: &Palette,
    mode: ColorMode,
) -> Result<u8, ProcgenError> {
    let max_entries = match mode {
        ColorMode::Indexed4 => MAX_PALETTE_INDEXED4,
        ColorMode::Indexed8 => MAX_PALETTE_INDEXED8,
        ColorMode::Rgba32 => return Err(ProcgenError::UnsupportedColorMode(mode)),
    };

    let entries = palette.entries();
    if entries.len() > max_entries {
        return Err(ProcgenError::PaletteBudgetExceeded {
            max_entries,
            actual: entries.len(),
        });
    }

    let mut best_idx: Option<u8> = None;
    let mut best_dist = u32::MAX;

    for (idx, &entry) in entries.iter().enumerate() {
        let idx_u8 = idx as u8;
        if palette.is_transparent_index(idx_u8) {
            continue;
        }
        let dr = i32::from(color.r) - i32::from(entry.r);
        let dg = i32::from(color.g) - i32::from(entry.g);
        let db = i32::from(color.b) - i32::from(entry.b);
        let dist = (dr * dr + dg * dg + db * db) as u32;
        if dist < best_dist {
            best_dist = dist;
            best_idx = Some(idx_u8);
            if dist == 0 {
                break;
            }
        }
    }

    best_idx.ok_or(ProcgenError::EmptyOpaquePalette)
}

#[inline]
const fn apply_dither_channel(channel: u8, offset: i16) -> u8 {
    let v = (channel as i16).saturating_add(offset);
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

/// Quantize an `Rgba32Buffer` into a `PixelBuffer` of `mode` using ordered Bayer dithering.
pub fn quantize_rgba_buffer(
    src: &Rgba32Buffer,
    palette: &Palette,
    mode: ColorMode,
    dither: BayerMatrix,
    dither_strength: u8,
) -> Result<PixelBuffer, ProcgenError> {
    let w = src.width();
    let h = src.height();

    match mode {
        ColorMode::Rgba32 => Ok(PixelBuffer::Rgba32(src.clone())),
        ColorMode::Indexed4 => {
            // Validate palette before allocating/looping.
            let _ = quantize_rgb_to_clut(Rgba8::BLACK, palette, mode)?;
            let mut out = Indexed4Buffer::new_filled(w, h, 0)?;
            let strength = i16::from(dither_strength);
            for y in 0..h {
                for x in 0..w {
                    let c = src.get(x, y)?;
                    let off = dither.signed_offset(x, y, strength);
                    let dithered = Rgba8::new(
                        apply_dither_channel(c.r, off),
                        apply_dither_channel(c.g, off),
                        apply_dither_channel(c.b, off),
                        c.a,
                    );
                    let idx = quantize_rgb_to_clut(dithered, palette, mode)?;
                    out.set(x, y, idx)?;
                }
            }
            Ok(PixelBuffer::Indexed4(out))
        }
        ColorMode::Indexed8 => {
            let _ = quantize_rgb_to_clut(Rgba8::BLACK, palette, mode)?;
            let mut out = Indexed8Buffer::new_filled(w, h, 0)?;
            let strength = i16::from(dither_strength);
            for y in 0..h {
                for x in 0..w {
                    let c = src.get(x, y)?;
                    let off = dither.signed_offset(x, y, strength);
                    let dithered = Rgba8::new(
                        apply_dither_channel(c.r, off),
                        apply_dither_channel(c.g, off),
                        apply_dither_channel(c.b, off),
                        c.a,
                    );
                    let idx = quantize_rgb_to_clut(dithered, palette, mode)?;
                    out.set(x, y, idx)?;
                }
            }
            Ok(PixelBuffer::Indexed8(out))
        }
    }
}
