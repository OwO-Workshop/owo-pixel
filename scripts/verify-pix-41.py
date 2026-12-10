#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for Issue #41:
Viewport pan/zoom regressions, pixel-grid culling, Space-hold pan,
lossless fractional pan, New Canvas clean reset, and Canvas Dimensions bounds parity.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


def _load_module(path: Path, name: str):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _run_node(script: str, cwd: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["node", "--input-type=module", "-e", script],
        cwd=cwd,
        capture_output=True,
        text=True,
        check=False,
    )


def run_tier1_unit(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import {
  MIN_CANVAS_DIM,
  DEFAULT_MAX_CANVAS_DIM,
  MAX_CANVAS_DIM,
  validateCanvasDimensions,
  tileGhostOrigins,
  Canvas2DRenderer,
} from './ui/viewport.js';
import { TimelineController } from './ui/timeline.js';

// 1. Canvas dimension bounds parity with owo-pixel-core (MIN=8, DEFAULT_MAX=1024, MAX=2048)
assert.equal(MIN_CANVAS_DIM, 8);
assert.equal(DEFAULT_MAX_CANVAS_DIM, 1024);
assert.equal(MAX_CANVAS_DIM, 2048);

for (const [w, h] of [[8, 8], [16, 16], [64, 64], [160, 18], [1024, 1024]]) {
  const res = validateCanvasDimensions(w, h);
  assert.equal(res.ok, true, `expected ${w}x${h} valid under default max`);
}
for (const [w, h] of [
  [0, 64], [1, 1], [7, 16], [16, 7], [-8, 64],
  [1025, 64], [64, 1025], [2048, 2048], [2049, 64],
  [16.5, 16], [NaN, 16], [16, Infinity], [-Infinity, 16], ['64', 64],
]) {
  const res = validateCanvasDimensions(w, h);
  assert.equal(res.ok, false, `expected ${String(w)}x${String(h)} rejected under default max`);
}
// Configurable active max up to hard cap 2048
assert.equal(validateCanvasDimensions(2048, 2048, { maxWidth: 2048, maxHeight: 2048 }).ok, true);
assert.equal(validateCanvasDimensions(2049, 64, { maxWidth: 2048, maxHeight: 2048 }).ok, false);
assert.equal(validateCanvasDimensions(513, 64, { maxWidth: 512, maxHeight: 512 }).ok, false);
assert.equal(validateCanvasDimensions(512, 512, { maxWidth: 512, maxHeight: 512 }).ok, true);
// Hard cap cannot be exceeded even if caller requests 4096
assert.equal(validateCanvasDimensions(2049, 64, { maxWidth: 4096, maxHeight: 4096 }).ok, false);

// 2. Non-finite guards in Canvas2DRenderer constructor and tileGhostOrigins()
for (const bad of [Infinity, -Infinity, NaN]) {
  const r = new Canvas2DRenderer({
    canvasWidth: bad,
    canvasHeight: bad,
    viewportWidth: bad,
    viewportHeight: bad,
    zoom: bad,
    panX: bad,
    panY: bad,
  });
  const st = r.viewportState();
  for (const [k, v] of Object.entries(st)) {
    if (typeof v === 'number') {
      assert.ok(Number.isFinite(v) && Number.isInteger(v), `non-finite ${k}=${String(v)}`);
    }
  }
  const origins = tileGhostOrigins(bad, bad, bad, bad, bad);
  assert.equal(origins.length, 9);
  for (const o of origins) {
    assert.ok(Number.isFinite(o.x) && Number.isInteger(o.x));
    assert.ok(Number.isFinite(o.y) && Number.isInteger(o.y));
  }
}

// 3. _drawPixelGrid() viewport culling on 2048x2048 @ 8x in 640x480 viewport
let lineSegments = 0;
const gridCtx = {
  imageSmoothingEnabled: true,
  fillStyle: '', strokeStyle: '', lineWidth: 1, globalAlpha: 1,
  save() {}, restore() {}, clearRect() {}, fillRect() {}, strokeRect() {},
  beginPath() {}, moveTo() {},
  lineTo() { lineSegments += 1; },
  stroke() {}, setLineDash() {},
};
const bigRenderer = new Canvas2DRenderer({
  ctx: gridCtx,
  canvasWidth: 2048,
  canvasHeight: 2048,
  maxWidth: 2048,
  maxHeight: 2048,
  viewportWidth: 640,
  viewportHeight: 480,
  zoom: 8,
  panX: -4000,
  panY: -4000,
});
bigRenderer.renderNow();
// Visible columns <= 640/8 + 1 = 81, visible rows <= 480/8 + 1 = 61 => <= 142
assert.ok(lineSegments > 0 && lineSegments <= 142, `expected culled grid lines in (0, 142], got ${lineSegments}`);

// Offscreen canvas emits 0 grid lines
lineSegments = 0;
bigRenderer.panX = 2000;
bigRenderer.panY = 2000;
bigRenderer.renderNow();
assert.equal(lineSegments, 0, `expected 0 grid lines when canvas is offscreen, got ${lineSegments}`);

// 4. Lossless fractional pan accumulation
const panRenderer = new Canvas2DRenderer({
  canvasWidth: 64,
  canvasHeight: 64,
  viewportWidth: 512,
  viewportHeight: 512,
  zoom: 8,
  panX: 100,
  panY: 100,
});
for (let i = 0; i < 5; i += 1) {
  panRenderer.panBy(0.4, -0.4);
  assert.ok(Number.isInteger(panRenderer.panX) && Number.isInteger(panRenderer.panY));
}
assert.equal(panRenderer.panX, 102, '5 x 0.4px must move +2px');
assert.equal(panRenderer.panY, 98, '5 x -0.4px must move -2px');
for (let i = 0; i < 10; i += 1) {
  panRenderer.panBy(0.1, 0);
}
assert.equal(panRenderer.panX, 103, '10 x 0.1px must move +1px with zero drift');
// Large finite values must fail closed without NaN/Infinity poisoning
for (const huge of [Number.MAX_VALUE, -Number.MAX_VALUE, 1e306, -1e306]) {
  panRenderer.panBy(huge, huge);
  panRenderer.setZoom(10, huge, huge);
  assert.ok(Number.isFinite(panRenderer.panX) && Number.isInteger(panRenderer.panX));
  assert.ok(Number.isFinite(panRenderer.panY) && Number.isInteger(panRenderer.panY));
  assert.ok(Number.isFinite(panRenderer._panFracX) && Number.isFinite(panRenderer._panFracY));
}

// 5. TimelineController.resetDocument() clean reset
const tl = new TimelineController({ width: 64, height: 64, layerIds: [1, 2] });
tl.addLayer(3);
tl.addFrame(150);
tl.addFrame(200);
tl.addTag({ name: 'walk', from: 0, to: 2, direction: 'ping_pong' });
tl.setActiveTag('walk');
tl.play();
assert.equal(tl.state, 'playing');

// Fail closed on invalid dimensions without mutating state
assert.equal(tl.resetDocument(4, 4).ok, false);
assert.equal(tl.frames.length, 3);
assert.equal(tl.state, 'playing');

const resetRes = tl.resetDocument(32, 48);
assert.equal(resetRes.ok, true);
assert.equal(tl.width, 32);
assert.equal(tl.height, 48);
assert.equal(tl.state, 'stopped');
assert.equal(tl.frames.length, 1);
assert.equal(tl.layerIds.length, 1);
assert.equal(tl.tags.length, 0);
assert.equal(tl.activeTag, null);
assert.equal(tl.activeFrameIndex, 0);

console.log(JSON.stringify({ ok: true, tier: 1, culledLines: 142 }));
"""
    proc = _run_node(js, repo_root)
    return {
        "tier": 1,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "stdout": proc.stdout.strip(),
        "stderr": proc.stderr.strip()[-400:],
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []

    # 1. Strict CSP audit
    pix01 = _load_module(repo_root / "scripts/verify-pix-01.py", "verify_pix_01")
    for v in pix01.check_ui_tree(repo_root / "ui"):
        errors.append(v)

    # 2. Check ui/index.html bounds attributes
    html = (repo_root / "ui/index.html").read_text(encoding="utf-8")
    if 'id="canvas-width-input"' not in html or 'min="8" max="1024"' not in html:
        errors.append({"file": "ui/index.html", "rule": "bounds-attr", "detail": "expected min=\"8\" max=\"1024\" on canvas dimension inputs"})

    # 3. Full app.js DOM integration harness
    js = r"""
import assert from 'node:assert/strict';

let canvasRect = { left: 0, top: 0, width: 640, height: 480 };
const resizeCallbacks = [];

class FakeEl {
  constructor(tag = 'div', id = '') {
    this.tagName = tag.toUpperCase();
    this.id = id;
    this.dataset = {};
    this.style = {};
    this.children = [];
    this.classList = { toggle() {}, add() {}, remove() {} };
    this.listeners = new Map();
    this.textContent = '';
    this.value = '';
    this.min = '';
    this.max = '';
    this.hidden = false;
    this.disabled = false;
    this.open = false;
    this.width = 640;
    this.height = 480;
    this.clientWidth = 640;
    this.clientHeight = 480;
    this.attrs = new Map();
  }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }
  dispatchEvent(ev) {
    for (const fn of this.listeners.get(ev.type) || []) fn(ev);
  }
  setAttribute(k, v) { this.attrs.set(k, String(v)); }
  getAttribute(k) { return this.attrs.get(k) || ''; }
  appendChild(c) { this.children.push(c); return c; }
  append(...cs) { this.children.push(...cs); }
  replaceChildren(...cs) { this.children = [...cs]; }
  querySelectorAll() { return []; }
  querySelector() { return null; }
  getBoundingClientRect() { return { ...canvasRect }; }
  setPointerCapture() {}
  showModal() { this.open = true; }
  close() { this.open = false; }
  getContext() {
    return {
      imageSmoothingEnabled: true,
      save() {}, restore() {}, fillRect() {}, strokeRect() {}, beginPath() {},
      moveTo() {}, lineTo() {}, stroke() {}, clearRect() {}, drawImage() {},
      putImageData() {}, createImageData: (w, h) => ({ width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }),
      fillText() {}, measureText: () => ({ width: 20 }), setLineDash() {},
    };
  }
}
class FakeCanvas extends FakeEl { constructor(id) { super('canvas', id); } }
class FakeInput extends FakeEl { constructor(id) { super('input', id); } }
class FakeSelect extends FakeEl { constructor(id) { super('select', id); } }
class FakeButton extends FakeEl { constructor(id) { super('button', id); } }
class FakeDialog extends FakeEl { constructor(id) { super('dialog', id); } }
class FakeTextArea extends FakeEl { constructor(id) { super('textarea', id); } }

