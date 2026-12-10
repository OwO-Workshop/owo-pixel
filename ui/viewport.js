// Pure-JS Canvas2D nearest-neighbor integer viewport & DirtyRect blitter for owo ui pixel.
// Strict CSP: zero external URLs, zero dynamic code evaluation.

export const MIN_ZOOM = 1;
export const MAX_ZOOM = 64;
export const GRID_MIN_ZOOM = 8;
export const MIN_CANVAS_DIM = 8;
export const DEFAULT_MAX_CANVAS_DIM = 1024;
export const MAX_CANVAS_DIM = 2048;

const PAN_FRAC_SCALE = 1000;

export const CANVAS_PRESETS = Object.freeze([
  Object.freeze({ id: "buddy_16", label: "16×16 · OwO Buddy", width: 16, height: 16 }),
  Object.freeze({ id: "engine_64", label: "64×64 · OwO Engine", width: 64, height: 64 }),
  Object.freeze({ id: "engine_128", label: "128×128 · OwO Engine", width: 128, height: 128 }),
  Object.freeze({ id: "mux_ambient_160x18", label: "160×18 · OwO Mux Ambient", width: 160, height: 18 }),
  Object.freeze({ id: "max_ambient_256x64", label: "256×64 · Max Ambient", width: 256, height: 64 }),
  Object.freeze({ id: "custom", label: "Custom", width: null, height: null }),
]);

/** Normalize active max canvas limits into [MIN_CANVAS_DIM, MAX_CANVAS_DIM], defaulting to DEFAULT_MAX_CANVAS_DIM. */
export function normalizeCanvasLimits(limits = null) {
  const opts = limits && typeof limits === "object" ? limits : {};
  const rawMaxW = Number.isFinite(opts.maxWidth) ? Math.trunc(opts.maxWidth) : DEFAULT_MAX_CANVAS_DIM;
  const rawMaxH = Number.isFinite(opts.maxHeight) ? Math.trunc(opts.maxHeight) : DEFAULT_MAX_CANVAS_DIM;
  return {
    maxWidth: Math.max(MIN_CANVAS_DIM, Math.min(MAX_CANVAS_DIM, rawMaxW)),
    maxHeight: Math.max(MIN_CANVAS_DIM, Math.min(MAX_CANVAS_DIM, rawMaxH)),
  };
}

/** Validate arbitrary integer canvas dimensions in 8..=activeMax (default 1024, hard cap 2048; fail closed). */
export function validateCanvasDimensions(width, height, limits = null) {
  const { maxWidth, maxHeight } = normalizeCanvasLimits(limits);
  if (!Number.isInteger(width) || !Number.isInteger(height)) {
    return { ok: false, error: `canvas dimensions must be integers in ${MIN_CANVAS_DIM}..${maxWidth} × ${MIN_CANVAS_DIM}..${maxHeight}` };
  }
  if (width < MIN_CANVAS_DIM || width > maxWidth || height < MIN_CANVAS_DIM || height > maxHeight) {
    return {
      ok: false,
      error: `canvas dimensions ${width}×${height} out of bounds (${MIN_CANVAS_DIM}..${maxWidth} × ${MIN_CANVAS_DIM}..${maxHeight})`,
    };
  }
  return { ok: true, width, height };
}

/** Compute largest integer zoom in [1, 64] that fits canvasWidth x canvasHeight inside viewport. */
export function computeFitZoom(canvasWidth, canvasHeight, viewportWidth, viewportHeight, padding = 16) {
  const dim = validateCanvasDimensions(
    Number.isFinite(canvasWidth) ? Math.trunc(canvasWidth) : 0,
    Number.isFinite(canvasHeight) ? Math.trunc(canvasHeight) : 0,
    { maxWidth: MAX_CANVAS_DIM, maxHeight: MAX_CANVAS_DIM }
  );
  if (!dim.ok) {
    return MIN_ZOOM;
  }
  const vw = Number.isFinite(viewportWidth) ? Math.max(1, Math.trunc(viewportWidth)) : 1;
  const vh = Number.isFinite(viewportHeight) ? Math.max(1, Math.trunc(viewportHeight)) : 1;
  const pad = Number.isFinite(padding) && padding >= 0 ? Math.trunc(padding) : 0;
  const usableW = vw > pad * 2 ? vw - pad * 2 : vw;
  const usableH = vh > pad * 2 ? vh - pad * 2 : vh;
  const fitX = Math.floor(usableW / dim.width);
  const fitY = Math.floor(usableH / dim.height);
  return clampZoom(Math.min(fitX, fitY));
}

const GHOST_ALPHA = 0.38;

/** Clamp zoom to an integer in [1, 64]. Non-finite inputs fail closed to MIN_ZOOM. */
export function clampZoom(value) {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    return MIN_ZOOM;
  }
  const floored = Math.floor(value);
  if (floored < MIN_ZOOM) {
    return MIN_ZOOM;
  }
  if (floored > MAX_ZOOM) {
    return MAX_ZOOM;
  }
  return floored;
}

/** Step integer zoom up or down cleanly within [1, 64]. */
export function stepZoom(currentZoom, delta) {
  const base = clampZoom(currentZoom);
  const step = typeof delta === "number" && Number.isFinite(delta) ? Math.trunc(delta) : 0;
  return clampZoom(base + step);
}

/** Pixel-grid overlay renders iff integer zoom >= 8x. */
export function shouldDrawPixelGrid(zoom) {
  return clampZoom(zoom) >= GRID_MIN_ZOOM;
}

/** Map viewport-local screen coordinates to integer canvas pixel coordinates.
 * When viewport.tileWrap is enabled, coordinates inside the 3x3 ghost-tile region
 * wrap toroidally modulo (canvasWidth, canvasHeight). */
