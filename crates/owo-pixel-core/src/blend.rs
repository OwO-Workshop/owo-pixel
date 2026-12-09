use crate::Rgba8;

/// Integer-exact layer and group compositing blend modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Add,
    Subtract,
}

/// Exact rounded division by 255 for `x` in `0..=65025` (`u8 * u8`), clamped above `65025`.
#[inline]
pub(crate) const fn div255(x: u32) -> u8 {
    if x >= 65025 {
        return 255;
    }
    ((x + 127) / 255) as u8
}

/// Blend a single color channel (`0..=255`) using pure integer math.
#[inline]
pub const fn blend_channel(mode: BlendMode, dst: u8, src: u8) -> u8 {
    let d = dst as u32;
    let s = src as u32;
    match mode {
        BlendMode::Normal => src,
        BlendMode::Multiply => div255(d * s),
        BlendMode::Screen => 255 - div255((255 - d) * (255 - s)),
        BlendMode::Overlay => {
            if d < 128 {
                div255(2 * d * s)
            } else {
                255 - div255(2 * (255 - d) * (255 - s))
            }
        }
        BlendMode::Add => dst.saturating_add(src),
        BlendMode::Subtract => dst.saturating_sub(src),
    }
}

/// Composite `src` over `dst` with `opacity` (`0..=255`) and `mode` in straight-alpha RGBA8.
///
/// Uses exact `u32` Porter-Duff source-over with separable blend modes (zero floating-point math).
#[inline]
pub const fn blend_pixel(mode: BlendMode, dst: Rgba8, src: Rgba8, opacity: u8) -> Rgba8 {
    if src.a == 0 || opacity == 0 {
        return dst;
    }

    let sa = if opacity == 255 {
        src.a as u32
    } else {
        div255((src.a as u32) * (opacity as u32)) as u32
    };
    if sa == 0 {
        return dst;
    }

    let da = dst.a as u32;
    if da == 0 {
        return Rgba8::new(src.r, src.g, src.b, sa as u8);
    }

    let inv_sa = 255 - sa;
    let out_a_255 = sa * 255 + da * inv_sa;
    let out_a = div255(out_a_255);
    if out_a == 0 {
        return Rgba8::TRANSPARENT;
    }

    let r = composite_channel(mode, dst.r, src.r, da, sa, inv_sa, out_a_255);
    let g = composite_channel(mode, dst.g, src.g, da, sa, inv_sa, out_a_255);
    let b = composite_channel(mode, dst.b, src.b, da, sa, inv_sa, out_a_255);

    Rgba8::new(r, g, b, out_a)
}

#[inline]
const fn composite_channel(
    mode: BlendMode,
    dst_c: u8,
    src_c: u8,
    da: u32,
    sa: u32,
    inv_sa: u32,
    out_a_255: u32,
) -> u8 {
    let blended = blend_channel(mode, dst_c, src_c) as u32;
    // W3C Compositing: sa * ((1 - da) * Cs + da * B(Cd, Cs)) + da * (1 - sa) * Cd, scaled by 255^2.
    let src_term = sa * ((255 - da) * (src_c as u32) + da * blended);
    let dst_term = da * inv_sa * (dst_c as u32);
    let out = (src_term + dst_term + out_a_255 / 2) / out_a_255;
    if out > 255 { 255 } else { out as u8 }
}

#[cfg(test)]
mod tests {
    use super::div255;

    #[test]
    fn div255_exact_and_clamped() {
        assert_eq!(div255(0), 0);
        assert_eq!(div255(255), 1);
        assert_eq!(div255(255 * 255), 255);
        assert_eq!(div255(u32::MAX), 255);
    }
}
