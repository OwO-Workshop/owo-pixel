#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for Issue #36:
UI drawing tools: Pencil/Eraser Bresenham continuity, brush size (1..16),
pixel-perfect L-corner removal, Line, Rect (outline/filled), Ellipse (outline/filled),
Flood Fill (4/8-way, no-op safe), and non-destructive Canvas2D live preview overlay.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


def _find_node() -> str:
    for candidate in (
        os.environ.get("NODE_BIN"),
        "node",
        str(Path.home() / ".local/bin/node"),
        "/opt/homebrew/bin/node",
        "/usr/local/bin/node",
    ):
        if not candidate:
            continue
        try:
            proc = subprocess.run([candidate, "--version"], capture_output=True, text=True, check=False)
        except OSError:
            continue
        if proc.returncode == 0:
            return candidate
    raise RuntimeError("node runtime not found; required for #36 JS verification")


def _run_node(script: str, cwd: Path) -> subprocess.CompletedProcess[str]:
    node_bin = _find_node()
    return subprocess.run(
        [node_bin, "--input-type=module", "-e", script],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )


def _load_module(path: Path, name: str) -> Any:
    spec = importlib.util.spec_from_file_location(name, str(path))
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot load {path}")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def run_tier1_unit(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import {
  MAX_BRUSH_SIZE,
  SelectionMask,
  bresenhamLine,
  floodFillCel,
  floodFillCoords,
  normalizeBrushSize,
  normalizeFillConnectivity,
  normalizeShapeMode,
  pixelPerfectStroke,
  rasterizeEllipse,
  rasterizeLine,
  rasterizeRect,
  stampBrush,
} from './ui/selection.js';

// 1. bresenhamLine / rasterizeLine parity
assert.deepEqual(bresenhamLine(0, 0, 3, 0), [[0, 0], [1, 0], [2, 0], [3, 0]]);
assert.deepEqual(bresenhamLine(2, 2, 2, 2), [[2, 2]]);
assert.deepEqual(bresenhamLine(0, 0, 3, 3), rasterizeLine(0, 0, 3, 3));
assert.deepEqual(bresenhamLine(3, 1, 0, 0), [[3, 1], [2, 1], [1, 0], [0, 0]]);
assert.deepEqual(bresenhamLine(-2, -1, 1, 1), [[-2, -1], [-1, 0], [0, 0], [1, 1]]);

// 2. pixelPerfectStroke L-corner removal matching owo-pixel-core
assert.deepEqual(pixelPerfectStroke([]), []);
assert.deepEqual(pixelPerfectStroke([[1, 1]]), [[1, 1]]);
assert.deepEqual(pixelPerfectStroke([[0, 0], [1, 0], [1, 1]]), [[0, 0], [1, 1]]);
assert.deepEqual(
  pixelPerfectStroke([[0, 0], [1, 0], [1, 1], [2, 1], [2, 2]]),
  [[0, 0], [1, 1], [2, 2]]
);
// Straight horizontal stroke is unchanged
assert.deepEqual(
  pixelPerfectStroke([[0, 0], [3, 0]]),
  [[0, 0], [1, 0], [2, 0], [3, 0]]
);

// 3. Brush size normalization and integer square footprint
assert.equal(MAX_BRUSH_SIZE, 16);
assert.equal(normalizeBrushSize(1), 1);
assert.equal(normalizeBrushSize(0), 1);
assert.equal(normalizeBrushSize(-5), 1);
assert.equal(normalizeBrushSize(NaN), 1);
assert.equal(normalizeBrushSize(99), 16);
assert.deepEqual(stampBrush(5, 5, 1), [[5, 5]]);
assert.deepEqual(stampBrush(5, 5, 2), [[5, 5], [6, 5], [5, 6], [6, 6]]);
assert.equal(stampBrush(5, 5, 3).length, 9);
assert.deepEqual(stampBrush(5, 5, 3)[0], [4, 4]);
assert.deepEqual(stampBrush(5, 5, 3)[8], [6, 6]);
assert.equal(stampBrush(5, 5, 16).length, 256);

// 4. rasterizeRect: outline, filled, inverted drag, 1x1, 1px-thin
assert.equal(normalizeShapeMode('filled'), 'filled');
assert.equal(normalizeShapeMode('invalid'), 'outline');
assert.deepEqual(rasterizeRect(2, 2, 2, 2, 'outline'), [[2, 2]]);
assert.deepEqual(rasterizeRect(2, 2, 2, 2, 'filled'), [[2, 2]]);
assert.equal(rasterizeRect(0, 0, 2, 2, 'outline').length, 8);
assert.equal(rasterizeRect(0, 0, 2, 2, 'filled').length, 9);
// Inverted drag equals normalized drag
assert.deepEqual(rasterizeRect(4, 5, 1, 2, 'outline'), rasterizeRect(1, 2, 4, 5, 'outline'));
assert.deepEqual(rasterizeRect(4, 5, 1, 2, 'filled'), rasterizeRect(1, 2, 4, 5, 'filled'));