export function screenToCanvas(screenX, screenY, viewport) {
  const zoom = clampZoom(viewport?.zoom);
  const panX = Number.isFinite(viewport?.panX) ? Math.trunc(viewport.panX) : 0;
  const panY = Number.isFinite(viewport?.panY) ? Math.trunc(viewport.panY) : 0;
  const cw = Number.isInteger(viewport?.canvasWidth) && viewport.canvasWidth > 0 ? viewport.canvasWidth : 0;
  const ch = Number.isInteger(viewport?.canvasHeight) && viewport.canvasHeight > 0 ? viewport.canvasHeight : 0;

  const sx = Number.isFinite(screenX) ? screenX : 0;
  const sy = Number.isFinite(screenY) ? screenY : 0;
  const x = Math.floor((sx - panX) / zoom);
  const y = Math.floor((sy - panY) / zoom);
  if (viewport?.tileWrap && cw > 0 && ch > 0) {
    const inGhostRegion = x >= -cw && x < cw * 2 && y >= -ch && y < ch * 2;
    if (inGhostRegion) {
      return {
        x: ((x % cw) + cw) % cw,
        y: ((y % ch) + ch) % ch,
        inBounds: true,
      };
    }
    return { x, y, inBounds: false };
  }
  const inBounds = x >= 0 && y >= 0 && x < cw && y < ch;
  return { x, y, inBounds };
}

/** Map integer canvas pixel coordinates to top-left screen coordinates. */
export function canvasToScreen(canvasX, canvasY, viewport) {
  const zoom = clampZoom(viewport?.zoom);
  const panX = Number.isFinite(viewport?.panX) ? Math.trunc(viewport.panX) : 0;
  const panY = Number.isFinite(viewport?.panY) ? Math.trunc(viewport.panY) : 0;
  const cx = Number.isFinite(canvasX) ? Math.trunc(canvasX) : 0;
  const cy = Number.isFinite(canvasY) ? Math.trunc(canvasY) : 0;
  return {
    x: panX + cx * zoom,
    y: panY + cy * zoom,
  };
}

/** Compute the 9 integer screen origins for a 3x3 toroidal tile-wrap preview. */
export function tileGhostOrigins(canvasWidth, canvasHeight, zoom, panX, panY) {
  const z = clampZoom(zoom);
  const px = Number.isFinite(panX) && Math.abs(panX) <= 1e9 ? Math.trunc(panX) : 0;
  const py = Number.isFinite(panY) && Math.abs(panY) <= 1e9 ? Math.trunc(panY) : 0;
  const cw = Number.isFinite(canvasWidth) ? Math.max(0, Math.min(MAX_CANVAS_DIM, Math.trunc(canvasWidth))) : 0;
  const ch = Number.isFinite(canvasHeight) ? Math.max(0, Math.min(MAX_CANVAS_DIM, Math.trunc(canvasHeight))) : 0;
  const tileW = cw * z;
  const tileH = ch * z;

  const origins = [];
  for (let ty = -1; ty <= 1; ty += 1) {
    for (let tx = -1; tx <= 1; tx += 1) {
      origins.push({
        tx,
        ty,
        x: px + tx * tileW,
        y: py + ty * tileH,
        isCenter: tx === 0 && ty === 0,
      });
    }
  }
  return origins;
}

