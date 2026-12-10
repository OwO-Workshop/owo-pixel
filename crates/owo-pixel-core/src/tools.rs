//! Deterministic Aseprite-mirrored drawing, fill, transform, and palette toolset
//! for `owo-pixel-core` (`no_std`, zero floats).

use alloc::vec::Vec;

use crate::selection::pixels_within_tolerance;
use crate::{
    CanvasSize, ColorMode, Connectivity, CoreError, DirtyRect, Document, FrameId, LayerId,
    MAX_CANVAS_DIM, MAX_PALETTE_INDEXED8, Palette, PixelBuffer, PixelValue, Rgba8, SelectionMask,
};

/// Upper bound on primitive coordinate span before failing closed against DoS loops.
const MAX_TOOL_SPAN: i64 = (MAX_CANVAS_DIM as i64) * 4;

/// Canonical ordered Bayer dithering matrix sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BayerMatrix {
    Bayer2x2,
    Bayer4x4,
    Bayer8x8,
}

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

impl BayerMatrix {
    /// Total discrete threshold levels (`4`, `16`, or `64`).
    pub const fn levels(self) -> u16 {
        match self {
            Self::Bayer2x2 => 4,
            Self::Bayer4x4 => 16,
            Self::Bayer8x8 => 64,
        }
    }

    /// Deterministic integer threshold in `0..self.levels()` for canvas coordinate `(x, y)`.
    pub const fn threshold(self, x: u16, y: u16) -> u8 {
        match self {
            Self::Bayer2x2 => BAYER_2X2[(y & 1) as usize][(x & 1) as usize],
            Self::Bayer4x4 => BAYER_4X4[(y & 3) as usize][(x & 3) as usize],
            Self::Bayer8x8 => BAYER_8X8[(y & 7) as usize][(x & 7) as usize],
        }
    }
}

/// Direction axis for [`BrushFill::BayerRamp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RampAxis {
    Horizontal,
    Vertical,
    Diagonal,
}

/// Pixel fill source for brushes, primitives, and flood fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrushFill {
    /// Constant pixel color/index.
    Solid(PixelValue),
    /// Two-color ordered Bayer dither (`density`: `0` = all `secondary`, `255` = all `primary`).
    BayerDither {
        matrix: BayerMatrix,
        primary: PixelValue,
        secondary: PixelValue,
        density: u8,
    },
    /// Multi-stop ordered Bayer dithered gradient ramp along `axis` from `start` to `end`.
    BayerRamp {
        matrix: BayerMatrix,
        ramp: Vec<PixelValue>,
        axis: RampAxis,
        start: i32,
        end: i32,
    },
}

impl BrushFill {
    /// Validate all pixel values against `doc` before mutating.
    pub(crate) fn validate_for_doc(&self, doc: &Document) -> Result<(), CoreError> {
        match self {
            Self::Solid(v) => doc.validate_pixel_value(*v),
            Self::BayerDither {
                primary, secondary, ..
            } => {
                doc.validate_pixel_value(*primary)?;
                doc.validate_pixel_value(*secondary)
            }
            Self::BayerRamp { ramp, .. } => {
                if ramp.is_empty() {
                    return Err(CoreError::EmptyRamp);
                }
                for &v in ramp {
                    doc.validate_pixel_value(v)?;
                }
                Ok(())
            }
        }
    }

    /// Sample the deterministic pixel value at resolved canvas coordinates `(x, y)`.
    pub fn sample(&self, x: u16, y: u16) -> Result<PixelValue, CoreError> {
        match self {
            Self::Solid(v) => Ok(*v),
            Self::BayerDither {
                matrix,
                primary,
                secondary,
                density,
            } => {
                if *density == 0 {
                    return Ok(*secondary);
                }
                if *density == 255 {
                    return Ok(*primary);
                }
                let t = u32::from(matrix.threshold(x, y));
                let levels = u32::from(matrix.levels());
                if t * 256 < u32::from(*density) * levels {
                    Ok(*primary)
                } else {
                    Ok(*secondary)
                }
            }
            Self::BayerRamp {
                matrix,
                ramp,
                axis,
                start,
                end,
            } => {
                if ramp.is_empty() {
                    return Err(CoreError::EmptyRamp);
                }
                if ramp.len() == 1 || start == end {
                    return Ok(ramp[0]);
                }
                let pos = match axis {
                    RampAxis::Horizontal => i64::from(x),
                    RampAxis::Vertical => i64::from(y),
                    RampAxis::Diagonal => i64::from(x) + i64::from(y),
                };
                let s = i64::from(*start);
                let e = i64::from(*end);
                let (num, span) = if e > s {
                    let span = e - s;
                    ((pos - s).clamp(0, span), span)
                } else {
                    let span = s - e;
                    ((s - pos).clamp(0, span), span)
                };
                let segs = (ramp.len() - 1) as i128;
                let levels = i128::from(matrix.levels());
                let scaled = (i128::from(num) * segs * levels) / i128::from(span);
                let seg_idx = (scaled / levels) as usize;
                if seg_idx >= ramp.len() - 1 {
                    return Ok(ramp[ramp.len() - 1]);
                }
                let frac = (scaled % levels) as u16;
                let threshold = u16::from(matrix.threshold(x, y));
                if threshold < frac {
                    Ok(ramp[seg_idx + 1])
                } else {
                    Ok(ramp[seg_idx])
                }
            }
        }
    }
}