globalThis.HTMLCanvasElement = FakeCanvas;
globalThis.HTMLInputElement = FakeInput;
globalThis.HTMLSelectElement = FakeSelect;
globalThis.HTMLButtonElement = FakeButton;
globalThis.HTMLDialogElement = FakeDialog;
globalThis.HTMLTextAreaElement = FakeTextArea;
globalThis.ResizeObserver = class {
  constructor(cb) { resizeCallbacks.push(cb); }
  observe() {}
};

const elements = new Map([
  ['pixel-canvas', new FakeCanvas('pixel-canvas')],
  ['zoom-in-btn', new FakeButton('zoom-in-btn')],
  ['zoom-out-btn', new FakeButton('zoom-out-btn')],
  ['zoom-fit-btn', new FakeButton('zoom-fit-btn')],
  ['zoom-readout', new FakeEl('span', 'zoom-readout')],
  ['grid-badge', new FakeEl('span', 'grid-badge')],
  ['takeover-banner', new FakeEl('div', 'takeover-banner')],
  ['takeover-banner-text', new FakeEl('span', 'takeover-banner-text')],
  ['layer-list', new FakeEl('ul', 'layer-list')],
  ['timeline-grid', new FakeEl('div', 'timeline-grid')],
  ['timeline-tag-bars', new FakeEl('div', 'timeline-tag-bars')],
  ['timeline-tag-select', new FakeSelect('timeline-tag-select')],
  ['canvas-size-open-btn', new FakeButton('canvas-size-open-btn')],
  ['canvas-size-dialog', new FakeDialog('canvas-size-dialog')],
  ['canvas-mode-select', new FakeSelect('canvas-mode-select')],
  ['canvas-preset-select', new FakeSelect('canvas-preset-select')],
  ['canvas-width-input', new FakeInput('canvas-width-input')],
  ['canvas-height-input', new FakeInput('canvas-height-input')],
  ['canvas-size-apply-btn', new FakeButton('canvas-size-apply-btn')],
  ['canvas-size-status', new FakeEl('p', 'canvas-size-status')],
]);
elements.get('takeover-banner').hidden = true;

