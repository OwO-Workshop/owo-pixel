//! Pure-integer signed `16.16` fixed-point arithmetic (`I16F16`).
//!
//! All operations saturate rather than panic on overflow and never use
//! floating-point instructions.

use core::ops::{Add, Mul, Neg, Sub};

/// Signed `16.16` fixed-point number (`1.0 == 65_536`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct I16F16(pub i32);

impl I16F16 {
    pub const FRAC_BITS: u32 = 16;
    pub const ZERO: Self = Self(0);
    pub const ONE: Self = Self(1 << 16);
    pub const HALF: Self = Self(1 << 15);
    pub const MIN: Self = Self(i32::MIN);
    pub const MAX: Self = Self(i32::MAX);

    /// Construct from raw `16.16` bit representation.
    #[inline]
    pub const fn from_bits(bits: i32) -> Self {
        Self(bits)
    }

    /// Return the underlying signed `16.16` integer bits.
    #[inline]
    pub const fn to_bits(self) -> i32 {
        self.0
    }

    /// Construct an exact integer value in `I16F16`.
    #[inline]
    pub const fn from_int(value: i16) -> Self {
        Self((value as i32) << 16)
    }

    /// Construct from an exact integer ratio `num / den`, returning `None` if `den == 0`.
    #[inline]
    pub const fn from_ratio(num: i64, den: i64) -> Option<Self> {
        if den == 0 {
            return None;
        }
        let scaled = (num.saturating_mul(1 << 16)) / den;
        Some(Self(clamp_i64_to_i32(scaled)))
    }

    /// Floor to the greatest integer `<= self`.
    #[inline]
    pub const fn floor_int(self) -> i32 {
        self.0 >> 16
    }

    /// Fractional part in `[0, ONE)`.
    #[inline]
    pub const fn fract(self) -> Self {
        Self(self.0 & 0xFFFF)
    }

    /// Saturating addition.
    #[inline]
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }

    /// Saturating subtraction.
    #[inline]
    pub const fn saturating_sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }

    /// Saturating negation.
    #[inline]
    pub const fn saturating_neg(self) -> Self {
        Self(self.0.saturating_neg())
    }

    /// Saturating absolute value.
    #[inline]
    pub const fn abs(self) -> Self {
        Self(self.0.saturating_abs())
    }

    /// Widened saturating fixed-point multiplication `(self * rhs) >> 16`.
    #[inline]
    pub const fn mul(self, rhs: Self) -> Self {
        let prod = (self.0 as i64) * (rhs.0 as i64);
        Self(clamp_i64_to_i32(prod >> 16))
    }

    /// Widened saturating fixed-point division `(self << 16) / rhs`, returning `None` on zero.
    #[inline]
    pub const fn checked_div(self, rhs: Self) -> Option<Self> {
        if rhs.0 == 0 {
            return None;
        }
        let num = (self.0 as i64) << 16;
        let q = num / (rhs.0 as i64);
        Some(Self(clamp_i64_to_i32(q)))
    }

    /// Clamp `self` to `[min, max]`.
    #[inline]
    pub const fn clamp(self, min: Self, max: Self) -> Self {
        if self.0 < min.0 {
            min
        } else if self.0 > max.0 {
            max
        } else {
            self
        }
    }

    /// Clamp `self` to `[0, ONE]`.
    #[inline]
    pub const fn clamp_unit(self) -> Self {
        self.clamp(Self::ZERO, Self::ONE)
    }

    /// Linear interpolation `a + (b - a) * t`.
    #[inline]
    pub const fn lerp(a: Self, b: Self, t: Self) -> Self {
        let diff = (b.0 as i64) - (a.0 as i64);
        let delta = (diff * (t.0 as i64)) >> 16;
        Self(clamp_i64_to_i32((a.0 as i64) + delta))
    }

    /// Perlin quintic fade curve `6t^5 - 15t^4 + 10t^3` on `[0, ONE]`.
    #[inline]
    pub const fn fade(t: Self) -> Self {
        let t = t.clamp_unit();
        let t2 = t.mul(t);
        let t3 = t2.mul(t);
        let six_t_minus_15 = t.mul(Self::from_int(6)).saturating_sub(Self::from_int(15));
        let poly = t.mul(six_t_minus_15).saturating_add(Self::from_int(10));
        t3.mul(poly).clamp_unit()
    }

    /// Exact integer square root for non-negative values (`<= 0` returns `ZERO`).
    #[inline]
    pub const fn sqrt(self) -> Self {
        if self.0 <= 0 {
            return Self::ZERO;
        }
        let scaled = (self.0 as u64) << 16;
        Self(isqrt_u64(scaled) as i32)
    }

    /// Map a unit value in `[0, ONE]` to `0..=255`.
    #[inline]
    pub const fn to_u8_unit(self) -> u8 {
        let clamped = self.clamp_unit().0 as u32;
        ((clamped * 255 + 32_768) >> 16) as u8
    }
}

impl Add for I16F16 {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        self.saturating_add(rhs)
    }
}

impl Sub for I16F16 {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        self.saturating_sub(rhs)
    }
}

impl Mul for I16F16 {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self::mul(self, rhs)
    }
}

impl Neg for I16F16 {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        self.saturating_neg()
    }
}

#[inline]
const fn clamp_i64_to_i32(v: i64) -> i32 {
    if v < i32::MIN as i64 {
        i32::MIN
    } else if v > i32::MAX as i64 {
        i32::MAX
    } else {
        v as i32
    }
}

/// Exact integer square root `floor(sqrt(n))` using restoring bit-by-bit convergence.
#[inline]
pub const fn isqrt_u64(mut n: u64) -> u64 {
    let mut res = 0u64;
    let mut bit = 1u64 << 62;
    while bit > n {
        bit >>= 2;
    }
    while bit != 0 {
        let trial = res + bit;
        if n >= trial {
            n -= trial;
            res = (res >> 1) + bit;
        } else {
            res >>= 1;
        }
        bit >>= 2;
    }
    res
}
