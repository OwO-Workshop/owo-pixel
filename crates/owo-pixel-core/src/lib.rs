//! Zero-float deterministic core for OwO Pixel (`no_std`).
//!
//! Compiles identically on `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`,
//! and `wasm32-unknown-unknown`.
#![no_std]
#![deny(clippy::float_arithmetic)]
#![forbid(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    clippy::float_cmp,
    clippy::float_cmp_const
)]

/// Minimum logical canvas dimension permitted by `schemas/v1/pixel.schema.json`.
pub const MIN_CANVAS_DIM: u16 = 8;
/// Maximum logical canvas dimension permitted by `schemas/v1/pixel.schema.json`.
pub const MAX_CANVAS_DIM: u16 = 2048;

/// Validation error for bounded canvas dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasError {
    /// Width or height is outside `[MIN_CANVAS_DIM, MAX_CANVAS_DIM]`.
    DimensionOutOfBounds { width: u16, height: u16 },
}

/// Validated logical pixel canvas dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanvasSize {
    width: u16,
    height: u16,
}

impl CanvasSize {
    /// Construct a bounded canvas size, rejecting dimensions outside `[8, 2048]`.
    pub const fn new(width: u16, height: u16) -> Result<Self, CanvasError> {
        if width < MIN_CANVAS_DIM
            || width > MAX_CANVAS_DIM
            || height < MIN_CANVAS_DIM
            || height > MAX_CANVAS_DIM
        {
            return Err(CanvasError::DimensionOutOfBounds { width, height });
        }
        Ok(Self { width, height })
    }

    pub const fn width(self) -> u16 {
        self.width
    }

    pub const fn height(self) -> u16 {
        self.height
    }

    /// Total logical pixels (`width * height`) computed in `u32` without overflow.
    pub const fn pixel_count(self) -> u32 {
        (self.width as u32) * (self.height as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_preset_bounds_and_rejects_out_of_range() {
        let buddy = CanvasSize::new(16, 16).expect("16x16 OwO Buddy preset is valid");
        assert_eq!(buddy.pixel_count(), 256);

        let clut = CanvasSize::new(128, 128).expect("128x128 CLUT preset is valid");
        assert_eq!(clut.width(), 128);
        assert_eq!(clut.height(), 128);

        assert_eq!(
            CanvasSize::new(7, 16),
            Err(CanvasError::DimensionOutOfBounds {
                width: 7,
                height: 16
            })
        );
        assert_eq!(
            CanvasSize::new(2049, 16),
            Err(CanvasError::DimensionOutOfBounds {
                width: 2049,
                height: 16
            })
        );
    }
}