const docListeners = new Map();
const winListeners = new Map();
globalThis.document = {
  readyState: 'complete',
  documentElement: new FakeEl('html'),
  body: new FakeEl('body'),
  getElementById: (id) => elements.get(id) || null,
  createElement: (tag) => (tag === 'canvas' ? new FakeCanvas() : new FakeEl(tag)),
  createElementNS: (_ns, tag) => new FakeEl(tag),
  addEventListener: (type, fn) => {
    if (!docListeners.has(type)) docListeners.set(type, []);
    docListeners.get(type).push(fn);
  },
};
globalThis.window = {
  addEventListener: (type, fn) => {
    if (!winListeners.has(type)) winListeners.set(type, []);
    winListeners.get(type).push(fn);
  },
};

function fireDoc(type, ev) {
  for (const fn of docListeners.get(type) || []) fn({ type, preventDefault() {}, ...ev });
}
function fireWin(type, ev) {
  for (const fn of winListeners.get(type) || []) fn({ type, preventDefault() {}, ...ev });
}

await import('./ui/app.js');
const shell = globalThis.__owoPixelShell;
const canvas = elements.get('pixel-canvas');
const renderer = shell.renderer;

// 1. Pan stability across #takeover-banner show + ResizeObserver layout shift during pointerdown
renderer.panX = 215;
renderer.panY = -43;
canvas.dispatchEvent({ type: 'pointerdown', button: 0, pointerId: 1, clientX: 250, clientY: 20 });
// Simulate #takeover-banner unhiding and shrinking stage height by 36px
assert.equal(elements.get('takeover-banner').hidden, false);
canvasRect = { left: 0, top: 36, width: 640, height: 444 };
for (const cb of resizeCallbacks) cb();
assert.equal(renderer.panX, 215, 'panX must not snap back to center on ResizeObserver');
assert.equal(renderer.panY, -43, 'panY must not snap back to center on ResizeObserver');
canvas.dispatchEvent({ type: 'pointerup', button: 0, pointerId: 1, clientX: 250, clientY: 20 });

