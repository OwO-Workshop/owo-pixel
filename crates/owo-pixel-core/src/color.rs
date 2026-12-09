use alloc::vec;
use alloc::vec::Vec;

use crate::{CoreError, MAX_PALETTE_INDEXED4, MAX_PALETTE_INDEXED8};

/// Straight-alpha 32-bit RGBA pixel (`[r, g, b, a]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    pub const TRANSPARENT: Self = Self::new(0, 0, 0, 0);
    pub const BLACK: Self = Self::new(0, 0, 0, 255);
    pub const WHITE: Self = Self::new(255, 255, 255, 255);

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn to_bytes(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    pub const fn from_bytes(bytes: [u8; 4]) -> Self {
        Self {
            r: bytes[0],
            g: bytes[1],
            b: bytes[2],
            a: bytes[3],
        }
    }

    pub const fn is_transparent(self) -> bool {
        self.a == 0
    }
}

/// Supported pixel storage color modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// 4-bit indexed CLUT (up to 16 palette entries, packed 2 pixels per byte).
    Indexed4,
    /// 8-bit indexed CLUT (up to 256 palette entries, 1 byte per pixel).
    Indexed8,
    /// 32-bit straight-alpha RGBA (4 bytes per pixel).
    Rgba32,
}

impl ColorMode {
    /// Maximum CLUT palette entries for indexed modes, or `None` for `Rgba32`.
    pub const fn max_palette_entries(self) -> Option<usize> {
        match self {
            Self::Indexed4 => Some(MAX_PALETTE_INDEXED4),
            Self::Indexed8 => Some(MAX_PALETTE_INDEXED8),
            Self::Rgba32 => None,
        }
    }
}

/// Bounded CLUT palette for indexed color modes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    entries: Vec<Rgba8>,
    transparent_index: Option<u8>,
}

impl Palette {
    /// Create a validated palette bounded by `mode`.
    pub fn new(
        mode: ColorMode,
        entries: Vec<Rgba8>,
        transparent_index: Option<u8>,
    ) -> Result<Self, CoreError> {
        let palette = Self {
            entries,
            transparent_index,
        };
        palette.validate_for_mode(mode)?;
        Ok(palette)
    }

    /// Validate that palette length and transparent index satisfy `mode`'s CLUT bounds.
    pub(crate) fn validate_for_mode(&self, mode: ColorMode) -> Result<(), CoreError> {
        if let Some(max_entries) = mode.max_palette_entries() {
            if self.entries.len() > max_entries {
                return Err(CoreError::PaletteSizeExceeded {
                    max_entries,
                    len: self.entries.len(),
                });
            }
            if let Some(idx) = self.transparent_index
                && usize::from(idx) >= max_entries
            {
                return Err(CoreError::InvalidPaletteIndex {
                    index: idx,
                    max_entries,
                });
            }
        }
        Ok(())
    }

    /// Resolve an index that renders fully transparent for sparse cel padding, failing closed if none exists.
    pub(crate) fn empty_index(&self, mode: ColorMode) -> Result<u8, CoreError> {
        if let Some(idx) = self.transparent_index {
            return Ok(idx);
        }
        let max_entries = mode.max_palette_entries().unwrap_or(MAX_PALETTE_INDEXED8);
        for idx in 0..max_entries {
            let idx_u8 = idx as u8;
            if self.is_transparent_index(idx_u8) {
                return Ok(idx_u8);
            }
        }
        Err(CoreError::NoTransparentPaletteIndex)
    }

    /// Default deterministic palette for a given `ColorMode`.
    pub fn default_for_mode(mode: ColorMode) -> Self {
        match mode {
            ColorMode::Indexed4 | ColorMode::Indexed8 => Self {
                entries: vec![Rgba8::TRANSPARENT, Rgba8::WHITE, Rgba8::BLACK],
                transparent_index: Some(0),
            },
            ColorMode::Rgba32 => Self {
                entries: Vec::new(),
                transparent_index: None,
            },
        }
    }

    pub fn entries(&self) -> &[Rgba8] {
        &self.entries
    }

    pub fn transparent_index(&self) -> Option<u8> {
        self.transparent_index
    }

    pub fn set_transparent_index(
        &mut self,
        mode: ColorMode,
        transparent_index: Option<u8>,
    ) -> Result<(), CoreError> {
        if let (Some(max_entries), Some(idx)) = (mode.max_palette_entries(), transparent_index)
            && usize::from(idx) >= max_entries
        {
            return Err(CoreError::InvalidPaletteIndex {
                index: idx,
                max_entries,
            });
        }
        self.transparent_index = transparent_index;
        Ok(())
    }

    /// Set or extend a palette entry within the mode's CLUT limit.
    pub fn set_entry(&mut self, mode: ColorMode, index: u8, color: Rgba8) -> Result<(), CoreError> {
        let max_entries = mode.max_palette_entries().unwrap_or(MAX_PALETTE_INDEXED8);
        let idx = usize::from(index);
        if idx >= max_entries {
            return Err(CoreError::InvalidPaletteIndex { index, max_entries });
        }
        if idx >= self.entries.len() {
            self.entries.resize(idx + 1, Rgba8::TRANSPARENT);
        }
        self.entries[idx] = color;
        Ok(())
    }

    /// Returns `true` if `index` resolves to a fully transparent pixel.
    pub fn is_transparent_index(&self, index: u8) -> bool {
        if self.transparent_index == Some(index) {
            return true;
        }
        self.entries
            .get(usize::from(index))
            .is_none_or(|c| c.is_transparent())
    }

    /// Resolve a palette index to its RGBA8 color.
    pub fn resolve(&self, index: u8) -> Rgba8 {
        if self.transparent_index == Some(index) {
            return Rgba8::TRANSPARENT;
        }
        self.entries
            .get(usize::from(index))
            .copied()
            .unwrap_or(Rgba8::TRANSPARENT)
    }
}