/// Symmetry mirror configuration (`None` axis defaults to exact canvas center).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MirrorMode {
    #[default]
    None,
    Horizontal {
        axis_x: Option<i32>,
    },
    Vertical {
        axis_y: Option<i32>,
    },
    Quad {
        axis_x: Option<i32>,
        axis_y: Option<i32>,
    },
}

/// Common options shared by drawing tools (mirror symmetry and optional 1-bit selection clip).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToolOptions {
    pub mirror: MirrorMode,
    pub selection: Option<SelectionMask>,
}

impl ToolOptions {
    pub(crate) fn validate_for_canvas(&self, size: CanvasSize) -> Result<(), CoreError> {
        validate_selection(self.selection.as_ref(), size)
    }
}

/// Outline vs filled mode for crisp rectangle and midpoint ellipse primitives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeFillMode {
    Outline,
    Filled,
}

/// Axis for lossless integer cel flipping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlipAxis {
    Horizontal,
    Vertical,
}

/// Lossless 90-degree integer rotation increments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotate90 {
    Cw90,
    Ccw90,
    Rot180,
}

/// Pure-integer Bresenham line rasterizer returning all discrete points from `(x0, y0)` to `(x1, y1)`.
///
/// Spans exceeding `MAX_TOOL_SPAN` are truncated safely without overflow or panic.
pub fn bresenham_line(x0: i32, y0: i32, x1: i32, y1: i32) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    let dx = (i64::from(x1) - i64::from(x0)).abs();
    let dy = (i64::from(y1) - i64::from(y0)).abs();
    let steps = dx.max(dy).min(MAX_TOOL_SPAN) as usize;
    out.reserve(steps.saturating_add(1));

    let sx: i64 = if x0 < x1 { 1 } else { -1 };
    let sy: i64 = if y0 < y1 { 1 } else { -1 };
    let mut err = dx - dy;
    let mut cx = i64::from(x0);
    let mut cy = i64::from(y0);

    for _ in 0..=steps {
        out.push((
            cx.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            cy.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        ));
        if cx == i64::from(x1) && cy == i64::from(y1) {
            break;
        }
        let e2 = err * 2;
        if e2 > -dy {
            err -= dy;
            cx += sx;
        }
        if e2 < dx {
            err += dx;
            cy += sy;
        }
    }
    out
}

fn expand_polyline(points: &[(i32, i32)]) -> Vec<(i32, i32)> {
    if points.is_empty() {
        return Vec::new();
    }
    let mut dense = Vec::new();
    dense.push(points[0]);
    for pair in points.windows(2) {
        for pt in bresenham_line(pair[0].0, pair[0].1, pair[1].0, pair[1].1) {
            if dense.last().copied() != Some(pt) {
                dense.push(pt);
            }
        }
    }
    dense
}

