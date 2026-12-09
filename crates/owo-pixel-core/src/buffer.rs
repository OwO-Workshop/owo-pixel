use alloc::vec;
use alloc::vec::Vec;

use crate::{ColorMode, CoreError, MAX_CANVAS_DIM, MAX_PALETTE_INDEXED4, Palette, Rgba8};

/// Pixel value tagged by storage representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelValue {
    /// Palette index (`0..=15` for `Indexed4`, `0..=255` for `Indexed8`).
    Index(u8),
    /// Straight-alpha RGBA8 color for `Rgba32` buffers.
    Rgba(Rgba8),
}

fn checked_pixel_count(width: u16, height: u16) -> Result<usize, CoreError> {
    if width == 0 || height == 0 || width > MAX_CANVAS_DIM || height > MAX_CANVAS_DIM {
        return Err(CoreError::InvalidBufferDimensions { width, height });
    }
    usize::from(width)
        .checked_mul(usize::from(height))
        .ok_or(CoreError::AllocationOverflow)
}

/// 4-bit indexed pixel buffer (packed 2 pixels per byte: low nibble = even index, high nibble = odd).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indexed4Buffer {
    width: u16,
    height: u16,
    data: Vec<u8>,
}

impl Indexed4Buffer {
    pub fn new_filled(width: u16, height: u16, fill_index: u8) -> Result<Self, CoreError> {
        if usize::from(fill_index) >= MAX_PALETTE_INDEXED4 {
            return Err(CoreError::InvalidPaletteIndex {
                index: fill_index,
                max_entries: MAX_PALETTE_INDEXED4,
            });
        }
        let pixels = checked_pixel_count(width, height)?;
        let byte_len = pixels.div_ceil(2);
        let packed_fill = (fill_index & 0x0F) | ((fill_index & 0x0F) << 4);
        let mut data = vec![packed_fill; byte_len];
        if (pixels & 1) == 1 {
            data[byte_len - 1] &= 0x0F;
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub const fn width(&self) -> u16 {
        self.width
    }

    pub const fn height(&self) -> u16 {
        self.height
    }

    pub fn as_packed_bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn get(&self, x: u16, y: u16) -> Result<u8, CoreError> {
        let idx = self.pixel_index(x, y)?;
        let byte = self.data[idx >> 1];
        if (idx & 1) == 0 {
            Ok(byte & 0x0F)
        } else {
            Ok((byte >> 4) & 0x0F)
        }
    }

    pub fn set(&mut self, x: u16, y: u16, index: u8) -> Result<(), CoreError> {
        if usize::from(index) >= MAX_PALETTE_INDEXED4 {
            return Err(CoreError::InvalidPaletteIndex {
                index,
                max_entries: MAX_PALETTE_INDEXED4,
            });
        }
        let idx = self.pixel_index(x, y)?;
        let byte = &mut self.data[idx >> 1];
        if (idx & 1) == 0 {
            *byte = (*byte & 0xF0) | (index & 0x0F);
        } else {
            *byte = (*byte & 0x0F) | ((index & 0x0F) << 4);
        }
        Ok(())
    }

    fn pixel_index(&self, x: u16, y: u16) -> Result<usize, CoreError> {
        if x >= self.width || y >= self.height {
            return Err(CoreError::OutOfBounds {
                x: i32::from(x),
                y: i32::from(y),
            });
        }
        Ok(usize::from(y) * usize::from(self.width) + usize::from(x))
    }
}

/// 8-bit indexed pixel buffer (1 byte per pixel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indexed8Buffer {
    width: u16,
    height: u16,
    data: Vec<u8>,
}

impl Indexed8Buffer {
    pub fn new_filled(width: u16, height: u16, fill_index: u8) -> Result<Self, CoreError> {
        let pixels = checked_pixel_count(width, height)?;
        Ok(Self {
            width,
            height,
            data: vec![fill_index; pixels],
        })
    }

    pub const fn width(&self) -> u16 {
        self.width
    }