// 2. Button and keyboard zoom anchor to viewport center without snapping pan to center
const preZoomPanX = renderer.panX;
const preZoomPanY = renderer.panY;
const preZoom = renderer.zoom; // 8
const anchorX = Math.floor(renderer.viewportWidth / 2);
const anchorY = Math.floor(renderer.viewportHeight / 2);
const expectedPanX = Math.floor(anchorX - ((anchorX - preZoomPanX) / preZoom) * (preZoom + 1));
const expectedPanY = Math.floor(anchorY - ((anchorY - preZoomPanY) / preZoom) * (preZoom + 1));
elements.get('zoom-in-btn').dispatchEvent({ type: 'click' });
assert.equal(renderer.zoom, preZoom + 1);
assert.equal(renderer.panX, expectedPanX, 'zoom-in button must anchor to viewport center');
assert.equal(renderer.panY, expectedPanY, 'zoom-in button must anchor to viewport center');

// Keyboard '-' zooms out anchored to viewport center
const z2 = renderer.zoom;
const p2x = renderer.panX;
const p2y = renderer.panY;
const expOutX = Math.floor(anchorX - ((anchorX - p2x) / z2) * (z2 - 1));
const expOutY = Math.floor(anchorY - ((anchorY - p2y) / z2) * (z2 - 1));
fireDoc('keydown', { key: '-', target: document.body });
assert.equal(renderer.zoom, z2 - 1);
assert.equal(renderer.panX, expOutX, 'keyboard - must anchor to viewport center');
assert.equal(renderer.panY, expOutY, 'keyboard - must anchor to viewport center');

