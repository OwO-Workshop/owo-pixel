// Pure-integer selection mask (Marquee, Lasso, Magic Wand), symmetry mirroring,
// ordered Bayer dithering, toroidal wrapping, and rasterizers for owo ui pixel.
// Zero-WASM, zero external URLs, strict-CSP compliant.

export const MAX_CANVAS_DIM = 2048;
export const MAX_LASSO_VERTICES = 4096;
const MAX_TOOL_SPAN = MAX_CANVAS_DIM * 4;

export const MIRROR_MODES = Object.freeze(["none", "x", "y", "quad"]);
export const DITHER_MODES = Object.freeze(["none", "bayer2x2", "bayer4x4", "bayer8x8"]);

export const BAYER_2X2 = Object.freeze([
  Object.freeze([0, 2]),
  Object.freeze([3, 1]),
]);

export const BAYER_4X4 = Object.freeze([
  Object.freeze([0, 8, 2, 10]),
  Object.freeze([12, 4, 14, 6]),
  Object.freeze([3, 11, 1, 9]),
  Object.freeze([15, 7, 13, 5]),
]);

export const BAYER_8X8 = Object.freeze([
  Object.freeze([0, 32, 8, 40, 2, 34, 10, 42]),
  Object.freeze([48, 16, 56, 24, 50, 18, 58, 26]),
  Object.freeze([12, 44, 4, 36, 14, 46, 6, 38]),
  Object.freeze([60, 28, 52, 20, 62, 30, 54, 22]),
  Object.freeze([3, 35, 11, 43, 1, 33, 9, 41]),
  Object.freeze([51, 19, 59, 27, 49, 17, 57, 25]),
  Object.freeze([15, 47, 7, 39, 13, 45, 5, 37]),
  Object.freeze([63, 31, 55, 23, 61, 29, 53, 21]),
]);

/** Toroidal integer modulo wrapping: maps any integer into [0, dim). */
export function wrapCoord(coord, dim) {
  if (!Number.isInteger(dim) || dim <= 0 || !Number.isFinite(coord)) {
    return 0;
  }
  const c = Math.trunc(coord);
  return ((c % dim) + dim) % dim;
}

/** Normalize MirrorMode fail-closed to "none" | "x" | "y" | "quad". */
export function normalizeMirrorMode(raw) {
  return MIRROR_MODES.includes(raw) ? raw : "none";
}

/** Normalize DitherMode fail-closed to "none" | "bayer2x2" | "bayer4x4" | "bayer8x8". */
export function normalizeDitherMode(raw) {
  return DITHER_MODES.includes(raw) ? raw : "none";
}

/** Deterministic integer Bayer threshold matching owo_pixel_core::tools::BayerMatrix. */
export function bayerThreshold(mode, x, y) {
  const ix = Math.trunc(Number.isFinite(x) ? x : 0);
  const iy = Math.trunc(Number.isFinite(y) ? y : 0);
  if (mode === "bayer2x2") {
    return { threshold: BAYER_2X2[iy & 1][ix & 1], levels: 4 };
  }
  if (mode === "bayer4x4") {
    return { threshold: BAYER_4X4[iy & 3][ix & 3], levels: 16 };
  }
  if (mode === "bayer8x8") {
    return { threshold: BAYER_8X8[iy & 7][ix & 7], levels: 64 };
  }
  return { threshold: 0, levels: 1 };
}

/** Sample deterministic ordered Bayer dither between primary and secondary RGBA colors. */
export function sampleDitherColor(x, y, ditherMode, primaryRgba, secondaryRgba, density = 128) {
  const mode = normalizeDitherMode(ditherMode);
  if (mode === "none") {
    return primaryRgba;
  }
  const d = Number.isFinite(density) ? Math.max(0, Math.min(255, Math.trunc(density))) : 128;
  if (d === 0) {
    return secondaryRgba;
  }
  if (d === 255) {
    return primaryRgba;
  }
  const { threshold, levels } = bayerThreshold(mode, x, y);
  return threshold * 256 < d * levels ? primaryRgba : secondaryRgba;
}

