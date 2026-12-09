//! Pure-integer toroidal noise primitives and fractal combinators.
//!
//! Every primitive wraps lattice coordinates with `rem_euclid(period)` so
//! `sample(x, y) == sample(x + k * period_x, y + m * period_y)` holds
//! bit-identically for all integer multiples `(k, m)`.

use crate::rng::{hash_lattice_2d, mix64};
use crate::{I16F16, ProcgenError};

/// Maximum supported octave count for fractal combinators.
pub const MAX_OCTAVES: u8 = 8;

/// Maximum period per axis allowed in a single octave so `period << 16` fits in `i32`.
pub const MAX_TOROIDAL_PERIOD: u16 = 16_384;

/// 16 unit-length 2D gradient vectors in `I16F16` (`cos(k*pi/8), sin(k*pi/8)`).
const GRAD16: [(i32, i32); 16] = [
    (65_536, 0),
    (60_547, 25_080),
    (46_341, 46_341),
    (25_080, 60_547),
    (0, 65_536),
    (-25_080, 60_547),
    (-46_341, 46_341),
    (-60_547, 25_080),
    (-65_536, 0),
    (-60_547, -25_080),
    (-46_341, -46_341),
    (-25_080, -60_547),
    (0, -65_536),
    (25_080, -60_547),
    (46_341, -46_341),
    (60_547, -25_080),
];

/// Validated non-zero toroidal lattice period `(period_x, period_y)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToroidalPeriod {
    period_x: u16,
    period_y: u16,
}

impl ToroidalPeriod {
    /// Construct a validated toroidal period, rejecting `0` or `> MAX_TOROIDAL_PERIOD`.
    pub const fn new(period_x: u16, period_y: u16) -> Result<Self, ProcgenError> {
        if period_x == 0
            || period_y == 0
            || period_x > MAX_TOROIDAL_PERIOD
            || period_y > MAX_TOROIDAL_PERIOD
        {
            return Err(ProcgenError::InvalidPeriod { period_x, period_y });
        }
        Ok(Self { period_x, period_y })
    }

    #[inline]
    pub const fn period_x(self) -> u16 {
        self.period_x
    }

    #[inline]
    pub const fn period_y(self) -> u16 {
        self.period_y
    }
}

/// Pure-integer toroidal noise primitives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseKind {
    Value,
    Perlin,
    Simplex2D,
    WorleyF1,
    WorleyF2,
    WorleyF2MinusF1,
}

/// Multi-octave fractal combinator modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FractalMode {
    Fbm,
    Ridged,
    Turbulence,
}

/// Configuration for multi-octave toroidal fractal evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FractalConfig {
    pub kind: NoiseKind,
    pub mode: FractalMode,
    pub octaves: u8,
    pub gain: I16F16,
    pub base_period: ToroidalPeriod,
}

/// Map pixel coordinate `(px, py)` on a `(width, height)` canvas onto `[0, period)` in `I16F16`.
#[inline]
pub const fn pixel_to_toroidal(
    px: u16,
    py: u16,
    width: u16,
    height: u16,
    period: ToroidalPeriod,
) -> (I16F16, I16F16) {
    let w = if width == 0 { 1 } else { width as i64 };
    let h = if height == 0 { 1 } else { height as i64 };
    let span_x = (period.period_x as i64) << 16;
    let span_y = (period.period_y as i64) << 16;
    let u = ((((px as i64) * (period.period_x as i64)) << 16) / w).rem_euclid(span_x);
    let v = ((((py as i64) * (period.period_y as i64)) << 16) / h).rem_euclid(span_y);
    (I16F16::from_bits(u as i32), I16F16::from_bits(v as i32))
}

#[inline]
const fn wrap_cell(coord: i32, period: u16) -> i32 {
    coord.rem_euclid(period as i32)
}

#[inline]
const fn grad_dot(seed: u64, ix: i32, iy: i32, dx: I16F16, dy: I16F16) -> I16F16 {
    let h = hash_lattice_2d(seed, ix, iy);
    let (gx, gy) = GRAD16[(h & 0x0F) as usize];
    let prod = (gx as i64) * (dx.to_bits() as i64) + (gy as i64) * (dy.to_bits() as i64);
    I16F16::from_bits((prod >> 16) as i32)
}

/// Sample toroidal 2D Value noise in `[0, ONE]`.
pub fn sample_value(seed: u64, x: I16F16, y: I16F16, period: ToroidalPeriod) -> I16F16 {
    let px = period.period_x();
    let py = period.period_y();
    let ix = x.floor_int();
    let iy = y.floor_int();
    let fx = I16F16::fade(x.fract());
    let fy = I16F16::fade(y.fract());

    let x0 = wrap_cell(ix, px);
    let x1 = wrap_cell(ix.wrapping_add(1), px);
    let y0 = wrap_cell(iy, py);
    let y1 = wrap_cell(iy.wrapping_add(1), py);

    let v00 = I16F16::from_bits((hash_lattice_2d(seed, x0, y0) & 0xFFFF) as i32);
    let v10 = I16F16::from_bits((hash_lattice_2d(seed, x1, y0) & 0xFFFF) as i32);
    let v01 = I16F16::from_bits((hash_lattice_2d(seed, x0, y1) & 0xFFFF) as i32);
    let v11 = I16F16::from_bits((hash_lattice_2d(seed, x1, y1) & 0xFFFF) as i32);

    let nx0 = I16F16::lerp(v00, v10, fx);
    let nx1 = I16F16::lerp(v01, v11, fx);
    I16F16::lerp(nx0, nx1, fy).clamp_unit()
}