/// Expand a polyline via Bresenham interpolation and apply Aseprite pixel-perfect L-corner removal.
pub fn pixel_perfect_stroke(points: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let dense = expand_polyline(points);
    if dense.len() < 3 {
        return dense;
    }

    let mut out = Vec::with_capacity(dense.len());
    let mut i = 0usize;
    while i < dense.len() {
        out.push(dense[i]);
        if i + 2 < dense.len() && is_l_corner(dense[i], dense[i + 1], dense[i + 2]) {
            // Skip the redundant L-corner jaggie `dense[i + 1]`.
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn is_l_corner(a: (i32, i32), b: (i32, i32), c: (i32, i32)) -> bool {
    let ab_x = (i64::from(b.0) - i64::from(a.0)).abs();
    let ab_y = (i64::from(b.1) - i64::from(a.1)).abs();
    let bc_x = (i64::from(c.0) - i64::from(b.0)).abs();
    let bc_y = (i64::from(c.1) - i64::from(b.1)).abs();
    let ac_x = (i64::from(c.0) - i64::from(a.0)).abs();
    let ac_y = (i64::from(c.1) - i64::from(a.1)).abs();
    (ab_x + ab_y == 1) && (bc_x + bc_y == 1) && (ac_x == 1 && ac_y == 1)
}

/// Draw a pencil stroke (optionally with real-time pixel-perfect L-corner removal).
pub fn draw_pencil(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    points: &[(i32, i32)],
    pixel_perfect: bool,
    fill: &BrushFill,
    options: &ToolOptions,
) -> Result<Option<DirtyRect>, CoreError> {
    doc.validate_writable_cel(layer_id, frame_id)?;
    fill.validate_for_doc(doc)?;
    options.validate_for_canvas(doc.size())?;
    if points.is_empty() {
        return Ok(None);
    }

    for pair in points.windows(2) {
        check_span(pair[0].0, pair[0].1, pair[1].0, pair[1].1)?;
    }

    let stroke = if pixel_perfect {
        pixel_perfect_stroke(points)
    } else {
        expand_polyline(points)
    };

    let mut dirty = None;
    for (x, y) in stroke {
        dirty = DirtyRect::union_opt(
            dirty,
            plot_with_mirror_and_mask(doc, layer_id, frame_id, x, y, fill, options)?,
        );
    }
    Ok(dirty)
}

/// Erase along a stroke (mode-appropriate transparent pixel, honoring mirror, wrap, and selection).
pub fn draw_eraser(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    points: &[(i32, i32)],
    pixel_perfect: bool,
    options: &ToolOptions,
) -> Result<Option<DirtyRect>, CoreError> {
    let empty = doc.empty_pixel_value()?;
    draw_pencil(
        doc,
        layer_id,
        frame_id,
        points,
        pixel_perfect,
        &BrushFill::Solid(empty),
        options,
    )
}

/// Read-only cel eyedropper respecting `wrap_x`/`wrap_y` (fails closed `OutOfBounds` when unwrapped).
pub fn eyedropper_cel(
    doc: &Document,
    layer_id: LayerId,
    frame_id: FrameId,
    x: i32,
    y: i32,
) -> Result<PixelValue, CoreError> {
    doc.get_pixel(layer_id, frame_id, x, y)
}

/// Read-only composited-frame eyedropper respecting `wrap_x`/`wrap_y`.
pub fn eyedropper_composite(
    doc: &Document,
    frame_index: usize,
    x: i32,
    y: i32,
) -> Result<Rgba8, CoreError> {
    let (px, py) = doc.resolve_canvas_point(i64::from(x), i64::from(y))?;
    let frame = doc.composite_frame(frame_index)?;
    frame.get(px, py)
}

/// Draw an integer Bresenham line from `(x0, y0)` to `(x1, y1)`.
#[allow(clippy::too_many_arguments)]
pub fn draw_line(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    fill: &BrushFill,
    options: &ToolOptions,
) -> Result<Option<DirtyRect>, CoreError> {
    doc.validate_writable_cel(layer_id, frame_id)?;
    fill.validate_for_doc(doc)?;
    options.validate_for_canvas(doc.size())?;

    if !doc.wrap_x() && !doc.wrap_y() {
        let cw = i64::from(doc.size().width());
        let ch = i64::from(doc.size().height());
        let min_x = i64::from(x0.min(x1));
        let max_x = i64::from(x0.max(x1));
        let min_y = i64::from(y0.min(y1));
        let max_y = i64::from(y0.max(y1));
        if matches!(options.mirror, MirrorMode::None)
            && (max_x < 0 || min_x >= cw || max_y < 0 || min_y >= ch)
        {
            return Ok(None);
        }
    }
    check_span(x0, y0, x1, y1)?;

    let mut dirty = None;
    for (x, y) in bresenham_line(x0, y0, x1, y1) {
        dirty = DirtyRect::union_opt(
            dirty,
            plot_with_mirror_and_mask(doc, layer_id, frame_id, x, y, fill, options)?,
        );
    }
    Ok(dirty)
}

/// Draw a crisp integer rectangle (`Outline` or `Filled`) between arbitrary corners `(x0, y0)` and `(x1, y1)`.
#[allow(clippy::too_many_arguments)]
pub fn draw_rect(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    mode: ShapeFillMode,
    fill: &BrushFill,
    options: &ToolOptions,
) -> Result<Option<DirtyRect>, CoreError> {
    doc.validate_writable_cel(layer_id, frame_id)?;
    fill.validate_for_doc(doc)?;
    options.validate_for_canvas(doc.size())?;
    check_span(x0, y0, x1, y1)?;

    let min_x = i64::from(x0.min(x1));
    let max_x = i64::from(x0.max(x1));
    let min_y = i64::from(y0.min(y1));
    let max_y = i64::from(y0.max(y1));

    if !doc.wrap_x() && !doc.wrap_y() && matches!(options.mirror, MirrorMode::None) {
        let cw = i64::from(doc.size().width());
        let ch = i64::from(doc.size().height());
        let bx0 = min_x.max(0);
        let by0 = min_y.max(0);
        let bx1 = max_x.min(cw - 1);
        let by1 = max_y.min(ch - 1);
        if bx0 > bx1 || by0 > by1 {
            return Ok(None);
        }
        doc.ensure_cel_bounds(
            layer_id, frame_id, bx0 as u16, by0 as u16, bx1 as u16, by1 as u16,
        )?;
    }

    let mut dirty = None;
    match mode {
        ShapeFillMode::Filled => {
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    dirty = DirtyRect::union_opt(
                        dirty,
                        plot_with_mirror_and_mask(
                            doc, layer_id, frame_id, x as i32, y as i32, fill, options,
                        )?,
                    );
                }
            }
        }
        ShapeFillMode::Outline => {
            for x in min_x..=max_x {
                dirty = DirtyRect::union_opt(
                    dirty,
                    plot_with_mirror_and_mask(
                        doc,
                        layer_id,
                        frame_id,
                        x as i32,
                        min_y as i32,
                        fill,
                        options,
                    )?,
                );
                if max_y != min_y {
                    dirty = DirtyRect::union_opt(
                        dirty,
                        plot_with_mirror_and_mask(
                            doc,
                            layer_id,
                            frame_id,
                            x as i32,
                            max_y as i32,
                            fill,
                            options,
                        )?,
                    );
                }
            }
            for y in (min_y + 1)..max_y {
                dirty = DirtyRect::union_opt(
                    dirty,
                    plot_with_mirror_and_mask(
                        doc,
                        layer_id,
                        frame_id,
                        min_x as i32,
                        y as i32,
                        fill,
                        options,
                    )?,
                );
                if max_x != min_x {
                    dirty = DirtyRect::union_opt(
                        dirty,
                        plot_with_mirror_and_mask(
                            doc,
                            layer_id,
                            frame_id,
                            max_x as i32,
                            y as i32,
                            fill,
                            options,
                        )?,
                    );
                }
            }
        }
    }
    Ok(dirty)
}

/// Draw a pure-integer midpoint ellipse (`Outline` or `Filled`) bounded by `(x0, y0)`..=`(x1, y1)`.
///
/// Uses Zingl's integer `plotEllipseRect` algorithm so both odd and even dimensions remain
/// exactly symmetric without floating-point arithmetic.
#[allow(clippy::too_many_arguments)]
pub fn draw_ellipse(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    mode: ShapeFillMode,
    fill: &BrushFill,
    options: &ToolOptions,
) -> Result<Option<DirtyRect>, CoreError> {
    doc.validate_writable_cel(layer_id, frame_id)?;
    fill.validate_for_doc(doc)?;
    options.validate_for_canvas(doc.size())?;
    check_span(x0, y0, x1, y1)?;

    let mut xa = i64::from(x0.min(x1));
    let mut xb = i64::from(x0.max(x1));
    let mut ya = i64::from(y0.min(y1));
    let mut yb = i64::from(y0.max(y1));

    if !doc.wrap_x() && !doc.wrap_y() && matches!(options.mirror, MirrorMode::None) {
        let cw = i64::from(doc.size().width());
        let ch = i64::from(doc.size().height());
        let bx0 = xa.max(0);
        let by0 = ya.max(0);
        let bx1 = xb.min(cw - 1);
        let by1 = yb.min(ch - 1);
        if bx0 > bx1 || by0 > by1 {
            return Ok(None);
        }
        doc.ensure_cel_bounds(
            layer_id, frame_id, bx0 as u16, by0 as u16, bx1 as u16, by1 as u16,
        )?;
    }

    let mut dirty = None;
    let mut plot = |doc: &mut Document, px: i64, py: i64| -> Result<(), CoreError> {
        dirty = DirtyRect::union_opt(
            dirty,
            plot_with_mirror_and_mask(
                doc, layer_id, frame_id, px as i32, py as i32, fill, options,
            )?,
        );
        Ok(())
    };

    let a = xb - xa;
    let b = yb - ya;

    // Degenerate 1-pixel-wide or 1-pixel-tall ellipses collapse cleanly to a crisp line.
    if a == 0 || b == 0 {
        for y in ya..=yb {
            for x in xa..=xb {
                plot(doc, x, y)?;
            }
        }
        return Ok(dirty);
    }

    let b1 = b & 1;
    let mut dx = 4 * (1 - a) * b * b;
    let mut dy = 4 * (b1 + 1) * a * a;
    let mut err = dx + dy + b1 * a * a;

    ya += (b + 1) / 2;
    yb = ya - b1;
    let a8 = 8 * a * a;
    let b8 = 8 * b * b;

    while xa <= xb {
        match mode {
            ShapeFillMode::Outline => {
                plot(doc, xb, ya)?;
                plot(doc, xa, ya)?;
                plot(doc, xa, yb)?;
                plot(doc, xb, yb)?;
            }
            ShapeFillMode::Filled => {
                for x in xa..=xb {
                    plot(doc, x, ya)?;
                    if yb != ya {
                        plot(doc, x, yb)?;
                    }
                }
            }
        }
        let e2 = 2 * err;
        if e2 <= dy {
            ya += 1;
            yb -= 1;
            dy += a8;
            err += dy;
        }
        if e2 >= dx || 2 * err > dy {
            xa += 1;
            xb -= 1;
            dx += b8;
            err += dx;
        }
    }

    while ya - yb <= b {
        plot(doc, xa - 1, ya)?;
        plot(doc, xb + 1, ya)?;
        ya += 1;
        plot(doc, xa - 1, yb)?;
        plot(doc, xb + 1, yb)?;
        yb -= 1;
    }

    Ok(dirty)
}

/// Iterative 4/8-connected flood fill honoring `wrap_x`/`wrap_y`, tolerance, mirror, and selection.
#[allow(clippy::too_many_arguments)]
pub fn flood_fill(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    seed_x: i32,
    seed_y: i32,
    connectivity: Connectivity,
    tolerance: u8,
    fill: &BrushFill,
    options: &ToolOptions,
) -> Result<Option<DirtyRect>, CoreError> {
    doc.validate_writable_cel(layer_id, frame_id)?;
    fill.validate_for_doc(doc)?;
    options.validate_for_canvas(doc.size())?;

    let size = doc.size();
    let (start_x, start_y) = match doc.resolve_canvas_point(i64::from(seed_x), i64::from(seed_y)) {
        Ok(pt) => pt,
        Err(CoreError::OutOfBounds { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };

    if let Some(mask) = &options.selection
        && !mask.contains(start_x, start_y)
    {
        return Ok(None);
    }

    let target = doc.get_pixel(layer_id, frame_id, i32::from(start_x), i32::from(start_y))?;
    let mut visited = SelectionMask::new_empty(size);
    let mut stack: Vec<(u16, u16)> = Vec::new();
    let mut to_paint: Vec<(u16, u16)> = Vec::new();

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

    let wrap_x = doc.wrap_x();
    let wrap_y = doc.wrap_y();
    let wi = i32::from(size.width());
    let hi = i32::from(size.height());

    while let Some((cx, cy)) = stack.pop() {
        if let Some(mask) = &options.selection
            && !mask.contains(cx, cy)
        {
            continue;
        }
        let px = doc.get_pixel(layer_id, frame_id, i32::from(cx), i32::from(cy))?;
        if !pixels_within_tolerance(px, target, tolerance) {
            continue;
        }
        to_paint.push((cx, cy));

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

    if !to_paint.is_empty() && matches!(options.mirror, MirrorMode::None) {
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (u16::MAX, u16::MAX, 0u16, 0u16);
        for &(x, y) in &to_paint {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        doc.ensure_cel_bounds(layer_id, frame_id, min_x, min_y, max_x, max_y)?;
    }

    let mut dirty = None;
    for (x, y) in to_paint {
        dirty = DirtyRect::union_opt(
            dirty,
            plot_with_mirror_and_mask(
                doc,
                layer_id,
                frame_id,
                i32::from(x),
                i32::from(y),
                fill,
                options,
            )?,
        );
    }
    Ok(dirty)
}

/// Lossless integer horizontal or vertical flip of a cel (or its selected region).
pub fn flip_cel(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    axis: FlipAxis,
    selection: Option<&SelectionMask>,
) -> Result<Option<DirtyRect>, CoreError> {
    doc.validate_writable_cel(layer_id, frame_id)?;
    let size = doc.size();
    validate_selection(selection, size)?;
    if doc.cel(layer_id, frame_id).is_none() {
        return Ok(None);
    }

    let bounds = match selection {
        Some(mask) => match mask.bounds() {
            Some(b) => b,
            None => return Ok(None),
        },
        None => DirtyRect::full_canvas(size),
    };

    let empty = doc.empty_pixel_value()?;
    let mut lifted: Vec<(u16, u16, PixelValue)> = Vec::new();
    for ly in 0..bounds.h {
        for lx in 0..bounds.w {
            let sx = bounds.x + lx;
            let sy = bounds.y + ly;
            if let Some(mask) = selection
                && !mask.contains(sx, sy)
            {
                continue;
            }
            let val = doc.get_pixel(layer_id, frame_id, i32::from(sx), i32::from(sy))?;
            let (dx, dy) = match axis {
                FlipAxis::Horizontal => (bounds.x + (bounds.w - 1 - lx), sy),
                FlipAxis::Vertical => (sx, bounds.y + (bounds.h - 1 - ly)),
            };
            lifted.push((dx, dy, val));
        }
    }

    let mut dirty = None;
    if let Some(mask) = selection {
        for ly in 0..bounds.h {
            for lx in 0..bounds.w {
                let sx = bounds.x + lx;
                let sy = bounds.y + ly;
                if mask.contains(sx, sy) {
                    dirty = DirtyRect::union_opt(
                        dirty,
                        write_pixel_if_changed(doc, layer_id, frame_id, sx, sy, empty)?,
                    );
                }
            }
        }
    }

    for (dx, dy, val) in lifted {
        if selection.is_none_or(|mask| mask.contains(dx, dy)) {
            dirty = DirtyRect::union_opt(
                dirty,
                write_pixel_if_changed(doc, layer_id, frame_id, dx, dy, val)?,
            );
        }
    }
    Ok(dirty)
}

/// Lossless 90-degree integer rotation (`Cw90`, `Ccw90`, `Rot180`) of a cel or selected region.
pub fn rotate_cel_90(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    rotation: Rotate90,
    selection: Option<&SelectionMask>,
) -> Result<Option<DirtyRect>, CoreError> {
    doc.validate_writable_cel(layer_id, frame_id)?;
    let size = doc.size();
    validate_selection(selection, size)?;
    if doc.cel(layer_id, frame_id).is_none() {
        return Ok(None);
    }

    let bounds = match selection {
        Some(mask) => match mask.bounds() {
            Some(b) => b,
            None => return Ok(None),
        },
        None => DirtyRect::full_canvas(size),
    };

    let empty = doc.empty_pixel_value()?;
    let bw = i32::from(bounds.w);
    let bh = i32::from(bounds.h);
    let bx = i32::from(bounds.x);
    let by = i32::from(bounds.y);
    let dst_ox = bx + (bw - bh) / 2;
    let dst_oy = by + (bh - bw) / 2;

    let mut lifted: Vec<(i32, i32, PixelValue)> = Vec::new();
    for ly in 0..bounds.h {
        for lx in 0..bounds.w {
            let sx = bounds.x + lx;
            let sy = bounds.y + ly;
            if let Some(mask) = selection
                && !mask.contains(sx, sy)
            {
                continue;
            }
            let val = doc.get_pixel(layer_id, frame_id, i32::from(sx), i32::from(sy))?;
            let (dx, dy) = match rotation {
                Rotate90::Cw90 => (dst_ox + (bh - 1 - i32::from(ly)), dst_oy + i32::from(lx)),
                Rotate90::Ccw90 => (dst_ox + i32::from(ly), dst_oy + (bw - 1 - i32::from(lx))),
                Rotate90::Rot180 => (bx + (bw - 1 - i32::from(lx)), by + (bh - 1 - i32::from(ly))),
            };
            lifted.push((dx, dy, val));
        }
    }

    let mut dirty = None;
    for ly in 0..bounds.h {
        for lx in 0..bounds.w {
            let sx = bounds.x + lx;
            let sy = bounds.y + ly;
            if selection.is_none_or(|mask| mask.contains(sx, sy)) {
                dirty = DirtyRect::union_opt(
                    dirty,
                    write_pixel_if_changed(doc, layer_id, frame_id, sx, sy, empty)?,
                );
            }
        }
    }

    for (dx, dy, val) in lifted {
        if let Ok((rx, ry)) = doc.resolve_canvas_point(i64::from(dx), i64::from(dy))
            && selection.is_none_or(|mask| mask.contains(rx, ry))
        {
            dirty = DirtyRect::union_opt(
                dirty,
                write_pixel_if_changed(doc, layer_id, frame_id, rx, ry, val)?,
            );
        }
    }
    Ok(dirty)
}

/// Lossless cyclic toroidal tile-offset shift by `(dx, dy)` pixels.
///
/// Handles arbitrary `i32` offsets (including `i32::MIN` / `i32::MAX`) via `i64::rem_euclid`.
pub fn tile_offset_cel(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    dx: i32,
    dy: i32,
    selection: Option<&SelectionMask>,
) -> Result<Option<DirtyRect>, CoreError> {
    doc.validate_writable_cel(layer_id, frame_id)?;
    let size = doc.size();
    validate_selection(selection, size)?;
    if doc.cel(layer_id, frame_id).is_none() {
        return Ok(None);
    }

    let bounds = match selection {
        Some(mask) => match mask.bounds() {
            Some(b) => b,
            None => return Ok(None),
        },
        None => DirtyRect::full_canvas(size),
    };

    let bw = i64::from(bounds.w);
    let bh = i64::from(bounds.h);
    let shift_x = i64::from(dx).rem_euclid(bw);
    let shift_y = i64::from(dy).rem_euclid(bh);
    if shift_x == 0 && shift_y == 0 {
        return Ok(None);
    }

    let empty = doc.empty_pixel_value()?;
    let mut lifted: Vec<(u16, u16, PixelValue)> = Vec::new();
    for ly in 0..bounds.h {
        for lx in 0..bounds.w {
            let sx = bounds.x + lx;
            let sy = bounds.y + ly;
            if let Some(mask) = selection
                && !mask.contains(sx, sy)
            {
                continue;
            }
            let val = doc.get_pixel(layer_id, frame_id, i32::from(sx), i32::from(sy))?;
            let dst_x = bounds.x + ((i64::from(lx) + shift_x) % bw) as u16;
            let dst_y = bounds.y + ((i64::from(ly) + shift_y) % bh) as u16;
            lifted.push((dst_x, dst_y, val));
        }
    }

    let mut dirty = None;
    if let Some(mask) = selection {
        for ly in 0..bounds.h {
            for lx in 0..bounds.w {
                let sx = bounds.x + lx;
                let sy = bounds.y + ly;
                if mask.contains(sx, sy) {
                    dirty = DirtyRect::union_opt(
                        dirty,
                        write_pixel_if_changed(doc, layer_id, frame_id, sx, sy, empty)?,
                    );
                }
            }
        }
    }

    for (dst_x, dst_y, val) in lifted {
        if selection.is_none_or(|mask| mask.contains(dst_x, dst_y)) {
            dirty = DirtyRect::union_opt(
                dirty,
                write_pixel_if_changed(doc, layer_id, frame_id, dst_x, dst_y, val)?,
            );
        }
    }
    Ok(dirty)
}

/// Swap two indexed palette entries (`index_a` and `index_b`), optionally remapping all cel pixels.
pub fn palette_swap(
    doc: &mut Document,
    index_a: u8,
    index_b: u8,
    remap_pixels: bool,
) -> Result<Option<DirtyRect>, CoreError> {
    let mode = doc.color_mode();
    let max_entries = mode
        .max_palette_entries()
        .ok_or(CoreError::UnsupportedColorMode)?;
    if usize::from(index_a) >= max_entries {
        return Err(CoreError::InvalidPaletteIndex {
            index: index_a,
            max_entries,
        });
    }
    if usize::from(index_b) >= max_entries {
        return Err(CoreError::InvalidPaletteIndex {
            index: index_b,
            max_entries,
        });
    }
    if index_a == index_b {
        return Ok(None);
    }

    let col_a = doc.palette().resolve(index_a);
    let col_b = doc.palette().resolve(index_b);
    doc.set_palette_entry(index_a, col_b)?;
    doc.set_palette_entry(index_b, col_a)?;

    // Always follow the swapped entry if either index was marked transparent so opaque colors are preserved.
    let old_trans = doc.palette().transparent_index();
    let new_trans = match old_trans {
        Some(t) if t == index_a => Some(index_b),
        Some(t) if t == index_b => Some(index_a),
        other => other,
    };
    doc.palette_mut().set_transparent_index(mode, new_trans)?;

    if remap_pixels {
        for (_, buf) in doc.cel_data_entries_mut() {
            remap_buffer_indices(buf, |idx| {
                if idx == index_a {
                    index_b
                } else if idx == index_b {
                    index_a
                } else {
                    idx
                }
            })?;
        }
    }

    Ok(Some(DirtyRect::full_canvas(doc.size())))
}

/// Remap every indexed cel pixel `idx -> mapping[idx]` across all cels in an indexed document.
pub fn palette_remap(doc: &mut Document, mapping: &[u8]) -> Result<Option<DirtyRect>, CoreError> {
    let mode = doc.color_mode();
    let max_entries = mode
        .max_palette_entries()
        .ok_or(CoreError::UnsupportedColorMode)?;
    if mapping.is_empty() || mapping.len() > max_entries {
        return Err(CoreError::InvalidPaletteRemap);
    }
    for &dst in mapping {
        if usize::from(dst) >= max_entries {
            return Err(CoreError::InvalidPaletteIndex {
                index: dst,
                max_entries,
            });
        }
    }

    let mut changed = false;
    for (_, buf) in doc.cel_data_entries_mut() {
        let did_change = remap_buffer_indices(buf, |idx| {
            mapping.get(usize::from(idx)).copied().unwrap_or(idx)
        })?;
        changed |= did_change;
    }

    if changed {
        Ok(Some(DirtyRect::full_canvas(doc.size())))
    } else {
        Ok(None)
    }
}

/// Quantize all cels in `doc` to `target_palette` using pure-integer squared RGBA distance
/// with optional `2x2` / `4x4` / `8x8` ordered Bayer dithering.
pub fn palette_quantize(
    doc: &mut Document,
    target_palette: Palette,
    dither: Option<BayerMatrix>,
) -> Result<Option<DirtyRect>, CoreError> {
    if target_palette.entries().is_empty() {
        return Err(CoreError::InvalidPaletteRemap);
    }
    let mode = doc.color_mode();
    if mode != ColorMode::Rgba32 {
        target_palette.validate_for_mode(mode)?;
    } else if target_palette.entries().len() > MAX_PALETTE_INDEXED8 {
        return Err(CoreError::PaletteSizeExceeded {
            max_entries: MAX_PALETTE_INDEXED8,
            len: target_palette.entries().len(),
        });
    }
    let has_opaque =
        (0..target_palette.entries().len()).any(|i| !target_palette.is_transparent_index(i as u8));
    if !has_opaque {
        return Err(CoreError::InvalidPaletteRemap);
    }

    let src_palette = doc.palette().clone();
    let origins = doc.cel_origins();
    let empty_idx = if mode == ColorMode::Rgba32 {
        0u8
    } else {
        target_palette.empty_index(mode)?
    };

    for (data_id, buf) in doc.cel_data_entries_mut() {
        let (ox, oy) = origins.get(data_id).copied().unwrap_or((0, 0));
        let w = buf.width();
        let h = buf.height();
        for y in 0..h {
            for x in 0..w {
                let rgba = buf.resolve_rgba(x, y, &src_palette)?;
                let cx = (ox.saturating_add(i32::from(x))).rem_euclid(8) as u16;
                let cy = (oy.saturating_add(i32::from(y))).rem_euclid(8) as u16;
                let adjusted = apply_bayer_offset(rgba, cx, cy, dither);
                match mode {
                    ColorMode::Rgba32 => {
                        let quantized = if rgba.is_transparent() {
                            Rgba8::TRANSPARENT
                        } else {
                            let best_idx = nearest_palette_index(&target_palette, adjusted);
                            target_palette.resolve(best_idx)
                        };
                        buf.set_pixel(x, y, PixelValue::Rgba(quantized))?;
                    }
                    ColorMode::Indexed4 | ColorMode::Indexed8 => {
                        let best_idx = if rgba.is_transparent() {
                            empty_idx
                        } else {
                            nearest_palette_index(&target_palette, adjusted)
                        };
                        buf.set_pixel(x, y, PixelValue::Index(best_idx))?;
                    }
                }
            }
        }
    }

    if mode != ColorMode::Rgba32 {
        doc.set_palette(target_palette)?;
    }
    Ok(Some(DirtyRect::full_canvas(doc.size())))
}

// -----------------------------------------------------------------------------
// Internal Helpers
// -----------------------------------------------------------------------------

fn check_span(x0: i32, y0: i32, x1: i32, y1: i32) -> Result<(), CoreError> {
    let dx = (i64::from(x1) - i64::from(x0)).abs();
    let dy = (i64::from(y1) - i64::from(y0)).abs();
    let span = dx.max(dy);
    if span > MAX_TOOL_SPAN {
        return Err(CoreError::LimitExceeded {
            kind: "tool_span",
            limit: MAX_TOOL_SPAN as usize,
            requested: span.min(usize::MAX as i64) as usize,
        });
    }
    Ok(())
}

fn validate_selection(
    selection: Option<&SelectionMask>,
    size: CanvasSize,
) -> Result<(), CoreError> {
    if let Some(mask) = selection
        && mask.size() != size
    {
        return Err(CoreError::InvalidBufferDimensions {
            width: mask.size().width(),
            height: mask.size().height(),
        });
    }
    Ok(())
}

/// Expand a canvas coordinate `(x, y)` under `mirror` symmetry and optional `tile_wrap`.
#[must_use]
pub fn expand_mirror_coords(
    x: i32,
    y: i32,
    size: CanvasSize,
    mirror: MirrorMode,
    tile_wrap: bool,
) -> Vec<(i32, i32)> {
    let w64 = i64::from(size.width());
    let h64 = i64::from(size.height());
    let bx = if tile_wrap {
        i64::from(x).rem_euclid(w64) as i32
    } else {
        x
    };
    let by = if tile_wrap {
        i64::from(y).rem_euclid(h64) as i32
    } else {
        y
    };
    let (pts, len) = mirror_points(bx, by, size, mirror);
    let mut out = Vec::with_capacity(len);
    for &(cx, cy) in &pts[..len] {
        let (rx, ry) = if tile_wrap {
            (cx.rem_euclid(w64), cy.rem_euclid(h64))
        } else {
            (cx, cy)
        };
        let pt = (
            rx.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            ry.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        );
        if !out.contains(&pt) {
            out.push(pt);
        }
    }
    out
}

fn mirror_points(x: i32, y: i32, size: CanvasSize, mirror: MirrorMode) -> ([(i64, i64); 4], usize) {
    let cw = i64::from(size.width());
    let ch = i64::from(size.height());
    let x64 = i64::from(x);
    let y64 = i64::from(y);
    let reflect_x = |px: i64, axis_x: Option<i32>| -> i64 {
        match axis_x {
            Some(ax) => 2 * i64::from(ax) - px,
            None => (cw - 1) - px,
        }
    };
    let reflect_y = |py: i64, axis_y: Option<i32>| -> i64 {
        match axis_y {
            Some(ay) => 2 * i64::from(ay) - py,
            None => (ch - 1) - py,
        }
    };

    let mut pts = [(x64, y64); 4];
    let mut len = 1usize;
    match mirror {
        MirrorMode::None => {}
        MirrorMode::Horizontal { axis_x } => {
            let mx = reflect_x(x64, axis_x);
            if mx != x64 {
                pts[len] = (mx, y64);
                len += 1;
            }
        }
        MirrorMode::Vertical { axis_y } => {
            let my = reflect_y(y64, axis_y);
            if my != y64 {
                pts[len] = (x64, my);
                len += 1;
            }
        }
        MirrorMode::Quad { axis_x, axis_y } => {
            let mx = reflect_x(x64, axis_x);
            let my = reflect_y(y64, axis_y);
            for cand in [(mx, y64), (x64, my), (mx, my)] {
                if !pts[..len].contains(&cand) {
                    pts[len] = cand;
                    len += 1;
                }
            }
        }
    }
    (pts, len)
}

fn plot_with_mirror_and_mask(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    x: i32,
    y: i32,
    fill: &BrushFill,
    options: &ToolOptions,
) -> Result<Option<DirtyRect>, CoreError> {
    let size = doc.size();
    let mut dirty = None;
    let (pts, len) = mirror_points(x, y, size, options.mirror);
    for &(px, py) in &pts[..len] {
        let (rx, ry) = match doc.resolve_canvas_point(px, py) {
            Ok(pt) => pt,
            Err(CoreError::OutOfBounds { .. }) => continue,
            Err(e) => return Err(e),
        };
        if let Some(mask) = &options.selection
            && !mask.contains(rx, ry)
        {
            continue;
        }
        let val = fill.sample(rx, ry)?;
        dirty = DirtyRect::union_opt(
            dirty,
            write_pixel_if_changed(doc, layer_id, frame_id, rx, ry, val)?,
        );
    }
    Ok(dirty)
}

fn write_pixel_if_changed(
    doc: &mut Document,
    layer_id: LayerId,
    frame_id: FrameId,
    px: u16,
    py: u16,
    value: PixelValue,
) -> Result<Option<DirtyRect>, CoreError> {
    let before = doc.get_pixel(layer_id, frame_id, i32::from(px), i32::from(py))?;
    if before == value {
        return Ok(None);
    }
    doc.set_pixel(layer_id, frame_id, i32::from(px), i32::from(py), value)?;
    Ok(DirtyRect::from_point(px, py, doc.size()))
}

fn remap_buffer_indices(
    buf: &mut PixelBuffer,
    mut f: impl FnMut(u8) -> u8,
) -> Result<bool, CoreError> {
    let mut changed = false;
    let w = buf.width();
    let h = buf.height();
    for y in 0..h {
        for x in 0..w {
            if let PixelValue::Index(idx) = buf.get_pixel(x, y)? {
                let next = f(idx);
                if next != idx {
                    buf.set_pixel(x, y, PixelValue::Index(next))?;
                    changed = true;
                }
            }
        }
    }
    Ok(changed)
}

fn apply_bayer_offset(rgba: Rgba8, x: u16, y: u16, dither: Option<BayerMatrix>) -> Rgba8 {
    let Some(matrix) = dither else {
        return rgba;
    };
    if rgba.is_transparent() {
        return rgba;
    }
    let t = i32::from(matrix.threshold(x, y));
    let levels = i32::from(matrix.levels());
    // Symmetric zero-centered integer dither offset in [-16, +15].
    let delta = ((t * 2 + 1 - levels) * 16) / levels;
    let clamp_ch = |c: u8| -> u8 { (i32::from(c) + delta).clamp(0, 255) as u8 };
    Rgba8::new(clamp_ch(rgba.r), clamp_ch(rgba.g), clamp_ch(rgba.b), rgba.a)
}

fn nearest_palette_index(palette: &Palette, target: Rgba8) -> u8 {
    let mut best_idx = 0u8;
    let mut best_dist = u32::MAX;
    for (i, _) in palette.entries().iter().enumerate() {
        let idx = i as u8;
        if palette.is_transparent_index(idx) {
            continue;
        }
        let cand = palette.resolve(idx);
        let dr = u32::from(cand.r.abs_diff(target.r));
        let dg = u32::from(cand.g.abs_diff(target.g));
        let db = u32::from(cand.b.abs_diff(target.b));
        let da = u32::from(cand.a.abs_diff(target.a));
        let dist = dr * dr + dg * dg + db * db + da * da;
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
        }
    }
    best_idx
}
