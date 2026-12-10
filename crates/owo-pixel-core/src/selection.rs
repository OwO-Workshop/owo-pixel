//! Deterministic 1-bit selection mask (rect, integer scanline lasso, iterative magic wand)
//! for `owo-pixel-core` (`no_std`, zero floats).

use alloc::vec;
use alloc::vec::Vec;

use crate::{CanvasSize, CoreError, DirtyRect, Document, FrameId, LayerId, PixelValue};

/// Neighbor connectivity for flood fill and magic-wand selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connectivity {
    /// 4-way orthogonal neighbors (`N, S, E, W`).
    Four,
    /// 8-way orthogonal + diagonal neighbors.
    Eight,
}

/// Boolean composition operator for combining two [`SelectionMask`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionOp {
    Replace,
    Add,
    Subtract,
    Intersect,
}

/// Packed 1-bit per-pixel selection marquee bounded to a [`CanvasSize`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionMask {
    size: CanvasSize,
    bits: Vec<u64>,
}

impl SelectionMask {
    /// Create an empty (all unselected) 1-bit mask for `size`.
    pub fn new_empty(size: CanvasSize) -> Self {
        let words = word_count(size);
        Self {
            size,
            bits: vec![0u64; words],
        }
    }

    /// Create a full (all selected) 1-bit mask for `size`.
    pub fn new_full(size: CanvasSize) -> Self {
        let mut mask = Self::new_empty(size);
        mask.invert();
        mask
    }

    pub const fn size(&self) -> CanvasSize {
        self.size
    }