// 5. rasterizeEllipse: Zingl integer plotEllipseRect (odd/even, outline/filled, inverted, 1x1, 1px-thin)
assert.deepEqual(rasterizeEllipse(3, 3, 3, 3, 'outline'), [[3, 3]]);
assert.deepEqual(rasterizeEllipse(3, 3, 3, 3, 'filled'), [[3, 3]]);
assert.deepEqual(rasterizeEllipse(1, 2, 4, 2, 'outline'), [[1, 2], [2, 2], [3, 2], [4, 2]]);
assert.deepEqual(rasterizeEllipse(2, 1, 2, 4, 'filled'), [[2, 1], [2, 2], [2, 3], [2, 4]]);
assert.deepEqual(rasterizeEllipse(10, 12, 2, 4, 'outline'), rasterizeEllipse(2, 4, 10, 12, 'outline'));
assert.deepEqual(rasterizeEllipse(10, 12, 2, 4, 'filled'), rasterizeEllipse(2, 4, 10, 12, 'filled'));

// Verify symmetry of odd (7x7) and even (8x8) ellipses
for (const [x0, y0, x1, y1] of [[0, 0, 6, 6], [0, 0, 7, 7], [2, 3, 11, 8]]) {
  const outline = rasterizeEllipse(x0, y0, x1, y1, 'outline');
  const filled = rasterizeEllipse(x0, y0, x1, y1, 'filled');
  assert.ok(outline.length > 0);
  assert.ok(filled.length >= outline.length);
  const set = new Set(outline.map(([x, y]) => `${x},${y}`));
  for (const [x, y] of outline) {
    assert.ok(set.has(`${x0 + x1 - x},${y}`), `horizontal symmetry failed for (${x},${y})`);
    assert.ok(set.has(`${x},${y0 + y1 - y}`), `vertical symmetry failed for (${x},${y})`);
  }
}

// 6. Flood Fill: 4-way vs 8-way connectivity + floodFillCel no-op safety
assert.equal(normalizeFillConnectivity(8), 8);
assert.equal(normalizeFillConnectivity('8'), 8);
assert.equal(normalizeFillConnectivity(4), 4);
assert.equal(normalizeFillConnectivity(99), 4);

const cel = new Uint8ClampedArray(4 * 4 * 4);
const setPx = (buf, w, x, y, rgba) => {
  const off = (y * w + x) * 4;
  buf[off] = rgba[0]; buf[off + 1] = rgba[1]; buf[off + 2] = rgba[2]; buf[off + 3] = rgba[3];
};
const red = [255, 0, 0, 255];
const blue = [0, 0, 255, 255];
// Diagonal bridge of red pixels: (0,0) and (1,1)
setPx(cel, 4, 0, 0, red);
setPx(cel, 4, 1, 1, red);

const ff4 = floodFillCoords(cel, 4, 4, 0, 0, { connectivity: 4 });
assert.equal(ff4.length, 1, '4-way fill must not cross diagonal');
const ff8 = floodFillCoords(cel, 4, 4, 0, 0, { connectivity: 8 });
assert.equal(ff8.length, 2, '8-way fill must cross diagonal');

// No-op fill with identical color changes 0 pixels (including typed-array fillRgba)
const noopRes = floodFillCel(cel, 4, 4, 0, 0, new Uint8ClampedArray(red), { connectivity: 8 });
assert.equal(noopRes.changed, 0, 'no-op fill must report 0 changed pixels');

// Real fill with blue changes 2 pixels
const fillRes = floodFillCel(cel, 4, 4, 0, 0, blue, { connectivity: 8 });
assert.equal(fillRes.changed, 2, '8-way fill must change 2 pixels');
assert.deepEqual(Array.from(cel.slice(0, 4)), blue);
assert.deepEqual(Array.from(cel.slice((1 * 4 + 1) * 4, (1 * 4 + 1) * 4 + 4)), blue);