/** Expand (x, y) across MirrorMode (none | x | y | quad), honoring optional toroidal wrap. */
export function expandMirrorPoints(x, y, width, height, mirrorMode = "none", tileWrap = false) {
  if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0) {
    return [];
  }
  if (!Number.isFinite(x) || !Number.isFinite(y)) {
    return [];
  }
  const ix = Math.trunc(x);
  const iy = Math.trunc(y);
  const mode = normalizeMirrorMode(mirrorMode);

  const candidates = [[ix, iy]];
  const mx = width - 1 - ix;
  const my = height - 1 - iy;
  if (mode === "x") {
    candidates.push([mx, iy]);
  } else if (mode === "y") {
    candidates.push([ix, my]);
  } else if (mode === "quad") {
    candidates.push([mx, iy], [ix, my], [mx, my]);
  }

  const out = [];
  const seen = new Set();
  for (const [cx, cy] of candidates) {
    let px = cx;
    let py = cy;
    if (tileWrap) {
      px = wrapCoord(px, width);
      py = wrapCoord(py, height);
    } else if (px < 0 || py < 0 || px >= width || py >= height) {
      continue;
    }
    const key = py * width + px;
    if (!seen.has(key)) {
      seen.add(key);
      out.push([px, py]);
    }
  }
  return out;
}

/** Pure-integer Bresenham line rasterizer matching owo_pixel_core::tools::bresenham_line. */
export function rasterizeLine(x0, y0, x1, y1) {
  if (!Number.isFinite(x0) || !Number.isFinite(y0) || !Number.isFinite(x1) || !Number.isFinite(y1)) {
    return [];
  }
  let cx = Math.trunc(x0);
  let cy = Math.trunc(y0);
  const tx = Math.trunc(x1);
  const ty = Math.trunc(y1);

  const dx = Math.abs(tx - cx);
  const dy = Math.abs(ty - cy);
  const steps = Math.min(Math.max(dx, dy), MAX_TOOL_SPAN);
  const sx = cx < tx ? 1 : -1;
  const sy = cy < ty ? 1 : -1;
  let err = dx - dy;

  const out = [];
  for (let i = 0; i <= steps; i += 1) {
    out.push([cx, cy]);
    if (cx === tx && cy === ty) {
      break;
    }
    const e2 = err * 2;
    if (e2 > -dy) {
      err -= dy;
      cx += sx;
    }
    if (e2 < dx) {
      err += dx;
      cy += sy;
    }
  }
  return out;
}

/** Pure-integer rectangle rasterizer (outline or filled) bounded by MAX_TOOL_SPAN. */
export function rasterizeRect(x0, y0, x1, y1, filled = false) {
  if (!Number.isFinite(x0) || !Number.isFinite(y0) || !Number.isFinite(x1) || !Number.isFinite(y1)) {
    return [];
  }
  const minX = Math.min(Math.trunc(x0), Math.trunc(x1));
  const maxX = Math.min(minX + MAX_TOOL_SPAN, Math.max(Math.trunc(x0), Math.trunc(x1)));
  const minY = Math.min(Math.trunc(y0), Math.trunc(y1));
  const maxY = Math.min(minY + MAX_TOOL_SPAN, Math.max(Math.trunc(y0), Math.trunc(y1)));

  const out = [];
  if (filled) {
    for (let y = minY; y <= maxY; y += 1) {
      for (let x = minX; x <= maxX; x += 1) {
        out.push([x, y]);
      }
    }
    return out;
  }
  for (let x = minX; x <= maxX; x += 1) {
    out.push([x, minY]);
    if (maxY !== minY) {
      out.push([x, maxY]);
    }
  }
  for (let y = minY + 1; y < maxY; y += 1) {
    out.push([minX, y]);
    if (maxX !== minX) {
      out.push([maxX, y]);
    }
  }
  return out;
}

function rgbaWithinTolerance(buf, offA, rB, gB, bB, aB, tol) {
  return (
    Math.abs(buf[offA] - rB) <= tol &&
    Math.abs(buf[offA + 1] - gB) <= tol &&
    Math.abs(buf[offA + 2] - bB) <= tol &&
    Math.abs(buf[offA + 3] - aB) <= tol
  );
}

