import test from "node:test";
import assert from "node:assert/strict";

import {
  MIN_ZOOM,
  MAX_ZOOM,
  GRID_MIN_ZOOM,
  MIN_CANVAS_DIM,
  DEFAULT_MAX_CANVAS_DIM,
  MAX_CANVAS_DIM,
  CANVAS_PRESETS,
  normalizeCanvasLimits,
  validateCanvasDimensions,
  computeFitZoom,
  clampZoom,
  stepZoom,
  shouldDrawPixelGrid,
  screenToCanvas,
  canvasToScreen,
  tileGhostOrigins,
  clampDirtyRect,
  applyDirtyPatch,
  resolveStagePalette,
  tintOnionGhostRgba,
} from "../ui/viewport.js";

import {
  MAX_BRUSH_SIZE,
  MIRROR_MODES,
  DITHER_MODES,
  wrapCoord,
  normalizeMirrorMode,
  normalizeDitherMode,
  normalizeBrushSize,
  normalizeShapeMode,
  normalizeFillConnectivity,
  bayerThreshold,
  sampleDitherColor,
  expandMirrorPoints,
  rasterizeLine,
  pixelPerfectStroke,
  stampBrush,
  rasterizeRect,
  rasterizeEllipse,
  floodFillCoords,
  floodFillCel,
  SelectionMask,
} from "../ui/selection.js";

test("viewport zoom, grid culling, and integer coordinate round-trip", () => {
  assert.equal(clampZoom(0), MIN_ZOOM);
  assert.equal(clampZoom(999), MAX_ZOOM);
  assert.equal(clampZoom(4.9), 4);
  assert.equal(stepZoom(4, 1), 5);
  assert.equal(stepZoom(MIN_ZOOM, -1), MIN_ZOOM);
  assert.equal(stepZoom(MAX_ZOOM, 1), MAX_ZOOM);

  assert.equal(shouldDrawPixelGrid(GRID_MIN_ZOOM - 1), false);
  assert.equal(shouldDrawPixelGrid(GRID_MIN_ZOOM), true);

  const vp = { zoom: 8, panX: 32, panY: 16, canvasWidth: 32, canvasHeight: 32, tileWrap: false };
  const s = canvasToScreen(5, 7, vp);
  assert.deepEqual(s, { x: 32 + 40, y: 16 + 56 });
  assert.deepEqual(screenToCanvas(s.x + 3, s.y + 4, vp), { x: 5, y: 7, inBounds: true });
  assert.equal(screenToCanvas(0, 0, vp).inBounds, false);

  const wrapped = screenToCanvas(32 - 8, 16 - 8, { ...vp, tileWrap: true });
  assert.deepEqual({ x: wrapped.x, y: wrapped.y }, { x: 31, y: 31 });

  const fit = computeFitZoom(64, 32, 600, 400, 16);
  assert.ok(Number.isInteger(fit) && fit >= MIN_ZOOM && fit <= MAX_ZOOM);

  const ghosts = tileGhostOrigins(16, 16, 4, 10, 20);
  assert.equal(ghosts.length, 9);
});

test("viewport canvas dimension validation, presets, dirty patches, and stage palette", () => {
  assert.ok(CANVAS_PRESETS.length >= 4);
  const limits = normalizeCanvasLimits({ maxWidth: 512, maxHeight: 256 });
  assert.equal(limits.maxWidth, 512);
  assert.equal(limits.maxHeight, 256);

  assert.equal(validateCanvasDimensions(160, 18).ok, true);
  assert.equal(validateCanvasDimensions(MIN_CANVAS_DIM - 1, 16).ok, false);
  assert.equal(validateCanvasDimensions(DEFAULT_MAX_CANVAS_DIM + 1, 16).ok, false);
  assert.equal(validateCanvasDimensions(MAX_CANVAS_DIM + 1, 16, { maxWidth: 4096, maxHeight: 4096 }).ok, false);

  const clamped = clampDirtyRect({ x: -2, y: 2, w: 6, h: 10 }, 4, 8);
  assert.deepEqual(clamped, { x: 0, y: 2, w: 4, h: 6 });
  assert.equal(clampDirtyRect({ x: 10, y: 10, w: 2, h: 2 }, 4, 4), null);

  const fb = new Uint8ClampedArray(4 * 4 * 4);
  const patch = new Uint8ClampedArray([255, 0, 128, 255, 10, 20, 30, 255]);
  const applied = applyDirtyPatch(fb, 4, 4, { x: 1, y: 2, w: 2, h: 1 }, patch);
  assert.equal(applied, 2);
  const idx = (2 * 4 + 1) * 4;
  assert.deepEqual(Array.from(fb.slice(idx, idx + 8)), [255, 0, 128, 255, 10, 20, 30, 255]);

  const pal = resolveStagePalette({});
  assert.ok(typeof pal.checkerA === "string" && pal.checkerA.length > 0);
  assert.ok(typeof pal.frameBorder === "string" && pal.frameBorder.length > 0);
  const dst = new Uint8ClampedArray(4);
  tintOnionGhostRgba(new Uint8ClampedArray([200, 100, 50, 255]), dst, "prev");
  assert.equal(dst[3], 255);
});