// 3. Center button preserves 8x zoom (does not drop to 7x and hide pixel grid)
assert.equal(renderer.zoom, 8);
elements.get('zoom-fit-btn').dispatchEvent({ type: 'click' });
assert.equal(renderer.zoom, 8, 'Center button must preserve 8x zoom');
assert.equal(elements.get('grid-badge').textContent, 'Grid: ON');

// 4. Horizontal wheel (deltaY === 0) leaves zoom unchanged
const zBeforeWheel = renderer.zoom;
canvas.dispatchEvent({ type: 'wheel', deltaX: 40, deltaY: 0, clientX: 100, clientY: 100, preventDefault() {} });
assert.equal(renderer.zoom, zBeforeWheel, 'horizontal wheel must not change zoom');
canvas.dispatchEvent({ type: 'wheel', deltaX: -25, deltaY: 0, clientX: 100, clientY: 100, preventDefault() {} });
assert.equal(renderer.zoom, zBeforeWheel, 'negative horizontal wheel must not change zoom');

// 5. Sub-pixel pointer drag accumulates losslessly
shell.state.activeTool = 'pan';
const dragStartX = renderer.panX;
const dragStartY = renderer.panY;
canvas.dispatchEvent({ type: 'pointerdown', button: 0, pointerId: 2, clientX: 100, clientY: 100 });
for (let i = 1; i <= 5; i += 1) {
  canvas.dispatchEvent({ type: 'pointermove', pointerId: 2, clientX: 100 + i * 0.4, clientY: 100 + i * 0.4 });
}
canvas.dispatchEvent({ type: 'pointerup', button: 0, pointerId: 2, clientX: 102, clientY: 102 });
assert.equal(renderer.panX, dragStartX + 2, '5 x 0.4px pointermove drag must move +2px');
assert.equal(renderer.panY, dragStartY + 2, '5 x 0.4px pointermove drag must move +2px');

// 6. Spacebar repeat guard, Space-hold drag pan, and tap-to-toggle playback
shell.state.activeTool = 'pencil';
assert.equal(shell.timeline.state, 'stopped');
// Hold Space + repeated keydowns must NOT toggle playback
fireDoc('keydown', { key: ' ', repeat: false, target: document.body });
fireDoc('keydown', { key: ' ', repeat: true, target: document.body });
fireDoc('keydown', { key: ' ', repeat: true, target: document.body });
assert.equal(shell.timeline.state, 'stopped', 'Space repeat must not flicker playback');
assert.equal(shell.state.activeTool, 'pan', 'Space hold temporarily activates pan');
// Drag while Space is held
const spPanX = renderer.panX;
canvas.dispatchEvent({ type: 'pointerdown', button: 0, pointerId: 3, clientX: 50, clientY: 50 });
canvas.dispatchEvent({ type: 'pointermove', pointerId: 3, clientX: 65, clientY: 50 });
canvas.dispatchEvent({ type: 'pointerup', button: 0, pointerId: 3, clientX: 65, clientY: 50 });
assert.equal(renderer.panX, spPanX + 15, 'Space+drag must pan');
// Release Space -> restores pencil tool and does NOT toggle playback
fireDoc('keyup', { key: ' ', target: document.body });
assert.equal(shell.state.activeTool, 'pencil', 'Space release must restore previous tool');
assert.equal(shell.timeline.state, 'stopped', 'Space+drag must not toggle playback on keyup');

// Short Space tap without drag toggles playback
fireDoc('keydown', { key: ' ', repeat: false, target: document.body });
fireDoc('keyup', { key: ' ', target: document.body });
assert.equal(shell.timeline.state, 'playing', 'Space tap without drag must toggle playback on');

// Window blur while holding Space restores tool without toggling playback
fireDoc('keydown', { key: ' ', repeat: false, target: document.body });
assert.equal(shell.state.activeTool, 'pan');
fireWin('blur', {});
assert.equal(shell.state.activeTool, 'pencil', 'blur must restore previous tool');
assert.equal(shell.timeline.state, 'playing', 'blur must not toggle playback');

// Escape while holding Space restores tool and subsequent Space keyup must not toggle playback
fireDoc('keydown', { key: ' ', repeat: false, target: document.body });
assert.equal(shell.state.activeTool, 'pan');
fireDoc('keydown', { key: 'Escape', target: document.body });
assert.equal(shell.state.activeTool, 'pencil');
fireDoc('keyup', { key: ' ', target: document.body });
assert.equal(shell.timeline.state, 'playing', 'keyup after Escape must not toggle playback');