/// Sample toroidal 2D Perlin gradient noise normalized to `[0, ONE]`.
pub fn sample_perlin(seed: u64, x: I16F16, y: I16F16, period: ToroidalPeriod) -> I16F16 {
    let px = period.period_x();
    let py = period.period_y();
    let ix = x.floor_int();
    let iy = y.floor_int();
    let fx = x.fract();
    let fy = y.fract();
    let u = I16F16::fade(fx);
    let v = I16F16::fade(fy);

    let x0 = wrap_cell(ix, px);
    let x1 = wrap_cell(ix.wrapping_add(1), px);
    let y0 = wrap_cell(iy, py);
    let y1 = wrap_cell(iy.wrapping_add(1), py);

    let fx1 = fx.saturating_sub(I16F16::ONE);
    let fy1 = fy.saturating_sub(I16F16::ONE);

    let d00 = grad_dot(seed, x0, y0, fx, fy);
    let d10 = grad_dot(seed, x1, y0, fx1, fy);
    let d01 = grad_dot(seed, x0, y1, fx, fy1);
    let d11 = grad_dot(seed, x1, y1, fx1, fy1);

    let nx0 = I16F16::lerp(d00, d10, u);
    let nx1 = I16F16::lerp(d01, d11, u);
    let raw = I16F16::lerp(nx0, nx1, v);
    // Theoretical range is [-sqrt(2)/2, +sqrt(2)/2]; scale by ~0.707 -> [0, ONE].
    let scaled = raw.mul(I16F16::from_bits(46_341));
    scaled.saturating_add(I16F16::HALF).clamp_unit()
}

/// Sample toroidal 2D Simplex gradient surflet noise normalized to `[0, ONE]`.
///
/// Subdivides each wrapped unit square along `fx >= fy` into two 2-simplices
/// with radial falloff `max(0, 0.5 - r^2)^4` (which vanishes identically on
/// every opposite simplex edge, guaranteeing C^2 continuity and exact
/// axis-aligned toroidal periodicity).
pub fn sample_simplex2d(seed: u64, x: I16F16, y: I16F16, period: ToroidalPeriod) -> I16F16 {
    let px = period.period_x();
    let py = period.period_y();
    let ix = x.floor_int();
    let iy = y.floor_int();
    let fx = x.fract();
    let fy = y.fract();

    let (mid_dx, mid_dy) = if fx.to_bits() >= fy.to_bits() {
        (1, 0)
    } else {
        (0, 1)
    };

    let corners = [(0, 0), (mid_dx, mid_dy), (1, 1)];
    let mut sum = 0i64;

    for (ox, oy) in corners {
        let dx = fx.saturating_sub(I16F16::from_int(ox));
        let dy = fy.saturating_sub(I16F16::from_int(oy));
        let r2 = dx.mul(dx).saturating_add(dy.mul(dy));
        // Scale t = (0.5 - r^2) by 4 => u = 2 - 4*r^2 in [0, 2] to preserve 16-bit precision in u^4.
        let u =
            I16F16::from_int(2).saturating_sub(I16F16::from_bits(r2.to_bits().saturating_mul(4)));
        if u.to_bits() > 0 {
            let u2 = u.mul(u);
            let u4 = u2.mul(u2);
            let cx = wrap_cell(ix.wrapping_add(ox as i32), px);
            let cy = wrap_cell(iy.wrapping_add(oy as i32), py);
            let dot = grad_dot(seed, cx, cy, dx, dy);
            sum += i64::from(u4.mul(dot).to_bits());
        }
    }

    // Normalize sum into [0, ONE] centered at HALF.
    let norm = (sum * 21_845) >> 16; // ~sum / 3
    I16F16::from_bits((norm as i32).saturating_add(I16F16::HALF.to_bits())).clamp_unit()
}