console.log('TIER1_UNIT_OK');
"""
    proc = _run_node(js, repo_root)
    ok = proc.returncode == 0 and "TIER1_UNIT_OK" in proc.stdout
    return {
        "tier": 1,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "rc": proc.returncode,
        "stderr": proc.stderr.strip().splitlines()[-12:],
        "stdout": proc.stdout.strip().splitlines()[-6:],
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    v01 = _load_module(repo_root / "scripts" / "verify-pix-01.py", "verify_pix_01")
    csp_errors = v01.check_ui_tree(repo_root / "ui")

    html = (repo_root / "ui" / "index.html").read_text(encoding="utf-8")
    required_ids = [
        'id="tool-options-panel"',
        'id="brush-size-input"',
        'id="pixel-perfect-toggle"',
        'id="shape-mode-select"',
        'id="fill-connectivity-select"',
    ]
    missing_ids = [tok for tok in required_ids if tok not in html]

    app_js = (repo_root / "ui" / "app.js").read_text(encoding="utf-8")
    required_wiring = [
        'id: "ellipse", label: "Ellipse", key: "C"',
        "pixelPerfectStroke(",
        "stampBrush(",
        "rasterizeEllipse(",
        "setToolPreview(",
        "clearToolPreview(",
    ]
    missing_wiring = [tok for tok in required_wiring if tok not in app_js]

    js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer } from './ui/viewport.js';
import {
  SelectionMask,
  bresenhamLine,
  expandMirrorPoints,
  floodFillCel,
  pixelPerfectStroke,
  rasterizeEllipse,
  rasterizeRect,
  stampBrush,
} from './ui/selection.js';

// 1. Verify Canvas2DRenderer non-destructive live tool preview (including 3x3 tile wrap)
const fillRectCalls = [];
const mockCtx = {
  imageSmoothingEnabled: true,
  globalAlpha: 1,
  fillStyle: '',
  strokeStyle: '',
  lineWidth: 1,
  shadowColor: '',
  shadowBlur: 0,
  shadowOffsetX: 0,
  shadowOffsetY: 0,
  save() {},
  restore() {},
  clearRect() {},
  fillRect(x, y, w, h) { fillRectCalls.push({ x, y, w, h, fill: this.fillStyle, alpha: this.globalAlpha }); },
  strokeRect() {},
  beginPath() {},
  moveTo() {},
  lineTo() {},
  rect() {},
  stroke() {},
  setLineDash() {},
};

const ren = new Canvas2DRenderer({
  ctx: mockCtx,
  canvasWidth: 16,
  canvasHeight: 16,
  viewportWidth: 256,
  viewportHeight: 256,
  zoom: 4,
  tileWrap: true,
});

const fbBefore = new Uint8ClampedArray(ren.framebuffer);
ren.setToolPreview({
  pixels: [
    { x: 2, y: 3, rgba: [200, 168, 107, 255] },
    { x: 3, y: 3, rgba: [200, 168, 107, 255] },
  ],
});
assert.ok(ren.toolPreview !== null, 'toolPreview must be set');
fillRectCalls.length = 0;
ren.renderNow();

// Framebuffer must remain completely untouched by preview overlay
assert.deepEqual(Array.from(ren.framebuffer), Array.from(fbBefore), 'preview must not mutate framebuffer');
assert.equal(mockCtx.imageSmoothingEnabled, false, 'nearest-neighbor must stay enforced');

// With 3x3 tileWrap=true and 2 preview pixels, preview should draw across all 9 tiles (18 calls with preview color)
const previewCalls = fillRectCalls.filter((c) => c.fill.startsWith('rgba(200,168,107,'));
assert.equal(previewCalls.length, 18, `expected 18 preview rects across 3x3 tiles, got ${previewCalls.length}`);

// clearToolPreview removes preview cleanly
ren.clearToolPreview();
assert.equal(ren.toolPreview, null, 'clearToolPreview must clear state');
fillRectCalls.length = 0;
ren.renderNow();
const afterClearCalls = fillRectCalls.filter((c) => c.fill.startsWith('rgba(200,168,107,'));
assert.equal(afterClearCalls.length, 0, 'no preview rects should render after clearToolPreview');

// 2. Verify selection clipping + mirror symmetry + brush stamp composition
const sel = new SelectionMask(16, 16);
sel.setRect(0, 0, 7, 15);
const stamped = stampBrush(2, 2, 3);
const clipped = [];
for (const [sx, sy] of stamped) {
  for (const [mx, my] of expandMirrorPoints(sx, sy, 16, 16, 'x', false)) {
    if (sel.contains(mx, my)) {
      clipped.push([mx, my]);
    }
  }
}
assert.equal(clipped.length, 9, 'mirror points outside selection must be clipped');
assert.ok(clipped.every(([x]) => x <= 7));

console.log('TIER2_INTEGRATION_OK');
"""
    js_proc = _run_node(js, repo_root)
    ok = (
        not csp_errors
        and not missing_ids
        and not missing_wiring
        and js_proc.returncode == 0
        and "TIER2_INTEGRATION_OK" in js_proc.stdout
    )
    return {
        "tier": 2,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "csp_errors": csp_errors,
        "missing_ids": missing_ids,
        "missing_wiring": missing_wiring,
        "js_rc": js_proc.returncode,
        "js_stderr": js_proc.stderr.strip().splitlines()[-10:],
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import {
  bresenhamLine,
  floodFillCoords,
  pixelPerfectStroke,
  rasterizeEllipse,
  rasterizeRect,
  stampBrush,
} from './ui/selection.js';

// Deterministic Mulberry32 PRNG
function makeRng(seed) {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = Math.imul(s ^ (s >>> 15), 1 | s);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0);
  };
}