test("selection symmetry, Bayer dithering, Bresenham, pixel-perfect, shapes, and brush stamps", () => {
  assert.deepEqual(MIRROR_MODES, ["none", "x", "y", "quad"]);
  assert.deepEqual(DITHER_MODES, ["none", "bayer2x2", "bayer4x4", "bayer8x8"]);
  assert.equal(wrapCoord(-1, 16), 15);
  assert.equal(normalizeMirrorMode("quad"), "quad");
  assert.equal(normalizeMirrorMode("bogus"), "none");
  assert.equal(normalizeDitherMode("bayer4x4"), "bayer4x4");
  assert.equal(normalizeBrushSize(999), MAX_BRUSH_SIZE);
  assert.equal(normalizeBrushSize(0), 1);
  assert.equal(normalizeShapeMode("filled"), "filled");
  assert.equal(normalizeFillConnectivity("8"), 8);

  const t = bayerThreshold("bayer4x4", 1, 2);
  assert.ok(Number.isInteger(t.threshold) && t.threshold >= 0 && t.threshold < t.levels);
  assert.equal(t.levels, 16);
  const c = sampleDitherColor(0, 0, "bayer2x2", [255, 0, 0, 255], [0, 0, 255, 255], 128);
  assert.equal(c.length, 4);

  const quadPts = expandMirrorPoints(1, 2, 16, 16, "quad", false);
  assert.equal(quadPts.length, 4);

  const line = rasterizeLine(0, 0, 4, 2);
  assert.deepEqual(line[0], [0, 0]);
  assert.deepEqual(line[line.length - 1], [4, 2]);
  assert.equal(line.length, 5);

  // L-shaped corner pixel should be stripped by pixelPerfectStroke
  const pp = pixelPerfectStroke([
    [0, 0],
    [1, 0],
    [1, 1],
    [2, 1],
  ]);
  assert.ok(pp.length < 4);

  assert.equal(stampBrush(5, 5, 1).length, 1);
  assert.equal(stampBrush(5, 5, 3).length, 9);
  assert.ok(rasterizeRect(1, 1, 4, 4, "outline").length === 12);
  assert.ok(rasterizeRect(1, 1, 4, 4, "filled").length === 16);
  assert.ok(rasterizeEllipse(2, 2, 8, 6, "filled").length > rasterizeEllipse(2, 2, 8, 6, "outline").length);
});

test("SelectionMask rect/lasso/magic-wand/combine and floodFillCel clipping", () => {
  const mask = new SelectionMask(8, 8);
  assert.equal(mask.hasSelection(), false);
  mask.setRect(1, 1, 3, 3);
  assert.equal(mask.hasSelection(), true);
  assert.equal(mask.contains(2, 2), true);
  assert.equal(mask.contains(0, 0), false);
  assert.deepEqual(mask.bounds(), { x: 1, y: 1, w: 3, h: 3 });

  const other = new SelectionMask(8, 8);
  other.setRect(2, 2, 4, 4);
  mask.combine(other, "intersect");
  assert.deepEqual(mask.bounds(), { x: 2, y: 2, w: 2, h: 2 });

  mask.invert();
  assert.equal(mask.contains(2, 2), false);
  assert.equal(mask.contains(0, 0), true);
  mask.clear();
  assert.equal(mask.hasSelection(), false);

  mask.setLasso([
    { x: 1, y: 1 },
    { x: 6, y: 1 },
    { x: 6, y: 6 },
    { x: 1, y: 6 },
  ]);
  assert.equal(mask.contains(3, 3), true);

  // Flood fill & magic wand on 4x4 cel with a vertical wall at x=2
  const cel = new Uint8ClampedArray(4 * 4 * 4);
  for (let y = 0; y < 4; y++) {
    const idx = (y * 4 + 2) * 4;
    cel.set([255, 0, 0, 255], idx);
  }
  const coords = floodFillCoords(cel, 4, 4, 0, 0, { connectivity: "4" });
  assert.equal(coords.length, 8);

  const wand = new SelectionMask(4, 4);
  wand.setMagicWand(cel, 0, 0);
  assert.equal(wand.contains(1, 3), true);
  assert.equal(wand.contains(3, 0), false);

  // Selection clipping: restrict flood fill to a strict 2x2 subset of the 2x4 fillable region
  const clipMask = new SelectionMask(4, 4);
  clipMask.setRect(0, 0, 1, 1);
  const filled = floodFillCel(cel, 4, 4, 0, 0, [0, 255, 0, 255], { selection: clipMask });
  assert.equal(filled.changed, 4);
  assert.equal(filled.coords.length, 4);
  assert.deepEqual(Array.from(cel.slice(0, 4)), [0, 255, 0, 255]);
  assert.deepEqual(Array.from(cel.slice((2 * 4 + 0) * 4, (2 * 4 + 0) * 4 + 4)), [0, 0, 0, 0]);
  assert.deepEqual(Array.from(cel.slice(3 * 4, 3 * 4 + 4)), [0, 0, 0, 0]);
});
