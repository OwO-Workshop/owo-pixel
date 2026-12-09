//! Pure-integer seeded toroidal procedural texture generator for OwO Pixel (`no_std`).
//!
//! Compiles identically on `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`,
//! and `wasm32-unknown-unknown` with floating-point arithmetic denied at compile time.
#![no_std]
#![deny(clippy::float_arithmetic)]
#![forbid(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    clippy::float_cmp,
    clippy::float_cmp_const
)]

extern crate alloc;

mod dither;
mod fixed;
mod noise;
mod presets;
mod rng;
#[cfg(feature = "sim")]
pub mod sim;

pub use dither::{BayerMatrix, quantize_rgb_to_clut, quantize_rgba_buffer};
pub use fixed::{I16F16, isqrt_u64};
pub use noise::{
    FractalConfig, FractalMode, MAX_OCTAVES, MAX_TOROIDAL_PERIOD, NoiseKind, ToroidalPeriod,
    pixel_to_toroidal, sample_fractal, sample_noise, sample_perlin, sample_simplex2d, sample_value,
    sample_worley,
};
pub use presets::{BiomePreset, GeneratedTexture, generate_preset, generate_preset_with_palette};
pub use rng::{ChaCha8Rng, SplitMix64, hash_lattice_2d, mix64};

use owo_pixel_core::{CanvasSize, ColorMode, CoreError};

/// Fail-closed error type for all `owo-pixel-procgen` operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcgenError {
    Core(CoreError),
    InvalidDimensions { width: u16, height: u16 },
    InvalidPeriod { period_x: u16, period_y: u16 },
    InvalidOctaves(u8),
    EmptyOpaquePalette,
    PaletteBudgetExceeded { max_entries: usize, actual: usize },
    UnsupportedColorMode(ColorMode),
}

impl From<CoreError> for ProcgenError {
    fn from(value: CoreError) -> Self {
        Self::Core(value)
    }
}

/// Wrap a signed lattice coordinate onto `[0, span)` using exact Euclidean modulo.
pub const fn wrap_toroidal(coord: i32, span: u16) -> Option<u16> {
    if span == 0 {
        return None;
    }
    let wrapped = coord.rem_euclid(span as i32);
    Some(wrapped as u16)
}

/// Wrap `(x, y)` seamlessly onto a validated `CanvasSize`.
pub const fn wrap_point(x: i32, y: i32, size: CanvasSize) -> (u16, u16) {
    let wx = x.rem_euclid(size.width() as i32) as u16;
    let wy = y.rem_euclid(size.height() as i32) as u16;
    (wx, wy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toroidal_wrap_handles_negative_and_zero_spans() {
        assert_eq!(wrap_toroidal(0, 0), None);
        assert_eq!(wrap_toroidal(-1, 64), Some(63));
        assert_eq!(wrap_toroidal(64, 64), Some(0));

        let size = CanvasSize::new(64, 128).expect("64x128 is valid");
        assert_eq!(wrap_point(-65, 129, size), (63, 1));
    }
}