/** Clamp a DirtyRect to canvas bounds; returns null when empty or outside canvas. */
export function clampDirtyRect(rect, canvasWidth, canvasHeight) {
  if (!rect || typeof rect !== "object") {
    return null;
  }
  if (!Number.isInteger(canvasWidth) || !Number.isInteger(canvasHeight) || canvasWidth <= 0 || canvasHeight <= 0) {
    return null;
  }
  if (
    !Number.isFinite(rect.x) ||
    !Number.isFinite(rect.y) ||
    !Number.isFinite(rect.w) ||
    !Number.isFinite(rect.h)
  ) {
    return null;
  }
  const rx = Math.trunc(rect.x);
  const ry = Math.trunc(rect.y);
  const rw = Math.trunc(rect.w);
  const rh = Math.trunc(rect.h);
  if (rw <= 0 || rh <= 0) {
    return null;
  }

  const x0 = Math.max(0, rx);
  const y0 = Math.max(0, ry);
  const x1 = Math.min(canvasWidth, rx + rw);
  const y1 = Math.min(canvasHeight, ry + rh);
  if (x1 <= x0 || y1 <= y0) {
    return null;
  }
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/** Blit an RGBA DirtyRect patch into the authoritative framebuffer. Fails closed on truncated patches. */
export function applyDirtyPatch(framebuffer, canvasWidth, canvasHeight, rect, rgbaPatch) {
  if (!(framebuffer instanceof Uint8ClampedArray)) {
    throw new TypeError("framebuffer must be a Uint8ClampedArray");
  }
  if (!(rgbaPatch instanceof Uint8ClampedArray || rgbaPatch instanceof Uint8Array)) {
    throw new TypeError("rgbaPatch must be a Uint8ClampedArray or Uint8Array");
  }
  if (framebuffer.length < canvasWidth * canvasHeight * 4) {
    throw new RangeError("framebuffer too small for canvas dimensions");
  }
  if (!rect || typeof rect !== "object") {
    return 0;
  }

  if (
    !Number.isFinite(rect.x) ||
    !Number.isFinite(rect.y) ||
    !Number.isFinite(rect.w) ||
    !Number.isFinite(rect.h)
  ) {
    return 0;
  }
  const rawX = Math.trunc(rect.x);
  const rawY = Math.trunc(rect.y);
  const rawW = Math.trunc(rect.w);
  const rawH = Math.trunc(rect.h);
  if (rawW <= 0 || rawH <= 0) {
    return 0;
  }
  const expectedBytes = rawW * rawH * 4;
  if (rgbaPatch.length < expectedBytes) {
    throw new RangeError(`dirty patch truncated: need ${expectedBytes} bytes, got ${rgbaPatch.length}`);
  }

  const clamped = clampDirtyRect(rect, canvasWidth, canvasHeight);
  if (!clamped) {
    return 0;
  }

  const srcOffsetX = clamped.x - rawX;
  const srcOffsetY = clamped.y - rawY;

  for (let row = 0; row < clamped.h; row += 1) {
    const srcStart = ((srcOffsetY + row) * rawW + srcOffsetX) * 4;
    const dstStart = ((clamped.y + row) * canvasWidth + clamped.x) * 4;
    framebuffer.set(rgbaPatch.subarray(srcStart, srcStart + clamped.w * 4), dstStart);
  }
  return clamped.w * clamped.h;
}

/** 120 Hz rAF-coalesced Canvas2D renderer with nearest-neighbor scaling, grid, and 3x3 tile preview. */
export function resolveStagePalette(themeVars = {}) {
  const isLight = String(themeVars.colorScheme || "").trim().toLowerCase() === "light";
  const borderAccent = String(themeVars.borderAccent || "").trim();
  const textPrimary = String(themeVars.textPrimary || "").trim();
  const rgbRaw = String(themeVars.borderAccentRgb || "").trim();
  const rgbParts = rgbRaw.split(/[\s,]+/).filter(Boolean);
  const pulseRgb = rgbParts.length === 3 ? rgbParts.join(", ") : isLight ? "37, 99, 235" : "200, 168, 107";

  if (isLight) {
    return Object.freeze({
      checkerA: "#e5eaf0",
      checkerB: "#f8fafc",
      gridLine: "rgba(15, 23, 42, 0.14)",
      frameBorder: borderAccent || "#2563eb",
      shadowColor: "rgba(15, 23, 42, 0.18)",
      pulseFillRgb: pulseRgb,
      pulseStroke: borderAccent || "#2563eb",
      badgeBg: "rgba(248, 250, 252, 0.95)",
      badgeBorder: borderAccent || "#2563eb",
      badgeText: textPrimary || "#0f172a",
      swatchStroke: "rgba(15, 23, 42, 0.35)",
      symmetryGuide: "rgba(37, 99, 235, 0.72)",
    });
  }
  return Object.freeze({
    checkerA: "#1b1d24",
    checkerB: "#232630",
    gridLine: "rgba(255, 255, 255, 0.14)",
    frameBorder: borderAccent || "rgba(200, 168, 107, 0.72)",
    shadowColor: "rgba(0, 0, 0, 0.48)",
    pulseFillRgb: pulseRgb,
    pulseStroke: borderAccent || "#DEC084",
    badgeBg: "rgba(22, 24, 30, 0.92)",
    badgeBorder: borderAccent || "#C8A86B",
    badgeText: textPrimary || "#ECEAE4",
    swatchStroke: "rgba(255, 255, 255, 0.45)",
    symmetryGuide: "rgba(141, 180, 255, 0.78)",
  });
}

export function readDocumentStagePalette() {
  if (typeof document === "undefined" || typeof getComputedStyle !== "function" || !document.documentElement) {
    return resolveStagePalette();
  }
  const style = getComputedStyle(document.documentElement);
  const get = (prop) => (typeof style.getPropertyValue === "function" ? style.getPropertyValue(prop).trim() : "");
  const metaScheme = document.querySelector?.('meta[name="color-scheme"]')?.getAttribute?.("content") || "";
  const colorScheme = get("color-scheme") || metaScheme || "dark";
  return resolveStagePalette({
    colorScheme,
    borderAccent: get("--owo-border-accent"),
    borderAccentRgb: get("--owo-border-accent-rgb"),
    textPrimary: get("--owo-text-primary"),
  });
}

/** Pure-integer cool-blue (prev) / warm-amber (next) tint into dstRgba for onion-skin staging canvas. */
export function tintOnionGhostRgba(srcRgba, dstRgba, role) {
  const isPrev = role !== "next";
  const len = Math.min(srcRgba.length, dstRgba.length) & ~3;
  for (let off = 0; off < len; off += 4) {
    const a = srcRgba[off + 3];
    if (a === 0) {
      dstRgba[off] = 0;
      dstRgba[off + 1] = 0;
      dstRgba[off + 2] = 0;
      dstRgba[off + 3] = 0;
      continue;
    }
    dstRgba[off] = isPrev ? (srcRgba[off] >> 1) : Math.min(255, srcRgba[off] + 40);
    dstRgba[off + 1] = (srcRgba[off + 1] * 3) >> 2;
    dstRgba[off + 2] = isPrev ? Math.min(255, srcRgba[off + 2] + 64) : (srcRgba[off + 2] >> 1);
    dstRgba[off + 3] = a;
  }
}

export class Canvas2DRenderer {
  constructor(options) {
    const opts = options && typeof options === "object" ? options : {};
    this.ctx = opts.ctx || null;
    const limits = normalizeCanvasLimits(opts);
    this.maxCanvasWidth = limits.maxWidth;
    this.maxCanvasHeight = limits.maxHeight;
    const rawW = Number.isFinite(opts.canvasWidth) ? Math.trunc(opts.canvasWidth) : 64;
    const rawH = Number.isFinite(opts.canvasHeight) ? Math.trunc(opts.canvasHeight) : 64;
    this.canvasWidth = Math.max(MIN_CANVAS_DIM, Math.min(this.maxCanvasWidth, rawW));
    this.canvasHeight = Math.max(MIN_CANVAS_DIM, Math.min(this.maxCanvasHeight, rawH));
    this.viewportWidth = Number.isFinite(opts.viewportWidth) && opts.viewportWidth > 0
      ? Math.max(1, Math.trunc(opts.viewportWidth))
      : 512;
    this.viewportHeight = Number.isFinite(opts.viewportHeight) && opts.viewportHeight > 0
      ? Math.max(1, Math.trunc(opts.viewportHeight))
      : 512;
    this.zoom = clampZoom(opts.zoom ?? 4);
    this.tileWrap = Boolean(opts.tileWrap);
    this.panX = Number.isFinite(opts.panX) ? Math.trunc(opts.panX) : this._centerPanX();
    this.panY = Number.isFinite(opts.panY) ? Math.trunc(opts.panY) : this._centerPanY();
    this._panFracX = 0;
    this._panFracY = 0;

    this.framebuffer = new Uint8ClampedArray(this.canvasWidth * this.canvasHeight * 4);
    this.onionOverlays = [];
    this.agentOverlay = null;
    this.selectionMask = null;
    this.selectionPreview = null;
    this.toolPreview = null;
    this.mirrorMode = "none";
    this.pendingDirtyCount = 0;
    this.themePalette = opts.themePalette || readDocumentStagePalette();
    this._rafScheduled = false;
    this._stagingCanvas = null;
    this._stagingCtx = null;
    this._stagingImage = null;
    this._onionCanvas = null;
    this._onionCtx = null;
    this._onionImage = null;
    this._initStaging();
  }

  _centerPanX() {
    return Math.floor((this.viewportWidth - this.canvasWidth * this.zoom) / 2);
  }

  _centerPanY() {
    return Math.floor((this.viewportHeight - this.canvasHeight * this.zoom) / 2);
  }

  _initStaging() {
    if (typeof document !== "undefined" && typeof document.createElement === "function") {
      const stage = document.createElement("canvas");
      stage.width = this.canvasWidth;
      stage.height = this.canvasHeight;
      const sctx = stage.getContext("2d");
      if (sctx && typeof sctx.createImageData === "function") {
        sctx.imageSmoothingEnabled = false;
        this._stagingCanvas = stage;
        this._stagingCtx = sctx;
        this._stagingImage = sctx.createImageData(this.canvasWidth, this.canvasHeight);
        // Share staging backing buffer so applyPatch stays O(dirty_rect) with zero full-frame copies.
        this.framebuffer = this._stagingImage.data;
      }
    }
  }

  refreshThemePalette() {
    this.themePalette = readDocumentStagePalette();
    return this.themePalette;
  }

  viewportState() {
    return {
      zoom: this.zoom,
      panX: this.panX,
      panY: this.panY,
      canvasWidth: this.canvasWidth,
      canvasHeight: this.canvasHeight,
      viewportWidth: this.viewportWidth,
      viewportHeight: this.viewportHeight,
      tileWrap: this.tileWrap,
    };
  }

  setZoom(nextZoom, anchorScreenX, anchorScreenY) {
    const oldZoom = this.zoom;
    const clamped = clampZoom(nextZoom);
    if (clamped === oldZoom) {
      return this.zoom;
    }
    if (Number.isFinite(anchorScreenX) && Number.isFinite(anchorScreenY)) {
      const cx = (anchorScreenX - this.panX) / oldZoom;
      const cy = (anchorScreenY - this.panY) / oldZoom;
      const nextPanX = Math.floor(anchorScreenX - cx * clamped);
      const nextPanY = Math.floor(anchorScreenY - cy * clamped);
      this.zoom = clamped;
      if (Number.isFinite(nextPanX) && Number.isFinite(nextPanY)) {
        this.panX = nextPanX;
        this.panY = nextPanY;
      } else {
        this.panX = this._centerPanX();
        this.panY = this._centerPanY();
      }
    } else {
      this.zoom = clamped;
      this.panX = this._centerPanX();
      this.panY = this._centerPanY();
    }
    this._panFracX = 0;
    this._panFracY = 0;
    return this.zoom;
  }

  centerCanvas() {
    this.panX = this._centerPanX();
    this.panY = this._centerPanY();
    this._panFracX = 0;
    this._panFracY = 0;
  }

  setCanvasDimensionLimits(maxWidth, maxHeight) {
    const limits = normalizeCanvasLimits({ maxWidth, maxHeight });
    this.maxCanvasWidth = limits.maxWidth;
    this.maxCanvasHeight = limits.maxHeight;
    return limits;
  }

  fitAndCenter(padding = 16) {
    this.zoom = computeFitZoom(this.canvasWidth, this.canvasHeight, this.viewportWidth, this.viewportHeight, padding);
    this.centerCanvas();
    return this.zoom;
  }

  /** Resize or recreate the canvas buffer to integer dimensions in 8..=activeMax (fail closed). */
  resizeCanvas(width, height, options = {}) {
    const opts = options && typeof options === "object" ? options : {};
    const limits = {
      maxWidth: opts.maxWidth ?? this.maxCanvasWidth,
      maxHeight: opts.maxHeight ?? this.maxCanvasHeight,
    };
    const check = validateCanvasDimensions(width, height, limits);
    if (!check.ok) {
      return check;
    }
    const preservePixels = opts.preservePixels !== false;
    const oldW = this.canvasWidth;
    const oldH = this.canvasHeight;
    const oldFb = preservePixels ? this.framebuffer : null;

    this.canvasWidth = check.width;
    this.canvasHeight = check.height;
    this.onionOverlays = [];
    this.toolPreview = null;
    this.pendingDirtyCount = 0;
    this._stagingCanvas = null;
    this._stagingCtx = null;
    this._stagingImage = null;
    this._onionCanvas = null;
    this._onionCtx = null;
    this._onionImage = null;
    this.framebuffer = null;
    this._initStaging();
    if (!this.framebuffer) {
      this.framebuffer = new Uint8ClampedArray(this.canvasWidth * this.canvasHeight * 4);
    }

    if (oldFb) {
      const copyW = Math.min(oldW, this.canvasWidth);
      const copyH = Math.min(oldH, this.canvasHeight);
      for (let y = 0; y < copyH; y += 1) {
        const srcStart = y * oldW * 4;
        const dstStart = y * this.canvasWidth * 4;
        this.framebuffer.set(oldFb.subarray(srcStart, srcStart + copyW * 4), dstStart);
      }
      if (this._stagingCtx && this._stagingImage) {
        this._stagingCtx.putImageData(this._stagingImage, 0, 0);
      }
    }

    if (opts.fit !== false) {
      this.fitAndCenter();
    } else {
      this.centerCanvas();
    }
    return { ok: true, width: this.canvasWidth, height: this.canvasHeight };
  }

  resetPanRemainder() {
    this._panFracX = 0;
    this._panFracY = 0;
  }

  panBy(dx, dy) {
    const scaledX = Number.isFinite(dx) && Math.abs(dx) <= 1e9 ? Math.round(dx * PAN_FRAC_SCALE) : 0;
    const scaledY = Number.isFinite(dy) && Math.abs(dy) <= 1e9 ? Math.round(dy * PAN_FRAC_SCALE) : 0;
    const totalX = this._panFracX + scaledX;
    const intX = Math.trunc(totalX / PAN_FRAC_SCALE);
    this._panFracX = totalX - intX * PAN_FRAC_SCALE;
    const totalY = this._panFracY + scaledY;
    const intY = Math.trunc(totalY / PAN_FRAC_SCALE);
    this._panFracY = totalY - intY * PAN_FRAC_SCALE;
    const nextX = Math.trunc(this.panX + intX);
    const nextY = Math.trunc(this.panY + intY);
    if (Number.isFinite(nextX)) {
      this.panX = nextX;
    }
    if (Number.isFinite(nextY)) {
      this.panY = nextY;
    }
  }

  resizeViewport(width, height) {
    this.viewportWidth = Math.max(1, Math.trunc(Number.isFinite(width) ? width : 1));
    this.viewportHeight = Math.max(1, Math.trunc(Number.isFinite(height) ? height : 1));
  }

  setTileWrap(enabled) {
    this.tileWrap = Boolean(enabled);
  }

  setMirrorMode(mode) {
    this.mirrorMode = mode === "x" || mode === "y" || mode === "quad" ? mode : "none";
  }

  setSelectionMask(mask) {
    this.selectionMask = mask && typeof mask.contains === "function" ? mask : null;
  }

  setSelectionPreview(preview) {
    this.selectionPreview = preview && typeof preview === "object" ? preview : null;
  }

  /** Set non-destructive live tool preview overlay ({ pixels: [{ x, y, rgba }] }) without mutating framebuffer. */
  setToolPreview(preview) {
    if (!preview || typeof preview !== "object" || !Array.isArray(preview.pixels) || preview.pixels.length === 0) {
      this.toolPreview = null;
      return;
    }
    this.toolPreview = { pixels: preview.pixels };
  }

  clearToolPreview() {
    this.toolPreview = null;
  }

  /** Set optional onion-skin ghost overlays ([{ rgba, alpha, role }]) drawn beneath active pixels. */
  setOnionOverlays(overlays) {
    if (!Array.isArray(overlays)) {
      this.onionOverlays = [];
      return;
    }
    const expected = this.canvasWidth * this.canvasHeight * 4;
    this.onionOverlays = overlays
      .filter((o) => o && (o.rgba instanceof Uint8ClampedArray || o.rgba instanceof Uint8Array) && o.rgba.length >= expected)
      .map((o) => ({
        rgba: o.rgba,
        alpha: typeof o.alpha === "number" && Number.isFinite(o.alpha) ? Math.max(0.05, Math.min(1, o.alpha)) : 0.35,
        role: o.role === "next" ? "next" : "prev",
      }));
  }

  /** Set optional live-watchable agent overlay ({ cursor, pulses }) drawn above the canvas. */
  setAgentOverlay(overlay) {
    if (!overlay || typeof overlay !== "object") {
      this.agentOverlay = null;
      return;
    }
    this.agentOverlay = {
      cursor: overlay.cursor && typeof overlay.cursor === "object" ? overlay.cursor : null,
      pulses: Array.isArray(overlay.pulses) ? overlay.pulses : [],
    };
  }

  setPixel(x, y, rgba) {
    if (!Number.isInteger(x) || !Number.isInteger(y)) {
      return false;
    }
    if (x < 0 || y < 0 || x >= this.canvasWidth || y >= this.canvasHeight) {
      return false;
    }
    const patch = new Uint8ClampedArray([rgba[0] & 255, rgba[1] & 255, rgba[2] & 255, rgba[3] & 255]);
    this.applyPatch({ x, y, w: 1, h: 1 }, patch);
    return true;
  }

  getPixel(x, y) {
    if (!Number.isInteger(x) || !Number.isInteger(y)) {
      return null;
    }
    if (x < 0 || y < 0 || x >= this.canvasWidth || y >= this.canvasHeight) {
      return null;
    }
    const off = (y * this.canvasWidth + x) * 4;
    return [
      this.framebuffer[off],
      this.framebuffer[off + 1],
      this.framebuffer[off + 2],
      this.framebuffer[off + 3],
    ];
  }

  applyPatch(rect, rgbaPatch) {
    const patched = applyDirtyPatch(this.framebuffer, this.canvasWidth, this.canvasHeight, rect, rgbaPatch);
    if (patched > 0) {
      this.pendingDirtyCount += 1;
      if (this._stagingCtx && this._stagingImage) {
        const clamped = clampDirtyRect(rect, this.canvasWidth, this.canvasHeight);
        if (clamped) {
          this._stagingCtx.putImageData(
            this._stagingImage,
            0,
            0,
            clamped.x,
            clamped.y,
            clamped.w,
            clamped.h
          );
        }
      }
    }
    return patched;
  }

  scheduleRender(rafFn) {
    if (this._rafScheduled) {
      return;
    }
    const schedule =
      typeof rafFn === "function"
        ? rafFn
        : typeof globalThis.requestAnimationFrame === "function"
          ? globalThis.requestAnimationFrame.bind(globalThis)
          : (cb) => cb();
    this._rafScheduled = true;
    schedule(() => {
      this._rafScheduled = false;
      this.renderNow();
    });
  }

  renderNow() {
    const ctx = this.ctx;
    if (!ctx) {
      this.pendingDirtyCount = 0;
      return;
    }

    ctx.imageSmoothingEnabled = false;
    ctx.clearRect(0, 0, this.viewportWidth, this.viewportHeight);

    const drawW = this.canvasWidth * this.zoom;
    const drawH = this.canvasHeight * this.zoom;
    const tiles = this.tileWrap
      ? tileGhostOrigins(this.canvasWidth, this.canvasHeight, this.zoom, this.panX, this.panY)
      : [{ tx: 0, ty: 0, x: this.panX, y: this.panY, isCenter: true }];

    const pal = this.themePalette || resolveStagePalette();

    // Subtle artboard drop shadow beneath the center canvas tile
    ctx.save();
    ctx.shadowColor = pal.shadowColor;
    ctx.shadowBlur = 24;
    ctx.shadowOffsetX = 0;
    ctx.shadowOffsetY = 8;
    ctx.fillStyle = pal.checkerA;
    ctx.fillRect(this.panX, this.panY, drawW, drawH);
    ctx.restore();

    for (const tile of tiles) {
      ctx.save();
      ctx.globalAlpha = tile.isCenter ? 1 : GHOST_ALPHA;
      this._drawCheckerboard(ctx, tile.x, tile.y, drawW, drawH);
      if (tile.isCenter && this.onionOverlays.length > 0) {
        this._drawOnionOverlays(ctx, tile.x, tile.y);
      }
      this._drawFramebufferTile(ctx, tile.x, tile.y, drawW, drawH);
      if (this.toolPreview) {
        this._drawToolPreviewTile(ctx, tile.x, tile.y);
      }
      ctx.restore();
    }

    if (shouldDrawPixelGrid(this.zoom)) {
      this._drawPixelGrid(ctx, this.panX, this.panY, drawW, drawH);
    }

    // Crisp center canvas frame border (theme-aware)
    ctx.save();
    ctx.strokeStyle = pal.frameBorder;
    ctx.lineWidth = 1;
    if (typeof ctx.strokeRect === "function") {
      ctx.strokeRect(this.panX + 0.5, this.panY + 0.5, drawW, drawH);
    }
    ctx.restore();

    if (this.mirrorMode && this.mirrorMode !== "none") {
      this._drawSymmetryGuides(ctx, this.panX, this.panY, drawW, drawH);
    }

    if ((this.selectionMask && this.selectionMask.hasSelection?.()) || this.selectionPreview) {
      this._drawSelectionOverlay(ctx, this.panX, this.panY);
    }

    if (this.agentOverlay) {
      this._drawAgentOverlay(ctx);
    }

    this.pendingDirtyCount = 0;
  }

  _drawAgentOverlay(ctx) {
    const { pulses, cursor } = this.agentOverlay;
    const z = this.zoom;
    const pal = this.themePalette || resolveStagePalette();

    // 1. Subtle theme-aware dirty-rect pulses
    if (Array.isArray(pulses) && pulses.length > 0) {
      ctx.save();
      for (const pulse of pulses) {
        const clamped = clampDirtyRect(pulse?.rect, this.canvasWidth, this.canvasHeight);
        const alpha = typeof pulse?.alpha === "number" && Number.isFinite(pulse.alpha) ? pulse.alpha : 0;
        if (!clamped || alpha <= 0) {
          continue;
        }
        const sx = this.panX + clamped.x * z;
        const sy = this.panY + clamped.y * z;
        const sw = clamped.w * z;
        const sh = clamped.h * z;
        ctx.fillStyle = `rgba(${pal.pulseFillRgb}, ${(alpha * 0.32).toFixed(3)})`;
        ctx.fillRect(sx, sy, sw, sh);
        if (typeof ctx.strokeRect === "function") {
          ctx.save();
          ctx.globalAlpha = Math.min(1, alpha);
          ctx.strokeStyle = pal.pulseStroke;
          ctx.lineWidth = 1.5;
          ctx.strokeRect(sx + 0.5, sy + 0.5, Math.max(1, sw - 1), Math.max(1, sh - 1));
          ctx.restore();
        }
      }
      ctx.restore();
    }

    // 2. Animated agent cursor badge (tool icon, active color swatch, session ID)
    if (cursor && Number.isFinite(cursor.x) && Number.isFinite(cursor.y)) {
      const cx = this.panX + Math.trunc(cursor.x) * z;
      const cy = this.panY + Math.trunc(cursor.y) * z;
      const glyph = typeof cursor.toolGlyph === "string" ? cursor.toolGlyph : "✎";
      const sessionId = typeof cursor.sessionId === "string" ? cursor.sessionId.slice(0, 18) : "agent";
      const colorHex = typeof cursor.colorHex === "string" ? cursor.colorHex : "#C8A86B";
      const label = `${glyph} ${sessionId}`;

      ctx.save();
      // Target pixel reticle
      if (typeof ctx.strokeRect === "function") {
        ctx.strokeStyle = pal.pulseStroke;
        ctx.lineWidth = 1.5;
        ctx.strokeRect(cx + 0.5, cy + 0.5, Math.max(4, z - 1), Math.max(4, z - 1));
      }

      // Floating badge pill anchored to cursor (set font before measuring text)
      ctx.font = "11px monospace";
      const badgeH = 20;
      const textW = typeof ctx.measureText === "function" ? Math.ceil(ctx.measureText(label).width) : label.length * 7;
      const badgeW = 24 + textW + 10;
      const bx = Math.max(4, Math.min(this.viewportWidth - badgeW - 4, cx + z + 4));
      const by = Math.max(4, Math.min(this.viewportHeight - badgeH - 4, cy - badgeH - 2));

      ctx.fillStyle = pal.badgeBg;
      ctx.fillRect(bx, by, badgeW, badgeH);
      if (typeof ctx.strokeRect === "function") {
        ctx.strokeStyle = pal.badgeBorder;
        ctx.lineWidth = 1;
        ctx.strokeRect(bx + 0.5, by + 0.5, badgeW - 1, badgeH - 1);
      }

      // Active color swatch chip inside badge
      ctx.fillStyle = colorHex;
      ctx.fillRect(bx + 5, by + 5, 10, 10);
      if (typeof ctx.strokeRect === "function") {
        ctx.strokeStyle = pal.swatchStroke;
        ctx.lineWidth = 1;
        ctx.strokeRect(bx + 5.5, by + 5.5, 9, 9);
      }

      if (typeof ctx.fillText === "function") {
        ctx.fillStyle = pal.badgeText;
        ctx.textBaseline = "middle";
        ctx.fillText(label, bx + 20, by + 10);
      }
      ctx.restore();
    }
  }

  _drawCheckerboard(ctx, originX, originY, drawW, drawH) {
    const pal = this.themePalette || resolveStagePalette();
    ctx.fillStyle = pal.checkerA;
    ctx.fillRect(originX, originY, drawW, drawH);
    const cell = Math.max(4, this.zoom);
    const startX = Math.max(0, Math.floor(-originX / cell) * cell);
    const startY = Math.max(0, Math.floor(-originY / cell) * cell);
    const endX = Math.min(drawW, this.viewportWidth - originX);
    const endY = Math.min(drawH, this.viewportHeight - originY);
    ctx.fillStyle = pal.checkerB;
    for (let y = startY; y < endY; y += cell) {
      for (let x = startX; x < endX; x += cell) {
        if ((((x / cell) | 0) + ((y / cell) | 0)) % 2 === 0) {
          ctx.fillRect(originX + x, originY + y, Math.min(cell, drawW - x), Math.min(cell, drawH - y));
        }
      }
    }
  }

  _ensureOnionStaging() {
    if (
      this._onionCanvas &&
      this._onionCtx &&
      this._onionImage &&
      this._onionCanvas.width === this.canvasWidth &&
      this._onionCanvas.height === this.canvasHeight
    ) {
      return true;
    }
    if (typeof document !== "undefined" && typeof document.createElement === "function") {
      const stage = document.createElement("canvas");
      stage.width = this.canvasWidth;
      stage.height = this.canvasHeight;
      const sctx = stage.getContext("2d");
      if (sctx && typeof sctx.createImageData === "function" && typeof sctx.putImageData === "function") {
        sctx.imageSmoothingEnabled = false;
        this._onionCanvas = stage;
        this._onionCtx = sctx;
        this._onionImage = sctx.createImageData(this.canvasWidth, this.canvasHeight);
        return true;
      }
    }
    return false;
  }

  _drawOnionOverlays(ctx, originX, originY) {
    const z = this.zoom;
    const drawW = this.canvasWidth * z;
    const drawH = this.canvasHeight * z;
    if (typeof ctx.drawImage === "function" && this._ensureOnionStaging()) {
      for (const overlay of this.onionOverlays) {
        tintOnionGhostRgba(overlay.rgba, this._onionImage.data, overlay.role);
        this._onionCtx.putImageData(this._onionImage, 0, 0);
        ctx.save();
        ctx.imageSmoothingEnabled = false;
        ctx.globalAlpha = overlay.alpha;
        ctx.drawImage(this._onionCanvas, originX, originY, drawW, drawH);
        ctx.restore();
      }
      return;
    }
    for (const overlay of this.onionOverlays) {
      ctx.save();
      ctx.globalAlpha = overlay.alpha;
      const buf = overlay.rgba;
      for (let y = 0; y < this.canvasHeight; y += 1) {
        for (let x = 0; x < this.canvasWidth; x += 1) {
          const off = (y * this.canvasWidth + x) * 4;
          const a = buf[off + 3];
          if (a === 0) {
            continue;
          }
          // Tint prev ghosts cool-blue and next ghosts warm-amber so motion direction reads clearly.
          const r = overlay.role === "prev" ? (buf[off] >> 1) : Math.min(255, buf[off] + 40);
          const g = (buf[off + 1] * 3) >> 2;
          const b = overlay.role === "prev" ? Math.min(255, buf[off + 2] + 64) : (buf[off + 2] >> 1);
          ctx.fillStyle = `rgba(${r},${g},${b},${(a / 255).toFixed(3)})`;
          ctx.fillRect(originX + x * z, originY + y * z, z, z);
        }
      }
      ctx.restore();
    }
  }

  _drawFramebufferTile(ctx, originX, originY, drawW, drawH) {
    if (this._stagingCanvas && typeof ctx.drawImage === "function") {
      ctx.imageSmoothingEnabled = false;
      ctx.drawImage(this._stagingCanvas, originX, originY, drawW, drawH);
      return;
    }
    const z = this.zoom;
    const fb = this.framebuffer;
    for (let y = 0; y < this.canvasHeight; y += 1) {
      for (let x = 0; x < this.canvasWidth; x += 1) {
        const off = (y * this.canvasWidth + x) * 4;
        const a = fb[off + 3];
        if (a === 0) {
          continue;
        }
        ctx.fillStyle = `rgba(${fb[off]},${fb[off + 1]},${fb[off + 2]},${(a / 255).toFixed(3)})`;
        ctx.fillRect(originX + x * z, originY + y * z, z, z);
      }
    }
  }

  _drawToolPreviewTile(ctx, originX, originY) {
    const preview = this.toolPreview;
    if (!preview || !Array.isArray(preview.pixels) || preview.pixels.length === 0) {
      return;
    }
    const z = this.zoom;
    for (const item of preview.pixels) {
      if (!item || !Number.isInteger(item.x) || !Number.isInteger(item.y) || !Array.isArray(item.rgba)) {
        continue;
      }
      if (item.x < 0 || item.y < 0 || item.x >= this.canvasWidth || item.y >= this.canvasHeight) {
        continue;
      }
      const a = item.rgba[3] & 255;
      if (a === 0) {
        continue;
      }
      ctx.fillStyle = `rgba(${item.rgba[0] & 255},${item.rgba[1] & 255},${item.rgba[2] & 255},${(a / 255).toFixed(3)})`;
      ctx.fillRect(originX + item.x * z, originY + item.y * z, z, z);
    }
  }

  _drawPixelGrid(ctx, originX, originY, drawW, drawH) {
    const z = this.zoom;
    if (
      originX + drawW < 0 ||
      originX > this.viewportWidth ||
      originY + drawH < 0 ||
      originY > this.viewportHeight
    ) {
      return;
    }
    const xStart = Math.max(0, Math.ceil(-originX / z));
    const xEnd = Math.min(this.canvasWidth, Math.floor((this.viewportWidth - originX) / z));
    const yStart = Math.max(0, Math.ceil(-originY / z));
    const yEnd = Math.min(this.canvasHeight, Math.floor((this.viewportHeight - originY) / z));
    if (xStart > xEnd && yStart > yEnd) {
      return;
    }
    const clipX0 = Math.max(0, originX);
    const clipX1 = Math.min(this.viewportWidth, originX + drawW);
    const clipY0 = Math.max(0, originY);
    const clipY1 = Math.min(this.viewportHeight, originY + drawH);
    const pal = this.themePalette || resolveStagePalette();
    ctx.save();
    ctx.strokeStyle = pal.gridLine;
    ctx.lineWidth = 1;
    ctx.beginPath();
    for (let x = xStart; x <= xEnd; x += 1) {
      const gx = originX + x * z + 0.5;
      ctx.moveTo(gx, clipY0);
      ctx.lineTo(gx, clipY1);
    }
    for (let y = yStart; y <= yEnd; y += 1) {
      const gy = originY + y * z + 0.5;
      ctx.moveTo(clipX0, gy);
      ctx.lineTo(clipX1, gy);
    }
    ctx.stroke();
    ctx.restore();
  }

  _drawSymmetryGuides(ctx, originX, originY, drawW, drawH) {
    const pal = this.themePalette || resolveStagePalette();
    ctx.save();
    ctx.strokeStyle = pal.symmetryGuide;
    ctx.lineWidth = 1;
    if (typeof ctx.setLineDash === "function") {
      ctx.setLineDash([5, 3]);
    }
    ctx.beginPath();
    if (this.mirrorMode === "x" || this.mirrorMode === "quad") {
      const midX = originX + Math.floor(drawW / 2) + 0.5;
      ctx.moveTo(midX, originY);
      ctx.lineTo(midX, originY + drawH);
    }
    if (this.mirrorMode === "y" || this.mirrorMode === "quad") {
      const midY = originY + Math.floor(drawH / 2) + 0.5;
      ctx.moveTo(originX, midY);
      ctx.lineTo(originX + drawW, midY);
    }
    ctx.stroke();
    ctx.restore();
  }

  _drawSelectionOverlay(ctx, originX, originY) {
    const z = this.zoom;
    const strokeAntsPath = (traceFn) => {
      ctx.save();
      ctx.lineWidth = 1;
      ctx.beginPath();
      traceFn();
      ctx.strokeStyle = "rgba(14, 16, 22, 0.9)";
      if (typeof ctx.setLineDash === "function") {
        ctx.setLineDash([]);
      }
      ctx.stroke();

      ctx.strokeStyle = "#F4F1E8";
      if (typeof ctx.setLineDash === "function") {
        ctx.setLineDash([4, 4]);
      }
      ctx.stroke();
      ctx.restore();
    };

    const mask = this.selectionMask;
    const maskBounds = mask && mask.hasSelection?.() ? mask.bounds?.() : null;
    if (maskBounds) {
      const xStart = Math.max(0, maskBounds.x);
      const yStart = Math.max(0, maskBounds.y);
      const xEnd = Math.min(this.canvasWidth, mask.width, maskBounds.x + maskBounds.w);
      const yEnd = Math.min(this.canvasHeight, mask.height, maskBounds.y + maskBounds.h);
      const maxX = Math.min(this.canvasWidth, mask.width) - 1;
      const maxY = Math.min(this.canvasHeight, mask.height) - 1;
      strokeAntsPath(() => {
        for (let y = yStart; y < yEnd; y += 1) {
          for (let x = xStart; x < xEnd; x += 1) {
            if (!mask.contains(x, y)) {
              continue;
            }
            const sx0 = originX + x * z + 0.5;
            const sy0 = originY + y * z + 0.5;
            const sx1 = originX + (x + 1) * z + 0.5;
            const sy1 = originY + (y + 1) * z + 0.5;
            if (y === 0 || !mask.contains(x, y - 1)) {
              ctx.moveTo(sx0, sy0);
              ctx.lineTo(sx1, sy0);
            }
            if (y === maxY || !mask.contains(x, y + 1)) {
              ctx.moveTo(sx0, sy1);
              ctx.lineTo(sx1, sy1);
            }
            if (x === 0 || !mask.contains(x - 1, y)) {
              ctx.moveTo(sx0, sy0);
              ctx.lineTo(sx0, sy1);
            }
            if (x === maxX || !mask.contains(x + 1, y)) {
              ctx.moveTo(sx1, sy0);
              ctx.lineTo(sx1, sy1);
            }
          }
        }
      });
    }

    const preview = this.selectionPreview;
    if (preview && preview.kind === "rect") {
      const x0 = Math.min(preview.x0, preview.x1);
      const y0 = Math.min(preview.y0, preview.y1);
      const x1 = Math.max(preview.x0, preview.x1) + 1;
      const y1 = Math.max(preview.y0, preview.y1) + 1;
      const sx = originX + x0 * z + 0.5;
      const sy = originY + y0 * z + 0.5;
      const sw = (x1 - x0) * z;
      const sh = (y1 - y0) * z;
      strokeAntsPath(() => {
        ctx.rect(sx, sy, sw, sh);
      });
    } else if (preview && preview.kind === "lasso" && Array.isArray(preview.vertices) && preview.vertices.length >= 2) {
      strokeAntsPath(() => {
        const first = preview.vertices[0];
        ctx.moveTo(originX + first[0] * z + Math.floor(z / 2) + 0.5, originY + first[1] * z + Math.floor(z / 2) + 0.5);
        for (let i = 1; i < preview.vertices.length; i += 1) {
          const v = preview.vertices[i];
          ctx.lineTo(originX + v[0] * z + Math.floor(z / 2) + 0.5, originY + v[1] * z + Math.floor(z / 2) + 0.5);
        }
      });
    }
  }
}