/// Sample toroidal 2D Worley cellular noise, returning `(F1, F2)` in `[0, ONE]`.
pub fn sample_worley(seed: u64, x: I16F16, y: I16F16, period: ToroidalPeriod) -> (I16F16, I16F16) {
    let px = period.period_x();
    let py = period.period_y();
    let ix = x.floor_int();
    let iy = y.floor_int();
    let fx = x.fract();
    let fy = y.fract();

    let mut d1_sq = i64::MAX;
    let mut d2_sq = i64::MAX;

    for oy in -1..=1i32 {
        for ox in -1..=1i32 {
            let cx = wrap_cell(ix.wrapping_add(ox), px);
            let cy = wrap_cell(iy.wrapping_add(oy), py);
            let h = hash_lattice_2d(seed, cx, cy);
            let jx = (h & 0xFFFF) as i64;
            let jy = ((h >> 16) & 0xFFFF) as i64;

            let dx = ((ox as i64) << 16) + jx - i64::from(fx.to_bits());
            let dy = ((oy as i64) << 16) + jy - i64::from(fy.to_bits());
            let dist_sq = ((dx * dx) >> 16) + ((dy * dy) >> 16);

            if dist_sq < d1_sq {
                d2_sq = d1_sq;
                d1_sq = dist_sq;
            } else if dist_sq < d2_sq {
                d2_sq = dist_sq;
            }
        }
    }

    let f1 = I16F16::from_bits(d1_sq.min(i64::from(i32::MAX)) as i32)
        .sqrt()
        .clamp_unit();
    let f2 = I16F16::from_bits(d2_sq.min(i64::from(i32::MAX)) as i32)
        .sqrt()
        .clamp_unit();
    (f1, f2)
}

/// Sample any `NoiseKind` at toroidal coordinate `(x, y)` in `[0, ONE]`.
pub fn sample_noise(
    kind: NoiseKind,
    seed: u64,
    x: I16F16,
    y: I16F16,
    period: ToroidalPeriod,
) -> I16F16 {
    match kind {
        NoiseKind::Value => sample_value(seed, x, y, period),
        NoiseKind::Perlin => sample_perlin(seed, x, y, period),
        NoiseKind::Simplex2D => sample_simplex2d(seed, x, y, period),
        NoiseKind::WorleyF1 => sample_worley(seed, x, y, period).0,
        NoiseKind::WorleyF2 => sample_worley(seed, x, y, period).1,
        NoiseKind::WorleyF2MinusF1 => {
            let (f1, f2) = sample_worley(seed, x, y, period);
            f2.saturating_sub(f1).clamp_unit()
        }
    }
}

/// Evaluate a multi-octave toroidal fractal (`Fbm`, `Ridged`, or `Turbulence`) in `[0, ONE]`.
///
/// Each octave doubles the integer period (`period << k`), keeping the combined
/// field strictly toroidal on `cfg.base_period`.
pub fn sample_fractal(
    cfg: &FractalConfig,
    seed: u64,
    x: I16F16,
    y: I16F16,
) -> Result<I16F16, ProcgenError> {
    if cfg.octaves == 0 || cfg.octaves > MAX_OCTAVES {
        return Err(ProcgenError::InvalidOctaves(cfg.octaves));
    }

    let mut acc: i64 = 0;
    let mut amp_sum: i64 = 0;
    let mut amp = I16F16::ONE;
    let gain = cfg.gain.clamp(I16F16::ZERO, I16F16::ONE);

    for oct in 0..cfg.octaves {
        let shift = u32::from(oct);
        let Some(px) = cfg
            .base_period
            .period_x()
            .checked_shl(shift)
            .filter(|&p| p <= MAX_TOROIDAL_PERIOD)
        else {
            break;
        };
        let Some(py) = cfg
            .base_period
            .period_y()
            .checked_shl(shift)
            .filter(|&p| p <= MAX_TOROIDAL_PERIOD)
        else {
            break;
        };
        let period = ToroidalPeriod::new(px, py)?;

        // Wrap in i64 before converting back to I16F16 so high octaves never overflow i32.
        let span_x = i64::from(px) << 16;
        let span_y = i64::from(py) << 16;
        let ox = (i64::from(x.to_bits()) << shift).rem_euclid(span_x) as i32;
        let oy = (i64::from(y.to_bits()) << shift).rem_euclid(span_y) as i32;

        let oct_seed = mix64(seed ^ (u64::from(oct).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
        let raw = sample_noise(
            cfg.kind,
            oct_seed,
            I16F16::from_bits(ox),
            I16F16::from_bits(oy),
            period,
        );

        let shaped = match cfg.mode {
            FractalMode::Fbm => raw,
            FractalMode::Turbulence => {
                // |2*raw - 1|
                let centered = raw
                    .to_bits()
                    .saturating_mul(2)
                    .saturating_sub(I16F16::ONE.to_bits());
                I16F16::from_bits(centered.saturating_abs()).clamp_unit()
            }
            FractalMode::Ridged => {
                // (1 - |2*raw - 1|)^2
                let centered = raw
                    .to_bits()
                    .saturating_mul(2)
                    .saturating_sub(I16F16::ONE.to_bits());
                let ridge = I16F16::ONE
                    .saturating_sub(I16F16::from_bits(centered.saturating_abs()))
                    .clamp_unit();
                ridge.mul(ridge)
            }
        };

        acc += (i64::from(shaped.to_bits()) * i64::from(amp.to_bits())) >> 16;
        amp_sum += i64::from(amp.to_bits());
        amp = amp.mul(gain);
        if amp.to_bits() == 0 {
            break;
        }
    }

    if amp_sum == 0 {
        return Ok(I16F16::ZERO);
    }
    let normalized = (acc << 16) / amp_sum;
    Ok(I16F16::from_bits(normalized as i32).clamp_unit())
}