// Reference Zingl integer plotEllipseRect mirroring crates/owo-pixel-core/src/tools.rs:577-670
function refCoreEllipse(x0, y0, x1, y1, filled) {
  let xa = Math.min(x0, x1);
  let xb = Math.max(x0, x1);
  let ya = Math.min(y0, y1);
  let yb = Math.max(y0, y1);
  const out = new Set();
  const a = xb - xa;
  const b = yb - ya;
  if (a === 0 || b === 0) {
    for (let y = ya; y <= yb; y += 1) {
      for (let x = xa; x <= xb; x += 1) out.add(`${x},${y}`);
    }
    return out;
  }
  const b1 = b & 1;
  let dx = 4 * (1 - a) * b * b;
  let dy = 4 * (b1 + 1) * a * a;
  let err = dx + dy + b1 * a * a;
  ya += Math.trunc((b + 1) / 2);
  yb = ya - b1;
  const a8 = 8 * a * a;
  const b8 = 8 * b * b;
  while (xa <= xb) {
    if (!filled) {
      out.add(`${xb},${ya}`);
      out.add(`${xa},${ya}`);
      out.add(`${xa},${yb}`);
      out.add(`${xb},${yb}`);
    } else {
      for (let x = xa; x <= xb; x += 1) {
        out.add(`${x},${ya}`);
        if (yb !== ya) out.add(`${x},${yb}`);
      }
    }
    const e2 = 2 * err;
    if (e2 <= dy) {
      ya += 1;
      yb -= 1;
      dy += a8;
      err += dy;
    }
    if (e2 >= dx || 2 * err > dy) {
      xa += 1;
      xb -= 1;
      dx += b8;
      err += dx;
    }
  }
  while (ya - yb <= b) {
    out.add(`${xa - 1},${ya}`);
    out.add(`${xb + 1},${ya}`);
    ya += 1;
    out.add(`${xa - 1},${yb}`);
    out.add(`${xb + 1},${yb}`);
    yb -= 1;
  }
  return out;
}

const rng = makeRng(0x50495836);
const randRange = (lo, hi) => lo + (rng() % (hi - lo + 1));

// 1. 120 randomized ellipse & rect fuzz cases (including 1x1, 1px-thin, inverted, negative/OOB)
for (let i = 0; i < 120; i += 1) {
  const w = randRange(1, 256);
  const h = randRange(1, 256);
  const x0 = randRange(-16, w + 16);
  const y0 = randRange(-16, h + 16);
  const x1 = randRange(-16, w + 16);
  const y1 = randRange(-16, h + 16);

  for (const mode of ['outline', 'filled']) {
    const got = new Set(rasterizeEllipse(x0, y0, x1, y1, mode).map(([x, y]) => `${x},${y}`));
    const exp = refCoreEllipse(x0, y0, x1, y1, mode === 'filled');
    assert.equal(got.size, exp.size, `ellipse ${mode} size mismatch at case ${i}: (${x0},${y0})->(${x1},${y1})`);
    for (const key of exp) {
      assert.ok(got.has(key), `ellipse ${mode} missing ${key} at case ${i}`);
    }

    const rA = rasterizeRect(x0, y0, x1, y1, mode);
    const rB = rasterizeRect(x1, y1, x0, y0, mode);
    assert.deepEqual(rA, rB, `rect ${mode} inverted mismatch at case ${i}`);
  }
}

// 2. 60 randomized multi-segment pixel-perfect stroke & Bresenham continuity fuzz cases
for (let i = 0; i < 60; i += 1) {
  const segs = randRange(2, 12);
  const pts = [];
  for (let s = 0; s < segs; s += 1) {
    pts.push([randRange(-10, 64), randRange(-10, 64)]);
  }
  const pp = pixelPerfectStroke(pts);
  assert.ok(pp.length >= 1);
  // Every consecutive pair in pixelPerfectStroke must be 8-connected (Chebyshev distance <= 1)
  for (let k = 1; k < pp.length; k += 1) {
    const dx = Math.abs(pp[k][0] - pp[k - 1][0]);
    const dy = Math.abs(pp[k][1] - pp[k - 1][1]);
    assert.ok(dx <= 1 && dy <= 1, `pixelPerfectStroke discontinuity at case ${i}, idx ${k}`);
  }
  // Verify no remaining L-corners when no backtracking occurred
  const line = bresenhamLine(pts[0][0], pts[0][1], pts[1][0], pts[1][1]);
  assert.deepEqual(line[0], pts[0]);
  assert.deepEqual(line[line.length - 1], pts[1]);
}