    pub const fn height(&self) -> u16 {
        self.height
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn get(&self, x: u16, y: u16) -> Result<u8, CoreError> {
        let idx = self.pixel_index(x, y)?;
        Ok(self.data[idx])
    }

    pub fn set(&mut self, x: u16, y: u16, index: u8) -> Result<(), CoreError> {
        let idx = self.pixel_index(x, y)?;
        self.data[idx] = index;
        Ok(())
    }

    fn pixel_index(&self, x: u16, y: u16) -> Result<usize, CoreError> {
        if x >= self.width || y >= self.height {
            return Err(CoreError::OutOfBounds {
                x: i32::from(x),
                y: i32::from(y),
            });
        }
        Ok(usize::from(y) * usize::from(self.width) + usize::from(x))
    }
}

/// 32-bit straight-alpha RGBA pixel buffer (4 bytes per pixel, row-major).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba32Buffer {
    width: u16,
    height: u16,
    data: Vec<u8>,
}

impl Rgba32Buffer {
    pub fn new_filled(width: u16, height: u16, fill: Rgba8) -> Result<Self, CoreError> {
        let pixels = checked_pixel_count(width, height)?;
        let byte_len = pixels.checked_mul(4).ok_or(CoreError::AllocationOverflow)?;
        let mut data = Vec::with_capacity(byte_len);
        let bytes = fill.to_bytes();
        for _ in 0..pixels {
            data.extend_from_slice(&bytes);
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub fn from_raw(width: u16, height: u16, data: Vec<u8>) -> Result<Self, CoreError> {
        let pixels = checked_pixel_count(width, height)?;
        let expected = pixels.checked_mul(4).ok_or(CoreError::AllocationOverflow)?;
        if data.len() != expected {
            return Err(CoreError::BufferLengthMismatch {
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub const fn width(&self) -> u16 {
        self.width
    }

    pub const fn height(&self) -> u16 {
        self.height
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn get(&self, x: u16, y: u16) -> Result<Rgba8, CoreError> {
        let offset = self.byte_offset(x, y)?;
        Ok(Rgba8::from_bytes([
            self.data[offset],
            self.data[offset + 1],
            self.data[offset + 2],
            self.data[offset + 3],
        ]))
    }

    pub fn set(&mut self, x: u16, y: u16, color: Rgba8) -> Result<(), CoreError> {
        let offset = self.byte_offset(x, y)?;
        let bytes = color.to_bytes();
        self.data[offset..offset + 4].copy_from_slice(&bytes);
        Ok(())
    }

    /// Deterministic BLAKE3 digest of `(width, height, raw RGBA bytes)`.
    pub fn blake3_hash(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.width.to_le_bytes());
        hasher.update(&self.height.to_le_bytes());
        hasher.update(&self.data);
        *hasher.finalize().as_bytes()
    }

    fn byte_offset(&self, x: u16, y: u16) -> Result<usize, CoreError> {
        if x >= self.width || y >= self.height {
            return Err(CoreError::OutOfBounds {
                x: i32::from(x),
                y: i32::from(y),
            });
        }
        Ok((usize::from(y) * usize::from(self.width) + usize::from(x)) * 4)
    }
}

/// Mode-tagged pixel buffer stored inside a cel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PixelBuffer {
    Indexed4(Indexed4Buffer),
    Indexed8(Indexed8Buffer),
    Rgba32(Rgba32Buffer),
}

impl PixelBuffer {
    /// Allocate an empty (fully transparent) buffer for `mode`.
    pub fn new_empty(
        mode: ColorMode,
        width: u16,
        height: u16,
        palette: &Palette,
    ) -> Result<Self, CoreError> {
        match mode {
            ColorMode::Indexed4 => {
                let fill = palette.empty_index(mode)?;
                Ok(Self::Indexed4(Indexed4Buffer::new_filled(
                    width, height, fill,
                )?))
            }
            ColorMode::Indexed8 => {
                let fill = palette.empty_index(mode)?;
                Ok(Self::Indexed8(Indexed8Buffer::new_filled(
                    width, height, fill,
                )?))
            }
            ColorMode::Rgba32 => Ok(Self::Rgba32(Rgba32Buffer::new_filled(
                width,
                height,
                Rgba8::TRANSPARENT,
            )?)),
        }
    }

    pub const fn color_mode(&self) -> ColorMode {
        match self {
            Self::Indexed4(_) => ColorMode::Indexed4,
            Self::Indexed8(_) => ColorMode::Indexed8,
            Self::Rgba32(_) => ColorMode::Rgba32,
        }
    }

    pub const fn width(&self) -> u16 {
        match self {
            Self::Indexed4(b) => b.width(),
            Self::Indexed8(b) => b.width(),
            Self::Rgba32(b) => b.width(),
        }
    }

    pub const fn height(&self) -> u16 {
        match self {
            Self::Indexed4(b) => b.height(),
            Self::Indexed8(b) => b.height(),
            Self::Rgba32(b) => b.height(),
        }
    }

    pub fn get_pixel(&self, x: u16, y: u16) -> Result<PixelValue, CoreError> {
        match self {
            Self::Indexed4(b) => Ok(PixelValue::Index(b.get(x, y)?)),
            Self::Indexed8(b) => Ok(PixelValue::Index(b.get(x, y)?)),
            Self::Rgba32(b) => Ok(PixelValue::Rgba(b.get(x, y)?)),
        }
    }

    pub fn set_pixel(&mut self, x: u16, y: u16, value: PixelValue) -> Result<(), CoreError> {
        match (self, value) {
            (Self::Indexed4(b), PixelValue::Index(idx)) => b.set(x, y, idx),
            (Self::Indexed8(b), PixelValue::Index(idx)) => b.set(x, y, idx),
            (Self::Rgba32(b), PixelValue::Rgba(rgba)) => b.set(x, y, rgba),
            (buf, _) => Err(CoreError::ColorModeMismatch {
                expected: buf.color_mode(),
                actual: match value {
                    PixelValue::Index(_) => ColorMode::Indexed8,
                    PixelValue::Rgba(_) => ColorMode::Rgba32,
                },
            }),
        }
    }

    pub fn resolve_rgba(&self, x: u16, y: u16, palette: &Palette) -> Result<Rgba8, CoreError> {
        match self {
            Self::Indexed4(b) => Ok(palette.resolve(b.get(x, y)?)),
            Self::Indexed8(b) => Ok(palette.resolve(b.get(x, y)?)),
            Self::Rgba32(b) => b.get(x, y),
        }
    }

    pub(crate) fn is_empty_pixel(
        &self,
        x: u16,
        y: u16,
        palette: &Palette,
    ) -> Result<bool, CoreError> {
        match self {
            Self::Indexed4(b) => Ok(palette.is_transparent_index(b.get(x, y)?)),
            Self::Indexed8(b) => Ok(palette.is_transparent_index(b.get(x, y)?)),
            Self::Rgba32(b) => Ok(b.get(x, y)?.is_transparent()),
        }
    }

    /// Compute the minimal bounding box `(min_x, min_y, width, height)` of non-empty pixels.
    pub fn non_empty_bounds(&self, palette: &Palette) -> Option<(u16, u16, u16, u16)> {
        let mut min_x = u16::MAX;
        let mut min_y = u16::MAX;
        let mut max_x = 0u16;
        let mut max_y = 0u16;
        let mut found = false;

        for y in 0..self.height() {
            for x in 0..self.width() {
                if !self.is_empty_pixel(x, y, palette).unwrap_or(true) {
                    found = true;
                    if x < min_x {
                        min_x = x;
                    }
                    if y < min_y {
                        min_y = y;
                    }
                    if x > max_x {
                        max_x = x;
                    }
                    if y > max_y {
                        max_y = y;
                    }
                }
            }
        }

        if found {
            Some((min_x, min_y, max_x - min_x + 1, max_y - min_y + 1))
        } else {
            None
        }
    }

    /// Copy a sub-rectangle `(rx, ry, rw, rh)` into a new tightly-sized `PixelBuffer`.
    pub(crate) fn extract_subrect(
        &self,
        rx: u16,
        ry: u16,
        rw: u16,
        rh: u16,
        palette: &Palette,
    ) -> Result<Self, CoreError> {
        if u32::from(rx) + u32::from(rw) > u32::from(self.width())
            || u32::from(ry) + u32::from(rh) > u32::from(self.height())
        {
            return Err(CoreError::OutOfBounds {
                x: i32::from(rx),
                y: i32::from(ry),
            });
        }
        let mut out = Self::new_empty(self.color_mode(), rw, rh, palette)?;
        for dy in 0..rh {
            for dx in 0..rw {
                let px = self.get_pixel(rx + dx, ry + dy)?;
                out.set_pixel(dx, dy, px)?;
            }
        }
        Ok(out)
    }

    /// Blit `self` into a newly allocated buffer of size `(new_w, new_h)` at offset `(off_x, off_y)`.
    pub(crate) fn blit_into_expanded(
        &self,
        new_w: u16,
        new_h: u16,
        off_x: u16,
        off_y: u16,
        palette: &Palette,
    ) -> Result<Self, CoreError> {
        if u32::from(off_x) + u32::from(self.width()) > u32::from(new_w)
            || u32::from(off_y) + u32::from(self.height()) > u32::from(new_h)
        {
            return Err(CoreError::OutOfBounds {
                x: i32::from(off_x),
                y: i32::from(off_y),
            });
        }
        let mut out = Self::new_empty(self.color_mode(), new_w, new_h, palette)?;
        for y in 0..self.height() {
            for x in 0..self.width() {
                let px = self.get_pixel(x, y)?;
                out.set_pixel(off_x + x, off_y + y, px)?;
            }
        }
        Ok(out)
    }
}
