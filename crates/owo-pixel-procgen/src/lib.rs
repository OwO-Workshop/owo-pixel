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

use owo_pixel_core::CanvasSize;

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