/** Iterative 4-connected flood fill returning matching canvas [x, y] coordinates. */
export function floodFillCoords(rgbaBuffer, width, height, seedX, seedY, options = {}) {
  if (
    !(rgbaBuffer instanceof Uint8ClampedArray || rgbaBuffer instanceof Uint8Array) ||
    !Number.isInteger(width) ||
    !Number.isInteger(height) ||
    width <= 0 ||
    height <= 0 ||
    rgbaBuffer.length < width * height * 4
  ) {
    return [];
  }
  const wrap = Boolean(options?.wrap);
  const tol = Number.isFinite(options?.tolerance)
    ? Math.max(0, Math.min(255, Math.trunc(options.tolerance)))
    : 0;
  const selection = options?.selection instanceof SelectionMask && options.selection.hasSelection()
    ? options.selection
    : null;

  let sx = Math.trunc(Number.isFinite(seedX) ? seedX : -1);
  let sy = Math.trunc(Number.isFinite(seedY) ? seedY : -1);
  if (wrap) {
    sx = wrapCoord(sx, width);
    sy = wrapCoord(sy, height);
  } else if (sx < 0 || sy < 0 || sx >= width || sy >= height) {
    return [];
  }
  if (selection && !selection.contains(sx, sy)) {
    return [];
  }

  const seedOff = (sy * width + sx) * 4;
  const tr = rgbaBuffer[seedOff];
  const tg = rgbaBuffer[seedOff + 1];
  const tb = rgbaBuffer[seedOff + 2];
  const ta = rgbaBuffer[seedOff + 3];

  const visited = new Uint8Array(width * height);
  const stack = [sy * width + sx];
  visited[sy * width + sx] = 1;
  const coords = [];

  while (stack.length > 0) {
    const idx = stack.pop();
    const cx = idx % width;
    const cy = (idx - cx) / width;
    if (selection && !selection.contains(cx, cy)) {
      continue;
    }
    if (!rgbaWithinTolerance(rgbaBuffer, idx * 4, tr, tg, tb, ta, tol)) {
      continue;
    }
    coords.push([cx, cy]);

    const neighbors = [
      [cx + 1, cy],
      [cx - 1, cy],
      [cx, cy + 1],
      [cx, cy - 1],
    ];
    for (const [nxRaw, nyRaw] of neighbors) {
      let nx = nxRaw;
      let ny = nyRaw;
      if (wrap) {
        nx = wrapCoord(nx, width);
        ny = wrapCoord(ny, height);
      } else if (nx < 0 || ny < 0 || nx >= width || ny >= height) {
        continue;
      }
      const nIdx = ny * width + nx;
      if (!visited[nIdx]) {
        visited[nIdx] = 1;
        stack.push(nIdx);
      }
    }
  }
  return coords;
}

function clampDim(value) {
  const n = Number.isFinite(value) ? Math.trunc(value) : 1;
  return Math.max(1, Math.min(MAX_CANVAS_DIM, n));
}

/** Bounded per-pixel selection bitmask (Uint8Array 0/1) for Canvas2D editing. */
export class SelectionMask {
  constructor(width, height) {
    this.width = clampDim(width);
    this.height = clampDim(height);
    this.bits = new Uint8Array(this.width * this.height);
    this.selectedCount = 0;
  }

  hasSelection() {
    return this.selectedCount > 0;
  }

  isEmpty() {
    return this.selectedCount === 0;
  }

  contains(x, y) {
    if (!Number.isInteger(x) || !Number.isInteger(y)) {
      return false;
    }
    if (x < 0 || y < 0 || x >= this.width || y >= this.height) {
      return false;
    }
    return this.bits[y * this.width + x] === 1;
  }

  set(x, y, selected) {
    if (!Number.isInteger(x) || !Number.isInteger(y)) {
      return;
    }
    if (x < 0 || y < 0 || x >= this.width || y >= this.height) {
      return;
    }
    const idx = y * this.width + x;
    const next = selected ? 1 : 0;
    const prev = this.bits[idx];
    if (prev !== next) {
      this.bits[idx] = next;
      this.selectedCount += next === 1 ? 1 : -1;
    }
  }

  clear() {
    this.bits.fill(0);
    this.selectedCount = 0;
  }

  selectAll() {
    this.bits.fill(1);
    this.selectedCount = this.bits.length;
  }

  invert() {
    let count = 0;
    for (let i = 0; i < this.bits.length; i += 1) {
      const flipped = this.bits[i] ? 0 : 1;
      this.bits[i] = flipped;
      count += flipped;
    }
    this.selectedCount = count;
  }