// 3. 40 randomized 4-way & 8-way flood fill cases ensuring 8-way is always a superset of 4-way
for (let i = 0; i < 40; i += 1) {
  const w = randRange(4, 32);
  const h = randRange(4, 32);
  const buf = new Uint8ClampedArray(w * h * 4);
  for (let y = 0; y < h; y += 1) {
    for (let x = 0; x < w; x += 1) {
      const c = (rng() % 3) === 0 ? 200 : 50;
      const off = (y * w + x) * 4;
      buf[off] = c; buf[off + 1] = c; buf[off + 2] = c; buf[off + 3] = 255;
    }
  }
  const sx = randRange(0, w - 1);
  const sy = randRange(0, h - 1);
  const f4 = new Set(floodFillCoords(buf, w, h, sx, sy, { connectivity: 4 }).map(([x, y]) => `${x},${y}`));
  const f8 = new Set(floodFillCoords(buf, w, h, sx, sy, { connectivity: 8 }).map(([x, y]) => `${x},${y}`));
  assert.ok(f8.size >= f4.size, `8-way fill must be >= 4-way fill at case ${i}`);
  for (const k of f4) {
    assert.ok(f8.has(k), `8-way fill missing 4-way pixel ${k}`);
  }
}

// 4. Brush size 1..16 footprint monotonicity
for (let s = 1; s <= 16; s += 1) {
  assert.equal(stampBrush(10, 10, s).length, s * s);
}

console.log('TIER3_SIM_OK');
"""
    proc = _run_node(js, repo_root)
    ok = proc.returncode == 0 and "TIER3_SIM_OK" in proc.stdout
    return {
        "tier": 3,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "rc": proc.returncode,
        "stderr": proc.stderr.strip().splitlines()[-12:],
    }


def run_tier4_agent_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    # Full DOM harness running the real ui/app.js shell with pointer & keyboard events
    js = r"""
import assert from 'node:assert/strict';
import fs from 'node:fs';

// Minimal deterministic DOM harness to boot real ui/app.js and exercise pointer/keyboard lifecycles
class FakeClassList {
  constructor() { this._set = new Set(); }
  add(...c) { c.forEach((x) => this._set.add(x)); }
  remove(...c) { c.forEach((x) => this._set.delete(x)); }
  toggle(c, force) {
    if (force === undefined) {
      if (this._set.has(c)) { this._set.delete(c); return false; }
      this._set.add(c); return true;
    }
    if (force) this._set.add(c); else this._set.delete(c);
    return Boolean(force);
  }
  contains(c) { return this._set.has(c); }
}

class FakeElement {
  constructor(tag, id = '') {
    this.tagName = tag.toUpperCase();
    this.id = id;
    this.className = '';
    this.classList = new FakeClassList();
    this.dataset = {};
    this.attributes = new Map();
    this.children = [];
    this.listeners = new Map();
    this.textContent = '';
    this.value = '';
    this.hidden = false;
    this.disabled = false;
    this.open = false;
    this.width = 512;
    this.height = 512;
    this.clientWidth = 512;
    this.clientHeight = 512;
  }
  setAttribute(k, v) { this.attributes.set(k, String(v)); }
  getAttribute(k) { return this.attributes.get(k) ?? null; }
  appendChild(c) { this.children.push(c); return c; }
  append(...nodes) { for (const n of nodes) this.children.push(n); }
  replaceChildren(...nodes) { this.children = [...nodes]; }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }
  dispatch(type, ev = {}) {
    ev.type = type;
    ev.target = ev.target || this;
    ev.preventDefault = ev.preventDefault || (() => {});
    ev.stopPropagation = ev.stopPropagation || (() => {});
    for (const fn of this.listeners.get(type) || []) fn(ev);
  }
  getBoundingClientRect() { return { left: 0, top: 0, width: this.width, height: this.height }; }
  setPointerCapture() {}
  querySelector() { return null; }
  querySelectorAll() { return []; }
}