    /// Returns `true` if zero pixels are selected.
    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|&w| w == 0)
    }

    /// Exact count of selected pixels.
    pub fn selected_count(&self) -> u32 {
        let mut total = 0u32;
        for &word in &self.bits {
            total += word.count_ones();
        }
        total
    }

    /// Returns `true` if `(x, y)` is within canvas bounds and selected.
    pub fn contains(&self, x: u16, y: u16) -> bool {
        if x >= self.size.width() || y >= self.size.height() {
            return false;
        }
        let idx = usize::from(y) * usize::from(self.size.width()) + usize::from(x);
        ((self.bits[idx >> 6] >> (idx & 63)) & 1) != 0
    }

    /// Set or clear `(x, y)` if within canvas bounds (out-of-bounds is a safe no-op).
    pub fn set(&mut self, x: u16, y: u16, selected: bool) {
        if x >= self.size.width() || y >= self.size.height() {
            return;
        }
        let idx = usize::from(y) * usize::from(self.size.width()) + usize::from(x);
        let bit = 1u64 << (idx & 63);
        if selected {
            self.bits[idx >> 6] |= bit;
        } else {
            self.bits[idx >> 6] &= !bit;
        }
    }

    /// Deselect all pixels.
    pub fn clear(&mut self) {
        self.bits.fill(0);
    }

    /// Invert selection state of every pixel inside canvas bounds.
    pub fn invert(&mut self) {
        for word in &mut self.bits {
            *word = !*word;
        }
        self.mask_trailing_bits();
    }

    /// Minimal bounding rectangle of selected pixels, or `None` if empty.
    pub fn bounds(&self) -> Option<DirtyRect> {
        let w = self.size.width();
        let h = self.size.height();
        let mut min_x = u16::MAX;
        let mut min_y = u16::MAX;
        let mut max_x = 0u16;
        let mut max_y = 0u16;
        let mut found = false;

        for y in 0..h {
            for x in 0..w {
                if self.contains(x, y) {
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
            DirtyRect::new(
                min_x,
                min_y,
                max_x - min_x + 1,
                max_y - min_y + 1,
                self.size,
            )
        } else {
            None
        }
    }

    /// Combine `other` into `self` using `op`, failing closed on canvas dimension mismatch.
    pub fn combine(&mut self, other: &Self, op: SelectionOp) -> Result<(), CoreError> {
        if self.size != other.size {
            return Err(CoreError::InvalidBufferDimensions {
                width: other.size.width(),
                height: other.size.height(),
            });
        }
        for (dst, &src) in self.bits.iter_mut().zip(other.bits.iter()) {
            match op {
                SelectionOp::Replace => *dst = src,
                SelectionOp::Add => *dst |= src,
                SelectionOp::Subtract => *dst &= !src,
                SelectionOp::Intersect => *dst &= src,
            }
        }
        self.mask_trailing_bits();
        Ok(())
    }

    /// Build a rectangular marquee mask from `(x, y, width, height)`.
    ///
    /// Zero or negative `width`/`height` yields an empty mask without panicking.
    /// Out-of-bounds coordinates clip cleanly or wrap when `wrap_x`/`wrap_y` is enabled.
    pub fn from_rect(
        size: CanvasSize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        wrap_x: bool,
        wrap_y: bool,
    ) -> Self {
        if width <= 0 || height <= 0 {
            return Self::new_empty(size);
        }
        let x0 = i64::from(x);
        let y0 = i64::from(y);
        Self::from_rect_i64(
            size,
            x0,
            y0,
            x0 + i64::from(width),
            y0 + i64::from(height),
            wrap_x,
            wrap_y,
        )
    }

    /// Build an inclusive rectangular marquee mask from two arbitrary corners `(x0, y0)`..=`(x1, y1)`.
    pub fn from_rect_corners(
        size: CanvasSize,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        wrap_x: bool,
        wrap_y: bool,
    ) -> Self {
        Self::from_rect_i64(
            size,
            i64::from(x0.min(x1)),
            i64::from(y0.min(y1)),
            i64::from(x0.max(x1)) + 1,
            i64::from(y0.max(y1)) + 1,
            wrap_x,
            wrap_y,
        )
    }

    fn from_rect_i64(
        size: CanvasSize,
        x0: i64,
        y0: i64,
        x1: i64,
        y1: i64,
        wrap_x: bool,
        wrap_y: bool,
    ) -> Self {
        let mut mask = Self::new_empty(size);
        if x0 >= x1 || y0 >= y1 {
            return mask;
        }
        let cw = i64::from(size.width());
        let ch = i64::from(size.height());

        let (x_start, x_count) = if wrap_x {
            (x0, (x1 - x0).min(cw))
        } else {
            let s = x0.max(0);
            let e = x1.min(cw);
            if s >= e {
                return mask;
            }
            (s, e - s)
        };
        let (y_start, y_count) = if wrap_y {
            (y0, (y1 - y0).min(ch))
        } else {
            let s = y0.max(0);
            let e = y1.min(ch);
            if s >= e {
                return mask;
            }
            (s, e - s)
        };

        for dy in 0..y_count {
            let py = if wrap_y {
                (y_start + dy).rem_euclid(ch) as u16
            } else {
                (y_start + dy) as u16
            };
            for dx in 0..x_count {
                let px = if wrap_x {
                    (x_start + dx).rem_euclid(cw) as u16
                } else {
                    (x_start + dx) as u16
                };
                mask.set(px, py, true);
            }
        }
        mask
    }

    /// Build a 1-bit lasso selection mask using pure-integer scanline even-odd polygon fill.
    ///
    /// Polygons with fewer than 3 vertices yield an empty mask. Coordinates use `i128`
    /// edge-crossing math so arbitrary `i32` vertices never overflow or panic.
    pub fn from_lasso(
        size: CanvasSize,
        vertices: &[(i32, i32)],
        wrap_x: bool,
        wrap_y: bool,
    ) -> Self {
        let mut mask = Self::new_empty(size);
        let n = vertices.len();
        if n < 3 {
            return mask;
        }

        let cw = i64::from(size.width());
        let ch = i64::from(size.height());

        // Determine polygon vertical span; when not wrapping, clamp strictly to canvas rows.
        let mut poly_min_y = i64::MAX;
        let mut poly_max_y = i64::MIN;
        for &(_, vy) in vertices {
            let y = i64::from(vy);
            if y < poly_min_y {
                poly_min_y = y;
            }
            if y > poly_max_y {
                poly_max_y = y;
            }
        }

        let scan_y_start = if wrap_y {
            poly_min_y.max(poly_max_y.saturating_sub(ch * 4))
        } else {
            poly_min_y.max(0)
        };
        let scan_y_end = if wrap_y {
            poly_max_y.min(scan_y_start.saturating_add(ch * 4))
        } else {
            poly_max_y.min(ch - 1)
        };
        if scan_y_start > scan_y_end {
            return mask;
        }

        let mut intersections: Vec<i64> = Vec::with_capacity(n);
        for sy in scan_y_start..=scan_y_end {
            intersections.clear();
            // Sample at pixel center `(x + 0.5, y + 0.5)` scaled by 2 => `2*sy + 1`.
            let py2 = i128::from(sy) * 2 + 1;
            for i in 0..n {
                let p0 = vertices[i];
                let p1 = vertices[(i + 1) % n];
                // Order edge endpoints by ascending Y so `den > 0` and CW/CCW windings match identically.
                let ((ax, ay), (bx, by)) = if p0.1 <= p1.1 { (p0, p1) } else { (p1, p0) };
                let ay2 = i128::from(ay) * 2;
                let by2 = i128::from(by) * 2;
                if ay2 <= py2 && by2 > py2 {
                    let ax2 = i128::from(ax) * 2;
                    let bx2 = i128::from(bx) * 2;
                    let num = (py2 - ay2) * (bx2 - ax2);
                    let den = by2 - ay2;
                    let ix2 = ax2 + num.div_euclid(den);
                    // Smallest pixel column `x` with `2*x + 1 >= ix2` is `ceil((ix2 - 1) / 2) == floor(ix2 / 2)`.
                    let col = ix2.div_euclid(2);
                    let clamped =
                        col.clamp(i128::from(i64::MIN / 2), i128::from(i64::MAX / 2)) as i64;
                    intersections.push(clamped);
                }
            }
            intersections.sort_unstable();

            let dst_y = if wrap_y {
                sy.rem_euclid(ch) as u16
            } else {
                sy as u16
            };

            let mut idx = 0usize;
            while idx + 1 < intersections.len() {
                let x_start = intersections[idx];
                let x_end = intersections[idx + 1];
                idx += 2;
                if x_start >= x_end {
                    continue;
                }
                if wrap_x {
                    let count = (x_end - x_start).min(cw);
                    for dx in 0..count {
                        let dst_x = (x_start + dx).rem_euclid(cw) as u16;
                        mask.set(dst_x, dst_y, true);
                    }
                } else {
                    let s = x_start.max(0);
                    let e = x_end.min(cw);
                    for px in s..e {
                        mask.set(px as u16, dst_y, true);
                    }
                }
            }
        }

        mask
    }

    /// Build a 1-bit selection mask via iterative magic-wand matching from `(seed_x, seed_y)`.
    ///
    /// Honors `doc.wrap_x()`/`doc.wrap_y()`, 4- or 8-connectivity, `contiguous` vs global match,
    /// and pure-integer per-channel tolerance (`0` = exact match).
    #[allow(clippy::too_many_arguments)]
    pub fn from_magic_wand(
        doc: &Document,
        layer_id: LayerId,
        frame_id: FrameId,
        seed_x: i32,
        seed_y: i32,
        connectivity: Connectivity,
        contiguous: bool,
        tolerance: u8,
    ) -> Result<Self, CoreError> {
        Self::from_magic_wand_with_wrap(
            doc,
            layer_id,
            frame_id,
            seed_x,
            seed_y,
            connectivity,
            contiguous,
            tolerance,
            doc.wrap_x(),
            doc.wrap_y(),
        )
    }

    /// Build a 1-bit selection mask via iterative magic-wand matching with explicit wrap overrides.
    #[allow(clippy::too_many_arguments)]
    pub fn from_magic_wand_with_wrap(
        doc: &Document,
        layer_id: LayerId,
        frame_id: FrameId,
        seed_x: i32,
        seed_y: i32,
        connectivity: Connectivity,
        contiguous: bool,
        tolerance: u8,
        wrap_x: bool,
        wrap_y: bool,
    ) -> Result<Self, CoreError> {
        let size = doc.size();
        let w = size.width();
        let h = size.height();
        let wi = i32::from(w);
        let hi = i32::from(h);
        let start_x = if wrap_x {
            seed_x.rem_euclid(wi) as u16
        } else if seed_x >= 0 && seed_x < wi {
            seed_x as u16
        } else {
            return Err(CoreError::OutOfBounds {
                x: seed_x,
                y: seed_y,
            });
        };
        let start_y = if wrap_y {
            seed_y.rem_euclid(hi) as u16
        } else if seed_y >= 0 && seed_y < hi {
            seed_y as u16
        } else {
            return Err(CoreError::OutOfBounds {
                x: seed_x,
                y: seed_y,
            });
        };
        let target = doc.get_pixel(layer_id, frame_id, i32::from(start_x), i32::from(start_y))?;
        let mut mask = Self::new_empty(size);

        if !contiguous {
            for y in 0..h {
                for x in 0..w {
                    let px = doc.get_pixel(layer_id, frame_id, i32::from(x), i32::from(y))?;
                    if pixels_within_tolerance(px, target, tolerance) {
                        mask.set(x, y, true);
                    }
                }
            }
            return Ok(mask);
        }

        let mut visited = Self::new_empty(size);
        let mut stack: Vec<(u16, u16)> = Vec::new();
        visited.set(start_x, start_y, true);
        stack.push((start_x, start_y));

        let offsets: &[(i32, i32)] = match connectivity {
            Connectivity::Four => &[(1, 0), (-1, 0), (0, 1), (0, -1)],
            Connectivity::Eight => &[
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (1, -1),
                (-1, 1),
                (-1, -1),
            ],
        };

        while let Some((cx, cy)) = stack.pop() {
            let px = doc.get_pixel(layer_id, frame_id, i32::from(cx), i32::from(cy))?;
            if !pixels_within_tolerance(px, target, tolerance) {
                continue;
            }
            mask.set(cx, cy, true);

            for &(dx, dy) in offsets {
                let nx_raw = i32::from(cx) + dx;
                let ny_raw = i32::from(cy) + dy;
                let nx = if wrap_x {
                    nx_raw.rem_euclid(wi) as u16
                } else if nx_raw >= 0 && nx_raw < wi {
                    nx_raw as u16
                } else {
                    continue;
                };
                let ny = if wrap_y {
                    ny_raw.rem_euclid(hi) as u16
                } else if ny_raw >= 0 && ny_raw < hi {
                    ny_raw as u16
                } else {
                    continue;
                };
                if !visited.contains(nx, ny) {
                    visited.set(nx, ny, true);
                    stack.push((nx, ny));
                }
            }
        }

        Ok(mask)
    }

    fn mask_trailing_bits(&mut self) {
        let total = self.size.pixel_count() as usize;
        let rem = total & 63;
        if rem != 0
            && let Some(last) = self.bits.last_mut()
        {
            *last &= (1u64 << rem) - 1;
        }
    }
}

fn word_count(size: CanvasSize) -> usize {
    (size.pixel_count() as usize).div_ceil(64)
}

/// Pure-integer pixel tolerance comparison shared by flood fill and magic wand.
pub(crate) fn pixels_within_tolerance(a: PixelValue, b: PixelValue, tolerance: u8) -> bool {
    match (a, b) {
        (PixelValue::Index(ia), PixelValue::Index(ib)) => ia.abs_diff(ib) <= tolerance,
        (PixelValue::Rgba(ca), PixelValue::Rgba(cb)) => {
            ca.r.abs_diff(cb.r) <= tolerance
                && ca.g.abs_diff(cb.g) <= tolerance
                && ca.b.abs_diff(cb.b) <= tolerance
                && ca.a.abs_diff(cb.a) <= tolerance
        }
        _ => false,
    }
}