  bounds() {
    if (this.selectedCount === 0) {
      return null;
    }
    let minX = this.width;
    let minY = this.height;
    let maxX = -1;
    let maxY = -1;
    for (let y = 0; y < this.height; y += 1) {
      const row = y * this.width;
      for (let x = 0; x < this.width; x += 1) {
        if (this.bits[row + x] === 1) {
          if (x < minX) minX = x;
          if (y < minY) minY = y;
          if (x > maxX) maxX = x;
          if (y > maxY) maxY = y;
        }
      }
    }
    if (maxX < minX || maxY < minY) {
      return null;
    }
    return { x: minX, y: minY, w: maxX - minX + 1, h: maxY - minY + 1 };
  }

  combine(other, op = "replace") {
    if (!(other instanceof SelectionMask) || other.width !== this.width || other.height !== this.height) {
      return false;
    }
    let count = 0;
    for (let i = 0; i < this.bits.length; i += 1) {
      const a = this.bits[i];
      const b = other.bits[i];
      let next = b;
      if (op === "add") {
        next = a | b;
      } else if (op === "subtract") {
        next = a & (b ? 0 : 1);
      } else if (op === "intersect") {
        next = a & b;
      }
      this.bits[i] = next;
      count += next;
    }
    this.selectedCount = count;
    return true;
  }

  /** Set inclusive rectangular marquee selection from (x0, y0) to (x1, y1). */
  setRect(x0, y0, x1, y1, options = {}) {
    if (!Number.isFinite(x0) || !Number.isFinite(y0) || !Number.isFinite(x1) || !Number.isFinite(y1)) {
      return false;
    }
    const wrap = Boolean(options?.wrap);
    const op = options?.op || "replace";
    const temp = new SelectionMask(this.width, this.height);

    const minX = Math.min(Math.trunc(x0), Math.trunc(x1));
    const maxX = Math.max(Math.trunc(x0), Math.trunc(x1)) + 1;
    const minY = Math.min(Math.trunc(y0), Math.trunc(y1));
    const maxY = Math.max(Math.trunc(y0), Math.trunc(y1)) + 1;

    const xStart = wrap ? minX : Math.max(0, minX);
    const xCount = wrap ? Math.min(maxX - minX, this.width) : Math.max(0, Math.min(maxX, this.width) - xStart);
    const yStart = wrap ? minY : Math.max(0, minY);
    const yCount = wrap ? Math.min(maxY - minY, this.height) : Math.max(0, Math.min(maxY, this.height) - yStart);

    for (let dy = 0; dy < yCount; dy += 1) {
      const py = wrap ? wrapCoord(yStart + dy, this.height) : yStart + dy;
      for (let dx = 0; dx < xCount; dx += 1) {
        const px = wrap ? wrapCoord(xStart + dx, this.width) : xStart + dx;
        temp.set(px, py, true);
      }
    }
    return this.combine(temp, op);
  }

  /** Set lasso selection via pure-integer scanline even-odd polygon fill. */
  setLasso(vertices, options = {}) {
    if (!Array.isArray(vertices) || vertices.length < 3 || vertices.length > MAX_LASSO_VERTICES) {
      return false;
    }
    const wrap = Boolean(options?.wrap);
    const op = options?.op || "replace";
    const pts = [];
    for (const v of vertices) {
      const vx = Array.isArray(v) ? v[0] : v?.x;
      const vy = Array.isArray(v) ? v[1] : v?.y;
      if (!Number.isFinite(vx) || !Number.isFinite(vy)) {
        return false;
      }
      pts.push([
        Math.max(-MAX_TOOL_SPAN, Math.min(MAX_TOOL_SPAN, Math.trunc(vx))),
        Math.max(-MAX_TOOL_SPAN, Math.min(MAX_TOOL_SPAN, Math.trunc(vy))),
      ]);
    }

    const temp = new SelectionMask(this.width, this.height);
    let minY = pts[0][1];
    let maxY = pts[0][1];
    for (const [, vy] of pts) {
      if (vy < minY) minY = vy;
      if (vy > maxY) maxY = vy;
    }

    const scanStart = wrap ? Math.max(minY, maxY - this.height * 4) : Math.max(0, minY);
    const scanEnd = wrap ? Math.min(maxY, scanStart + this.height * 4) : Math.min(this.height - 1, maxY);
    const n = pts.length;

    for (let sy = scanStart; sy <= scanEnd; sy += 1) {
      const intersections = [];
      const py2 = sy * 2 + 1;
      for (let i = 0; i < n; i += 1) {
        const p0 = pts[i];
        const p1 = pts[(i + 1) % n];
        const a = p0[1] <= p1[1] ? p0 : p1;
        const b = p0[1] <= p1[1] ? p1 : p0;
        const ay2 = a[1] * 2;
        const by2 = b[1] * 2;
        if (ay2 <= py2 && by2 > py2) {
          const ax2 = a[0] * 2;
          const bx2 = b[0] * 2;
          const num = (py2 - ay2) * (bx2 - ax2);
          const den = by2 - ay2;
          const ix2 = ax2 + Math.floor(num / den);
          intersections.push(Math.floor(ix2 / 2));
        }
      }
      intersections.sort((u, v) => u - v);

      const dstY = wrap ? wrapCoord(sy, this.height) : sy;
      for (let idx = 0; idx + 1 < intersections.length; idx += 2) {
        const xStart = intersections[idx];
        const xEnd = intersections[idx + 1];
        if (xStart >= xEnd) {
          continue;
        }
        if (wrap) {
          const count = Math.min(xEnd - xStart, this.width);
          for (let dx = 0; dx < count; dx += 1) {
            temp.set(wrapCoord(xStart + dx, this.width), dstY, true);
          }
        } else {
          const s = Math.max(0, xStart);
          const e = Math.min(this.width, xEnd);
          for (let px = s; px < e; px += 1) {
            temp.set(px, dstY, true);
          }
        }
      }
    }
    return this.combine(temp, op);
  }