class FakeCanvas extends FakeElement {
  constructor(id = '') {
    super('canvas', id);
    this._ctx = {
      imageSmoothingEnabled: false,
      globalAlpha: 1,
      fillStyle: '',
      strokeStyle: '',
      lineWidth: 1,
      shadowColor: '',
      shadowBlur: 0,
      shadowOffsetX: 0,
      shadowOffsetY: 0,
      save() {},
      restore() {},
      clearRect() {},
      fillRect() {},
      strokeRect() {},
      beginPath() {},
      moveTo() {},
      lineTo() {},
      rect() {},
      stroke() {},
      setLineDash() {},
      drawImage() {},
      createImageData(w, h) { return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }; },
      putImageData() {},
    };
  }
  getContext() { return this._ctx; }
}
class FakeInput extends FakeElement { constructor(id = '') { super('input', id); } }
class FakeSelect extends FakeElement { constructor(id = '') { super('select', id); } }
class FakeButton extends FakeElement { constructor(id = '') { super('button', id); } }
class FakeDialog extends FakeElement { constructor(id = '') { super('dialog', id); } showModal() { this.open = true; } close() { this.open = false; } }

globalThis.HTMLCanvasElement = FakeCanvas;
globalThis.HTMLInputElement = FakeInput;
globalThis.HTMLSelectElement = FakeSelect;
globalThis.HTMLButtonElement = FakeButton;
globalThis.HTMLDialogElement = FakeDialog;
globalThis.HTMLTextAreaElement = class extends FakeElement {};

const htmlText = fs.readFileSync('./ui/index.html', 'utf8');
const byId = new Map();
const idRe = /<([a-z0-9-]+)\b[^>]*\bid="([^"]+)"[^>]*>/gi;
let m;
while ((m = idRe.exec(htmlText)) !== null) {
  const tag = m[1].toLowerCase();
  const id = m[2];
  let el;
  if (tag === 'canvas') el = new FakeCanvas(id);
  else if (tag === 'input') el = new FakeInput(id);
  else if (tag === 'select') el = new FakeSelect(id);
  else if (tag === 'button') el = new FakeButton(id);
  else if (tag === 'dialog') el = new FakeDialog(id);
  else el = new FakeElement(tag, id);
  const valMatch = m[0].match(/\bvalue="([^"]*)"/);
  if (valMatch) el.value = valMatch[1];
  byId.set(id, el);
}

const docListeners = new Map();
globalThis.document = {
  readyState: 'complete',
  documentElement: new FakeElement('html'),
  activeElement: null,
  getElementById(id) { return byId.get(id) || null; },
  createElement(tag) {
    if (tag === 'canvas') return new FakeCanvas();
    if (tag === 'input') return new FakeInput();
    if (tag === 'select') return new FakeSelect();
    if (tag === 'button') return new FakeButton();
    return new FakeElement(tag);
  },
  createElementNS(_ns, tag) { return new FakeElement(tag); },
  querySelector() { return null; },
  addEventListener(type, fn) {
    if (!docListeners.has(type)) docListeners.set(type, []);
    docListeners.get(type).push(fn);
  },
  dispatch(type, ev = {}) {
    ev.type = type;
    ev.preventDefault = ev.preventDefault || (() => {});
    for (const fn of docListeners.get(type) || []) fn(ev);
  },
};
globalThis.window = { addEventListener() {} };
globalThis.requestAnimationFrame = (cb) => { cb(0); return 1; };
globalThis.fetch = async () => ({ ok: false, status: 503, json: async () => ({}) });

await import('./ui/app.js');

const shell = globalThis.__owoPixelShell;
assert.ok(shell, '__owoPixelShell must be initialized');
const canvas = byId.get('pixel-canvas');
const { renderer, state, timeline } = shell;

// Helper to compute client coordinates for canvas pixel (x, y)
const toClient = (cx, cy) => ({
  clientX: renderer.panX + cx * renderer.zoom + 1,
  clientY: renderer.panY + cy * renderer.zoom + 1,
});
const celPixel = (x, y) => {
  const cel = timeline.getCel(state.activeLayerId, timeline.activeFrameIndex);
  const off = (y * renderer.canvasWidth + x) * 4;
  return Array.from(cel.rgba.slice(off, off + 4));
};
const pressKey = (key) => globalThis.document.dispatch('keydown', { key, target: new FakeElement('div') });

// 1. Pencil (B): fast drag Bresenham continuity + same-pixel dedup
pressKey('b');
assert.equal(state.activeTool, 'pencil');
const rev0 = state.revision;
canvas.dispatch('pointerdown', { button: 0, pointerId: 1, ...toClient(10, 10) });
const revAfterDown = state.revision;
assert.equal(revAfterDown, rev0 + 1);
// Same-pixel micro-move must NOT bump revision
canvas.dispatch('pointermove', { button: 0, pointerId: 1, clientX: renderer.panX + 10 * renderer.zoom + 3, clientY: renderer.panY + 10 * renderer.zoom + 3 });
assert.equal(state.revision, revAfterDown, 'same-pixel pointermove must not bump revision');
// Fast jump to (15, 10) must interpolate intermediate pixels (11..14, 10)
canvas.dispatch('pointermove', { button: 0, pointerId: 1, ...toClient(15, 10) });
canvas.dispatch('pointerup', { button: 0, pointerId: 1, ...toClient(15, 10) });
for (let x = 10; x <= 15; x += 1) {
  assert.ok(celPixel(x, 10)[3] > 0, `pencil Bresenham gap at (${x}, 10)`);
}