// Mid-pan wheel zoom continues cleanly from post-zoom pan without snapping back
canvas.dispatchEvent({ type: 'pointerdown', button: 1, pointerId: 4, clientX: 100, clientY: 100 });
canvas.dispatchEvent({ type: 'pointermove', pointerId: 4, clientX: 110, clientY: 100 });
canvas.dispatchEvent({ type: 'wheel', deltaX: 0, deltaY: -10, clientX: 110, clientY: 100, preventDefault() {} });
const postZoomPanX = renderer.panX;
canvas.dispatchEvent({ type: 'pointermove', pointerId: 4, clientX: 115, clientY: 100 });
assert.equal(renderer.panX, postZoomPanX + 5, 'pointermove after mid-pan zoom must continue from post-zoom pan');
// Space press/release during active middle-mouse pan must not abort pan or toggle playback
fireDoc('keydown', { key: ' ', repeat: false, target: document.body });
fireDoc('keyup', { key: ' ', target: document.body });
assert.equal(shell.state.panning, true);
assert.equal(shell.timeline.state, 'playing');
canvas.dispatchEvent({ type: 'pointerup', button: 1, pointerId: 4, clientX: 115, clientY: 100 });

// 7. "New Canvas (clear)" stops active playback and resets layers/frames/tags/history/DOM
shell.layerOps.addLayer('Extra');
shell.timeline.addFrame(120);
shell.timeline.addTag({ name: 'idle', from: 0, to: 1, direction: 'forward' });
shell.timeline.setActiveTag('idle');
assert.equal(shell.timeline.state, 'playing');
assert.ok(shell.state.layers.length >= 2);
assert.ok(shell.timeline.frames.length >= 2);

const newRes = shell.resizeDocument(32, 32, { mode: 'new' });
assert.equal(newRes.ok, true);
assert.equal(shell.timeline.state, 'stopped', 'New Canvas must stop active playback');
assert.equal(shell.state.layers.length, 1, 'New Canvas must reset to 1 default layer');
assert.equal(shell.timeline.frames.length, 1, 'New Canvas must reset to 1 frame');
assert.equal(shell.timeline.tags.length, 0, 'New Canvas must clear tags');
assert.equal(shell.history.canUndo(), false, 'New Canvas must clear undo history');
assert.equal(elements.get('layer-list').children.length, 1, 'layer DOM must reflect 1 layer');
assert.equal(elements.get('timeline-tag-bars').children.length, 0, 'tag DOM must be empty');

// Connected daemon New Canvas dispatches pixel.doc_create (not pixel.doc_resize)
const rpcCalls = [];
globalThis.OwOUI = {
  transport: () => 'loopback',
  toast: () => {},
  call: async (_ep, body) => {
    rpcCalls.push(body);
    if (body.method === 'pixel.doc_create') {
      return { output: { doc_id: 'doc_fresh_41', width: body.params.width, height: body.params.height } };
    }
    return { output: { ok: true } };
  },
};
shell.state.connectionMode = 'connected';
shell.setActiveDocId('doc_old_1');
assert.equal(shell.resizeDocument(40, 40, { mode: 'new' }).ok, true);
await new Promise((r) => setTimeout(r, 20));
assert.ok(rpcCalls.some((c) => c.method === 'pixel.doc_create'), 'connected New Canvas must call pixel.doc_create');
assert.equal(rpcCalls.some((c) => c.method === 'pixel.doc_resize'), false, 'connected New Canvas must not call pixel.doc_resize');
assert.equal(shell.state.docId, 'doc_fresh_41');
shell.state.connectionMode = 'standalone';
globalThis.OwOUI = undefined;