  /** Set magic-wand selection (contiguous 4-connected or global) with integer tolerance 0..=255. */
  setMagicWand(rgbaBuffer, seedX, seedY, options = {}) {
    if (
      !(rgbaBuffer instanceof Uint8ClampedArray || rgbaBuffer instanceof Uint8Array) ||
      rgbaBuffer.length < this.width * this.height * 4
    ) {
      return false;
    }
    const contiguous = options?.contiguous !== false;
    const wrap = Boolean(options?.wrap);
    const op = options?.op || "replace";
    const tol = Number.isFinite(options?.tolerance)
      ? Math.max(0, Math.min(255, Math.trunc(options.tolerance)))
      : 0;

    let sx = Math.trunc(Number.isFinite(seedX) ? seedX : -1);
    let sy = Math.trunc(Number.isFinite(seedY) ? seedY : -1);
    if (wrap) {
      sx = wrapCoord(sx, this.width);
      sy = wrapCoord(sy, this.height);
    } else if (sx < 0 || sy < 0 || sx >= this.width || sy >= this.height) {
      return false;
    }

    const temp = new SelectionMask(this.width, this.height);
    if (!contiguous) {
      const seedOff = (sy * this.width + sx) * 4;
      const tr = rgbaBuffer[seedOff];
      const tg = rgbaBuffer[seedOff + 1];
      const tb = rgbaBuffer[seedOff + 2];
      const ta = rgbaBuffer[seedOff + 3];
      for (let y = 0; y < this.height; y += 1) {
        for (let x = 0; x < this.width; x += 1) {
          const off = (y * this.width + x) * 4;
          if (rgbaWithinTolerance(rgbaBuffer, off, tr, tg, tb, ta, tol)) {
            temp.set(x, y, true);
          }
        }
      }
      return this.combine(temp, op);
    }

    const coords = floodFillCoords(rgbaBuffer, this.width, this.height, sx, sy, {
      tolerance: tol,
      wrap,
      selection: null,
    });
    for (const [cx, cy] of coords) {
      temp.set(cx, cy, true);
    }
    return this.combine(temp, op);
  }

  resize(width, height, options = {}) {
    const nextW = clampDim(width);
    const nextH = clampDim(height);
    const preserve = Boolean(options?.preserve);
    const nextBits = new Uint8Array(nextW * nextH);
    let nextCount = 0;
    if (preserve) {
      const copyW = Math.min(this.width, nextW);
      const copyH = Math.min(this.height, nextH);
      for (let y = 0; y < copyH; y += 1) {
        for (let x = 0; x < copyW; x += 1) {
          const v = this.bits[y * this.width + x];
          if (v === 1) {
            nextBits[y * nextW + x] = 1;
            nextCount += 1;
          }
        }
      }
    }
    this.width = nextW;
    this.height = nextH;
    this.bits = nextBits;
    this.selectedCount = nextCount;
  }
}