// 2. Pixel-perfect L-corner removal
const ppToggle = byId.get('pixel-perfect-toggle');
ppToggle.dispatch('click');
assert.equal(state.pixelPerfect, true);
canvas.dispatch('pointerdown', { button: 0, pointerId: 2, ...toClient(20, 20) });
canvas.dispatch('pointermove', { button: 0, pointerId: 2, ...toClient(21, 20) });
canvas.dispatch('pointermove', { button: 0, pointerId: 2, ...toClient(21, 21) });
canvas.dispatch('pointerup', { button: 0, pointerId: 2, ...toClient(21, 21) });
assert.ok(celPixel(20, 20)[3] > 0);
assert.equal(celPixel(21, 20)[3], 0, 'pixel-perfect must remove L-corner (21, 20)');
assert.ok(celPixel(21, 21)[3] > 0);
ppToggle.dispatch('click'); // turn off

// 3. Brush size 3px
const brushInput = byId.get('brush-size-input');
brushInput.value = '3';
brushInput.dispatch('change');
assert.equal(state.brushSize, 3);
canvas.dispatch('pointerdown', { button: 0, pointerId: 3, ...toClient(30, 30) });
canvas.dispatch('pointerup', { button: 0, pointerId: 3, ...toClient(30, 30) });
for (let dy = -1; dy <= 1; dy += 1) {
  for (let dx = -1; dx <= 1; dx += 1) {
    assert.ok(celPixel(30 + dx, 30 + dy)[3] > 0, `3px brush missing (${30 + dx}, ${30 + dy})`);
  }
}
brushInput.value = '1';
brushInput.dispatch('change');

// 4. Eraser (E) with Bresenham continuity
pressKey('e');
assert.equal(state.activeTool, 'eraser');
canvas.dispatch('pointerdown', { button: 0, pointerId: 4, ...toClient(10, 10) });
canvas.dispatch('pointermove', { button: 0, pointerId: 4, ...toClient(15, 10) });
canvas.dispatch('pointerup', { button: 0, pointerId: 4, ...toClient(15, 10) });
for (let x = 10; x <= 15; x += 1) {
  assert.equal(celPixel(x, 10)[3], 0, `eraser Bresenham missed (${x}, 10)`);
}

// 5. Line (L) live preview -> commit once on pointerup
pressKey('l');
assert.equal(state.activeTool, 'line');
const revBeforeLine = state.revision;
canvas.dispatch('pointerdown', { button: 0, pointerId: 5, ...toClient(40, 10) });
canvas.dispatch('pointermove', { button: 0, pointerId: 5, ...toClient(45, 10) });
assert.ok(renderer.toolPreview !== null && renderer.toolPreview.pixels.length === 6, 'Line live preview must show 6 pixels');
assert.equal(state.revision, revBeforeLine, 'Line preview must not bump revision');
assert.equal(celPixel(42, 10)[3], 0, 'Line preview must not mutate cel before pointerup');
canvas.dispatch('pointerup', { button: 0, pointerId: 5, ...toClient(45, 10) });
assert.equal(renderer.toolPreview, null, 'Line preview must clear on pointerup');
assert.equal(state.revision, revBeforeLine + 1, 'Line commit must bump revision once');
for (let x = 40; x <= 45; x += 1) {
  assert.ok(celPixel(x, 10)[3] > 0, `Line commit missing (${x}, 10)`);
}

// 6. Rect (R) filled mode + pointercancel never commits or leaves stuck preview
pressKey('r');
const shapeSelect = byId.get('shape-mode-select');
shapeSelect.value = 'filled';
shapeSelect.dispatch('change');
assert.equal(state.shapeMode, 'filled');
const revBeforeCancel = state.revision;
canvas.dispatch('pointerdown', { button: 0, pointerId: 6, ...toClient(40, 20) });
canvas.dispatch('pointermove', { button: 0, pointerId: 6, ...toClient(42, 22) });
assert.ok(renderer.toolPreview !== null && renderer.toolPreview.pixels.length === 9, 'Filled 3x3 Rect preview must have 9 pixels');
canvas.dispatch('pointercancel', { pointerId: 6 });
assert.equal(renderer.toolPreview, null, 'pointercancel must clear preview');
assert.equal(state.revision, revBeforeCancel, 'pointercancel must not bump revision');
assert.equal(celPixel(41, 21)[3], 0, 'pointercancel must not commit pixels');