// 8. Canvas Dimensions bounds enforcement (default 8..1024, configurable up to 2048) + fail-closed .opix open
assert.equal(shell.resizeDocument(7, 64, { mode: 'resize' }).ok, false);
assert.equal(shell.resizeDocument(1025, 64, { mode: 'resize' }).ok, false);
const badOpixBytes = new TextEncoder().encode(JSON.stringify({ format: 'opix-local-v1', width: 4, height: 4, cels: [] }));
const badOpen = await shell.openProjectFromBytes(badOpixBytes);
assert.equal(badOpen.ok, false, 'openProjectFromBytes must reject <8px .opix fail-closed');
assert.equal(shell.renderer.canvasWidth, 40);
assert.equal(shell.selection.width, 40);
shell.setCanvasDimensionLimits(2048, 2048);
elements.get('canvas-size-open-btn').dispatchEvent({ type: 'click' });
assert.equal(elements.get('canvas-width-input').min, '8');
assert.equal(elements.get('canvas-width-input').max, '2048');
assert.equal(shell.resizeDocument(1200, 32, { mode: 'resize' }).ok, true);

console.log(JSON.stringify({ ok: true, tier: 2 }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        errors.append({
            "file": "ui/",
            "rule": "integration-js-failed",
            "detail": (proc.stderr or proc.stdout).strip()[-500:],
        })

    return {
        "tier": 2,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "errors": errors,
        "stdout": proc.stdout.strip(),
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { Canvas2DRenderer, stepZoom } from './ui/viewport.js';

function runSim() {
  const r = new Canvas2DRenderer({
    canvasWidth: 64,
    canvasHeight: 64,
    viewportWidth: 640,
    viewportHeight: 480,
    zoom: 8,
  });
  const deltas = [0.4, 0.4, 0.4, 0.4, 0.4, -0.3, -0.3, -0.4, 1.25, -0.25];
  for (let i = 0; i < 40; i += 1) {
    r.panBy(deltas[i % deltas.length], deltas[(i + 3) % deltas.length]);
    if (i % 8 === 0) {
      r.resizeViewport(640 - (i % 3) * 16, 480 - (i % 4) * 12);
    }
    if (i % 10 === 5) {
      r.setZoom(stepZoom(r.zoom, i % 20 === 5 ? 1 : -1), Math.floor(r.viewportWidth / 2), Math.floor(r.viewportHeight / 2));
    }
    r.setPixel(i % 64, (i * 7) % 64, [200, 168, 107, 255]);
  }
  const st = r.viewportState();
  for (const k of ['panX', 'panY', 'zoom', 'viewportWidth', 'viewportHeight']) {
    assert.ok(Number.isInteger(st[k]), `${k} must stay an exact integer`);
  }
  const hash = crypto.createHash('sha256').update(r.framebuffer).digest('hex');
  return { panX: st.panX, panY: st.panY, zoom: st.zoom, hash };
}

const a = runSim();
const b = runSim();
assert.deepEqual(a, b, 'deterministic sim replay must match identically');
console.log(JSON.stringify({ ok: true, tier: 3, sim: a }));
"""
    proc = _run_node(js, repo_root)
    return {
        "tier": 3,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "stdout": proc.stdout.strip(),
        "stderr": proc.stderr.strip()[-400:],
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import {
  Canvas2DRenderer,
  MAX_CANVAS_DIM,
  MIN_CANVAS_DIM,
  stepZoom,
  tileGhostOrigins,
  validateCanvasDimensions,
} from './ui/viewport.js';
import { TimelineController } from './ui/timeline.js';

let seed = 0x41c64e6d;
function nextU32() {
  seed ^= (seed << 13) >>> 0;
  seed ^= seed >>> 17;
  seed ^= (seed << 5) >>> 0;
  return seed >>> 0;
}

let lastGridLines = 0;
const mockCtx = {
  imageSmoothingEnabled: true,
  fillStyle: '', strokeStyle: '', lineWidth: 1, globalAlpha: 1,
  save() {}, restore() {}, clearRect() {}, fillRect() {}, strokeRect() {},
  beginPath() {}, moveTo() {},
  lineTo() { lastGridLines += 1; },
  stroke() {}, setLineDash() {},
};

const r = new Canvas2DRenderer({
  ctx: mockCtx,
  canvasWidth: 64,
  canvasHeight: 64,
  maxWidth: MAX_CANVAS_DIM,
  maxHeight: MAX_CANVAS_DIM,
  viewportWidth: 640,
  viewportHeight: 480,
  zoom: 8,
});
const tl = new TimelineController({ width: 64, height: 64, maxWidth: MAX_CANVAS_DIM, maxHeight: MAX_CANVAS_DIM });

const badNums = [NaN, Infinity, -Infinity, Number.MAX_VALUE, -Number.MAX_VALUE, 1e306, -1, 0, 7, 2049];
let maxObservedGridLines = 0;
let ops = 0;

for (let i = 0; i < 800; i += 1) {
  const op = nextU32() % 6;
  if (op === 0) {
    // Viewport resize must preserve panX / panY
    const prevX = r.panX;
    const prevY = r.panY;
    const vw = 200 + (nextU32() % 800);
    const vh = 150 + (nextU32() % 600);
    r.resizeViewport(vw, vh);
    assert.equal(r.panX, prevX);
    assert.equal(r.panY, prevY);
  } else if (op === 1) {
    // Sub-pixel pan deltas
    const dx = ((nextU32() % 2001) - 1000) / 100;
    const dy = ((nextU32() % 2001) - 1000) / 100;
    r.panBy(dx, dy);
  } else if (op === 2) {
    // Anchored zoom
    const delta = (nextU32() & 1) ? 1 : -1;
    r.setZoom(stepZoom(r.zoom, delta), Math.floor(r.viewportWidth / 2), Math.floor(r.viewportHeight / 2));
  } else if (op === 3) {
    // Non-finite inputs fail closed
    const b = badNums[nextU32() % badNums.length];
    r.panBy(b, b);
    const origins = tileGhostOrigins(b, b, b, b, b);
    for (const o of origins) {
      assert.ok(Number.isFinite(o.x) && Number.isFinite(o.y));
    }
    assert.equal(validateCanvasDimensions(b, 64).ok, false);
  } else if (op === 4) {
    // Canvas reset within 8..2048 (small-to-large mix)
    const big = (nextU32() % 40) === 0;
    const w = big ? 2048 : MIN_CANVAS_DIM + (nextU32() % 256);
    const h = big ? 2048 : MIN_CANVAS_DIM + (nextU32() % 256);
    assert.equal(r.resizeCanvas(w, h, { maxWidth: MAX_CANVAS_DIM, maxHeight: MAX_CANVAS_DIM, preservePixels: false, fit: false }).ok, true);
    if (!big) {
      assert.equal(tl.resetDocument(w, h, { maxWidth: MAX_CANVAS_DIM, maxHeight: MAX_CANVAS_DIM }).ok, true);
    }
  } else {
    // Render frame & assert bounded culled grid lines
    lastGridLines = 0;
    r.renderNow();
    if (r.zoom >= 8) {
      const bound = Math.floor(r.viewportWidth / r.zoom) + Math.floor(r.viewportHeight / r.zoom) + 4;
      assert.ok(lastGridLines <= bound, `grid lines ${lastGridLines} exceeded viewport bound ${bound}`);
      if (lastGridLines > maxObservedGridLines) {
        maxObservedGridLines = lastGridLines;
      }
    }
  }
  const st = r.viewportState();
  for (const k of ['panX', 'panY', 'zoom', 'viewportWidth', 'viewportHeight', 'canvasWidth', 'canvasHeight']) {
    assert.ok(Number.isFinite(st[k]) && Number.isInteger(st[k]), `state poisoned: ${k}=${String(st[k])}`);
  }
  ops += 1;
}

console.log(JSON.stringify({ ok: true, tier: 4, ops, maxObservedGridLines }));
"""
    proc = _run_node(js, repo_root)
    return {
        "tier": 4,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "stdout": proc.stdout.strip(),
        "stderr": proc.stderr.strip()[-400:],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify Issue #41 across 4 tiers.")
    parser.add_argument("--tier", choices=["1", "2", "3", "4", "all"], default="all")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    runners = {
        "1": run_tier1_unit,
        "2": run_tier2_integration,
        "3": run_tier3_sim,
        "4": run_tier4_fuzz,
    }
    selected = ["1", "2", "3", "4"] if args.tier == "all" else [args.tier]
    results = [runners[t](repo_root) for t in selected]
    all_ok = all(r["ok"] for r in results)
    print(json.dumps({"suite": "verify-pix-41", "ok": all_ok, "results": results}, indent=2))
    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())