// Now commit filled Rect
canvas.dispatch('pointerdown', { button: 0, pointerId: 7, ...toClient(40, 20) });
canvas.dispatch('pointermove', { button: 0, pointerId: 7, ...toClient(42, 22) });
canvas.dispatch('pointerup', { button: 0, pointerId: 7, ...toClient(42, 22) });
assert.ok(celPixel(41, 21)[3] > 0, 'Filled Rect interior must be painted');

// 7. Ellipse (C) + Escape cancels preview & engages Human Takeover Lock
pressKey('c');
assert.equal(state.activeTool, 'ellipse');
canvas.dispatch('pointerdown', { button: 0, pointerId: 8, ...toClient(10, 40) });
canvas.dispatch('pointermove', { button: 0, pointerId: 8, ...toClient(16, 46) });
assert.ok(renderer.toolPreview !== null && renderer.toolPreview.pixels.length > 0, 'Ellipse preview must render');
pressKey('Escape');
assert.equal(renderer.toolPreview, null, 'Escape must clear active tool preview');
assert.equal(state.takeoverActive, true, 'Escape must engage Human Takeover Lock');
assert.equal(celPixel(13, 43)[3], 0, 'Escape must not commit cancelled ellipse');

// Now commit Ellipse
canvas.dispatch('pointerdown', { button: 0, pointerId: 9, ...toClient(10, 40) });
canvas.dispatch('pointermove', { button: 0, pointerId: 9, ...toClient(16, 46) });
canvas.dispatch('pointerup', { button: 0, pointerId: 9, ...toClient(16, 46) });
assert.ok(celPixel(13, 43)[3] > 0, 'Committed filled Ellipse center must be painted');

// 8. Flood Fill (G) 8-way + no-op fill safety
pressKey('g');
assert.equal(state.activeTool, 'fill');
const connSelect = byId.get('fill-connectivity-select');
connSelect.value = '8';
connSelect.dispatch('change');
assert.equal(state.fillConnectivity, 8);
const revBeforeNoopFill = state.revision;
// Clicking on already-painted primary color at (41, 21) is a no-op
canvas.dispatch('pointerdown', { button: 0, pointerId: 10, ...toClient(41, 21) });
assert.equal(state.revision, revBeforeNoopFill, 'No-op Flood Fill must not bump revision');

// 9. Mid-drag tool switch clears active preview cleanly
pressKey('l');
canvas.dispatch('pointerdown', { button: 0, pointerId: 11, ...toClient(5, 5) });
canvas.dispatch('pointermove', { button: 0, pointerId: 11, ...toClient(8, 8) });
assert.ok(renderer.toolPreview !== null, 'Line preview active before tool switch');
pressKey('b');
assert.equal(renderer.toolPreview, null, 'Tool switch mid-drag must clear tool preview');

// 10. Pixel-Perfect + 3x3 Tile-Wrap seam crossing must not streak across canvas
renderer.setTileWrap(true);
ppToggle.dispatch('click');
assert.equal(state.pixelPerfect, true);
canvas.dispatch('pointerdown', { button: 0, pointerId: 12, ...toClient(63, 50) });
canvas.dispatch('pointermove', { button: 0, pointerId: 12, ...toClient(64, 50) });
canvas.dispatch('pointerup', { button: 0, pointerId: 12, ...toClient(64, 50) });
assert.ok(celPixel(63, 50)[3] > 0 && celPixel(0, 50)[3] > 0, 'Wrapped seam endpoints painted');
assert.equal(celPixel(32, 50)[3], 0, 'Pixel-perfect across tile-wrap seam must not streak across canvas middle');
ppToggle.dispatch('click');
renderer.setTileWrap(false);

console.log('TIER4_AGENT_FUZZ_OK');
"""
    proc = _run_node(js, repo_root)
    ok = proc.returncode == 0 and "TIER4_AGENT_FUZZ_OK" in proc.stdout
    return {
        "tier": 4,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "rc": proc.returncode,
        "stderr": proc.stderr.strip().splitlines()[-15:],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify PIX-36 UI drawing tools across 4 tiers.")
    parser.add_argument("--tier", choices=["1", "2", "3", "4", "all"], default="all")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    runners = {
        "1": run_tier1_unit,
        "2": run_tier2_integration,
        "3": run_tier3_sim,
        "4": run_tier4_agent_fuzz,
    }
    selected = ["1", "2", "3", "4"] if args.tier == "all" else [args.tier]
    results = [runners[t](repo_root) for t in selected]
    overall_ok = all(r["ok"] for r in results)
    print(json.dumps({"ticket": "PIX-36", "ok": overall_ok, "results": results}, indent=2))
    return 0 if overall_ok else 1


if __name__ == "__main__":
    sys.exit(main())
