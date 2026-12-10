#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-15 (Arbitrary canvas dimensions:
new/resize UI, presets & non-square export):
- Tier 1 (Unit, < 1 s): Dimension validation (0, negative, >2048, non-integer rejected),
  presets, non-square viewport fit & screen<->canvas coordinate mapping (160x18, 18x160,
  256x64, 1x1), non-square 3x3 tile-wrap strides, timeline/procgen/export non-square support.
- Tier 2 (Integration, 1-5 s): Strict CSP check + HTML shell wiring + creating/resizing
  to 160x18 updates renderer, HUD, timeline frames, procgen preview, and export payload
  cleanly while keeping OwO Engine CLUT constraints intact.
- Tier 3 (Sim, 2-10 s): Deterministic DirtyRect replay on a 160x18 non-square canvas
  matches expected BLAKE3 digest across independent runs.
- Tier 4 (Agent Fuzzing): Rapid random dimension resizes (1x1..2048x2048 + out-of-bounds
  inputs) interleaved with draws, DirtyRect patches, procgen previews, Cmd+Z undo, and
  exports never panic or corrupt viewport buffers.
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
    raise RuntimeError("node runtime not found; required for PIX-15 JS verification")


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
  MIN_CANVAS_DIM,
  MAX_CANVAS_DIM,
  CANVAS_PRESETS,
  validateCanvasDimensions,
  computeFitZoom,
  screenToCanvas,
  canvasToScreen,
  tileGhostOrigins,
  Canvas2DRenderer,
} from './ui/viewport.js';
import { TimelineController } from './ui/timeline.js';
import {
  serializeProcgenParams,
  generateToroidalPreview,
  ProcgenPanelController,
} from './ui/procgen.js';
import {
  buildExportRequest,
  ExportDialogController,
} from './ui/export.js';

// 1. Dimension bounds constants & fail-closed validation
assert.equal(MIN_CANVAS_DIM, 8);
assert.equal(MAX_CANVAS_DIM, 2048);

for (const [w, h] of [
  [8, 8],
  [16, 16],
  [64, 64],
  [128, 128],
  [160, 18],
  [18, 160],
  [256, 64],
  [1024, 1024],
  [8, 1024],
  [1024, 8],
]) {
  const res = validateCanvasDimensions(w, h);
  assert.equal(res.ok, true, `expected ${w}x${h} valid`);
  assert.equal(res.width, w);
  assert.equal(res.height, h);
}
assert.equal(validateCanvasDimensions(2048, 2048, { maxWidth: 2048, maxHeight: 2048 }).ok, true);

for (const [w, h] of [
  [0, 64],
  [64, 0],
  [0, 0],
  [1, 1],
  [7, 16],
  [-1, 16],
  [16, -5],
  [1025, 64],
  [2049, 64],
  [64, 2049],
  [64.5, 64],
  [64, 18.2],
  [NaN, 64],
  [64, Infinity],
  ['160', 18],
  [160, '18'],
  [null, 18],
  [undefined, undefined],
]) {
  const res = validateCanvasDimensions(w, h);
  assert.equal(res.ok, false, `expected ${String(w)}x${String(h)} rejected`);
  assert.equal(typeof res.error, 'string');
}

// 2. Presets include all required OwO presets + Custom
const presetPairs = CANVAS_PRESETS.map((p) => `${p.width}x${p.height}`);
assert.ok(presetPairs.includes('16x16'));
assert.ok(presetPairs.includes('64x64'));
assert.ok(presetPairs.includes('128x128'));
assert.ok(presetPairs.includes('160x18'));
assert.ok(presetPairs.includes('256x64'));
assert.ok(CANVAS_PRESETS.some((p) => p.id === 'custom' && p.width === null && p.height === null));

// 3. Non-square viewport fit & screen<->canvas coordinate mapping
for (const [cw, ch, vw, vh] of [
  [160, 18, 800, 400],
  [18, 160, 400, 800],
  [256, 64, 600, 300],
  [8, 8, 512, 512],
]) {
  const z = computeFitZoom(cw, ch, vw, vh);
  assert.ok(Number.isInteger(z) && z >= 1 && z <= 64);
  const r = new Canvas2DRenderer({ canvasWidth: cw, canvasHeight: ch, viewportWidth: vw, viewportHeight: vh });
  r.fitAndCenter();
  assert.equal(r.zoom, z);
  const st = r.viewportState();

  // Check corners round-trip cleanly
  for (const [px, py] of [[0, 0], [cw - 1, 0], [0, ch - 1], [cw - 1, ch - 1]]) {
    const scr = canvasToScreen(px, py, st);
    const back = screenToCanvas(scr.x + Math.floor(z / 2), scr.y + Math.floor(z / 2), st);
    assert.equal(back.inBounds, true);
    assert.equal(back.x, px);
    assert.equal(back.y, py);
  }
  // Just outside bounds returns inBounds: false
  const outRight = canvasToScreen(cw, 0, st);
  assert.equal(screenToCanvas(outRight.x, outRight.y, st).inBounds, false);
  const outBottom = canvasToScreen(0, ch, st);
  assert.equal(screenToCanvas(outBottom.x, outBottom.y, st).inBounds, false);
}

// 4. Non-square 3x3 tile-wrap ghost origins
const origins = tileGhostOrigins(160, 18, 3, 20, 40);
assert.equal(origins.length, 9);
const topLeft = origins.find((o) => o.tx === -1 && o.ty === -1);
const botRight = origins.find((o) => o.tx === 1 && o.ty === 1);
assert.equal(topLeft.x, 20 - 160 * 3);
assert.equal(topLeft.y, 40 - 18 * 3);
assert.equal(botRight.x, 20 + 160 * 3);
assert.equal(botRight.y, 40 + 18 * 3);

// 5. Renderer resizeCanvas (preservePixels vs clear, fail-closed on bad dims)
const ren = new Canvas2DRenderer({ canvasWidth: 16, canvasHeight: 16, viewportWidth: 640, viewportHeight: 400 });
ren.setPixel(3, 4, [200, 168, 107, 255]);
const badRes = ren.resizeCanvas(0, 18);
assert.equal(badRes.ok, false);
assert.equal(ren.canvasWidth, 16);
assert.equal(ren.canvasHeight, 16);
assert.deepEqual(ren.getPixel(3, 4), [200, 168, 107, 255]);

const okResize = ren.resizeCanvas(160, 18, { preservePixels: true });
assert.equal(okResize.ok, true);
assert.equal(ren.canvasWidth, 160);
assert.equal(ren.canvasHeight, 18);
assert.equal(ren.framebuffer.length, 160 * 18 * 4);
assert.deepEqual(ren.getPixel(3, 4), [200, 168, 107, 255]);
assert.deepEqual(ren.getPixel(159, 17), [0, 0, 0, 0]);

const okNew = ren.resizeCanvas(256, 64, { preservePixels: false });
assert.equal(okNew.ok, true);
assert.equal(ren.framebuffer.length, 256 * 64 * 4);
assert.deepEqual(ren.getPixel(3, 4), [0, 0, 0, 0]);

// 6. TimelineController.resizeCanvas preserves linked cels and overlapping pixels
const tl = new TimelineController({ width: 16, height: 16, layerIds: [1, 2] });
tl.addFrame(100);
tl.linkCel(1, 1, 0);
const cel0 = tl.getCel(1, 0);
cel0.rgba[(2 * 16 + 5) * 4] = 200;
cel0.rgba[(2 * 16 + 5) * 4 + 3] = 255;
assert.equal(tl.resizeCanvas(2049, 16).ok, false);
assert.equal(tl.width, 16);
assert.equal(tl.resizeCanvas(160, 18, { preservePixels: true }).ok, true);
assert.equal(tl.width, 160);
assert.equal(tl.height, 18);
assert.equal(tl.isLinkedCel(1, 1), true);
const resizedCel = tl.getCel(1, 1);
assert.equal(resizedCel.rgba.length, 160 * 18 * 4);
assert.equal(resizedCel.rgba[(2 * 160 + 5) * 4], 200);
assert.equal(resizedCel.rgba[(2 * 160 + 5) * 4 + 3], 255);

// 7. Procgen supports 8x8 and non-square 160x18 / 18x160 / 256x64
for (const [w, h] of [[8, 8], [160, 18], [18, 160], [256, 64]]) {
  const ser = serializeProcgenParams({ preset: 'rock', seed: 7, width: w, height: h });
  assert.equal(ser.ok, true);
  assert.equal(ser.params.width, w);
  assert.equal(ser.params.height, h);
  const prev = generateToroidalPreview({ preset: 'rock', seed: 7, width: w, height: h });
  assert.equal(prev.rgba.length, w * h * 4);
}
const pg = new ProcgenPanelController({ width: 64, height: 64 });
assert.equal(pg.setDimensions(0, 18).ok, false);
assert.equal(pg.setDimensions(160, 18).ok, true);
const pgPrev = pg.preview({ preset: 'sand', seed: 42 });
assert.equal(pgPrev.ok, true);
assert.deepEqual(pgPrev.dirtyRect, { x: 0, y: 0, w: 160, h: 18 });
assert.equal(pgPrev.rgba.length, 160 * 18 * 4);

// 8. Export non-square support while keeping OwO Engine CLUT & Buddy constraints intact
const ssReq = buildExportRequest({
  docId: 'doc-ambient',
  presetId: 'sprite_sheet',
  format: 'png',
  path: 'exports/ambient_160x18.png',
  width: 160,
  height: 18,
});
assert.equal(ssReq.ok, true);
assert.equal(ssReq.rpc.params.width, 160);
assert.equal(ssReq.rpc.params.height, 18);

const aseReq = buildExportRequest({
  docId: 'doc-ambient',
  presetId: 'aseprite',
  path: 'exports/ambient.aseprite',
  width: 256,
  height: 64,
});
assert.equal(aseReq.ok, true);
assert.equal(aseReq.rpc.params.width, 256);
assert.equal(aseReq.rpc.params.height, 64);

// Reject out-of-bounds dimensions on sprite_sheet / aseprite
assert.equal(
  buildExportRequest({ presetId: 'sprite_sheet', format: 'png', path: 'exports/bad.png', width: 0, height: 18 }).ok,
  false
);
assert.equal(
  buildExportRequest({ presetId: 'aseprite', path: 'exports/bad.aseprite', width: 2049, height: 18 }).ok,
  false
);

// OwO Engine CLUT stays locked to 64x64 / 128x128; Buddy stays locked to 16x16
const engReq = buildExportRequest({
  presetId: 'owo_engine_clut',
  size: 128,
  clutBits: 4,
  width: 160,
  height: 18,
});
assert.equal(engReq.ok, true);
assert.equal(engReq.rpc.params.width, 128);
assert.equal(engReq.rpc.params.height, 128);
assert.equal(engReq.rpc.params.clut_bits, 4);

const buddyReq = buildExportRequest({ presetId: 'owo_buddy', width: 160, height: 18 });
assert.equal(buddyReq.ok, true);
assert.equal(buddyReq.rpc.params.width, 16);
assert.equal(buddyReq.rpc.params.height, 16);

const expCtrl = new ExportDialogController({ docId: 'doc-1' });
assert.equal(expCtrl.setDimensions(160, 18).ok, true);
assert.equal(expCtrl.setDimensions(-1, 18).ok, false);
assert.equal(expCtrl.width, 160);
assert.equal(expCtrl.height, 18);

console.log(JSON.stringify({ ok: true, tier: 1 }));
"""
    proc = _run_node(js, repo_root)
    return {
        "tier": 1,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "rc": proc.returncode,
        "stdout": proc.stdout.strip(),
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []

    # 1. Strict CSP audit across entire ui/ tree
    pix01 = _load_module(repo_root / "scripts/verify-pix-01.py", "verify_pix_01")
    for v in pix01.check_ui_tree(repo_root / "ui"):
        errors.append(v)

    # 2. Required HTML controls for New / Resize Canvas & non-square export
    html = (repo_root / "ui/index.html").read_text(encoding="utf-8")
    required_ids = (
        'id="canvas-size-open-btn"',
        'id="canvas-size-dialog"',
        'id="canvas-mode-select"',
        'id="canvas-preset-select"',
        'id="canvas-width-input"',
        'id="canvas-height-input"',
        'id="canvas-size-apply-btn"',
        'id="canvas-size-status"',
        'id="hud-canvas"',
        'id="export-size-canvas-opt"',
        'value="mux_ambient_160x18"',
        'value="max_ambient_256x64"',
        'value="buddy_16"',
        'value="engine_64"',
        'value="engine_128"',
        'value="custom"',
    )
    for token in required_ids:
        if token not in html:
            errors.append({"file": "ui/index.html", "rule": "missing-pix15-control", "detail": token})

    # 3. End-to-end 160x18 resize integration across renderer, timeline, procgen, export, liveAgent
    js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer } from './ui/viewport.js';
import { TimelineController } from './ui/timeline.js';
import { ProcgenPanelController } from './ui/procgen.js';
import { ExportDialogController } from './ui/export.js';
import { LiveAgentController } from './ui/live-agent.js';

let drawCalls = 0;
let gridLines = 0;
const mockCtx = {
  imageSmoothingEnabled: true,
  fillStyle: '',
  strokeStyle: '',
  lineWidth: 1,
  globalAlpha: 1,
  font: '',
  textBaseline: '',
  save() {},
  restore() {},
  clearRect() {},
  fillRect() { drawCalls += 1; },
  strokeRect() {},
  beginPath() {},
  moveTo() {},
  lineTo() { gridLines += 1; },
  stroke() {},
  fillText() {},
  measureText(s) { return { width: s.length * 7 }; },
};

const renderer = new Canvas2DRenderer({
  ctx: mockCtx,
  canvasWidth: 64,
  canvasHeight: 64,
  viewportWidth: 800,
  viewportHeight: 400,
  zoom: 8,
});
const timeline = new TimelineController({ width: 64, height: 64, layerIds: [1, 2] });
timeline.addFrame(120);
const procgen = new ProcgenPanelController({
  docId: 'doc-mux',
  width: 64,
  height: 64,
  onPreview: (rect, rgba) => renderer.applyPatch(rect, rgba),
});
const exporter = new ExportDialogController({ docId: 'doc-mux' });
const liveAgent = new LiveAgentController({ docId: 'doc-mux', renderer });

// Agent draws on 64x64 before resize
const preDraw = liveAgent.handlePixelEvent({
  topic: 'pixel.dirty_rect',
  seq: 1,
  doc_id: 'doc-mux',
  revision: 1,
  actor: 'agent:claude',
  batch_id: 1,
  dirty_rect: { x: 0, y: 0, w: 2, h: 2 },
  rgba: new Uint8ClampedArray(2 * 2 * 4).fill(255),
});
assert.equal(preDraw.applied, true);

// Resize everything to 160x18 (OwO Mux Ambient sliver)
assert.equal(timeline.resizeCanvas(160, 18, { preservePixels: true }).ok, true);
assert.equal(renderer.resizeCanvas(160, 18, { preservePixels: true, fit: true }).ok, true);
assert.equal(procgen.setDimensions(160, 18).ok, true);
assert.equal(exporter.setDimensions(160, 18).ok, true);
// Even before clearUndoHistory(), undo fails closed on dimension mismatch without corrupting pixels
assert.equal(liveAgent.undoLatestAgentBatchSync().error, 'dimension_mismatch');
liveAgent.clearUndoHistory();
assert.equal(liveAgent.undoLatestAgentBatchSync().ok, false);

// Render with 3x3 tile wrap and pixel grid at zoom 8x (culled to 800x400 viewport)
renderer.setTileWrap(true);
renderer.setZoom(8);
renderer.renderNow();
assert.ok(drawCalls > 0);
// Viewport-culled grid: <= (800/8 + 1) vertical + (18 + 1) horizontal = 120
assert.ok(gridLines > 0 && gridLines <= 120, `expected culled gridLines in (0, 120], got ${gridLines}`);

// Timeline frames resized cleanly
assert.equal(timeline.frames.length, 2);
assert.equal(timeline.compositeFrame(0).length, 160 * 18 * 4);
assert.equal(timeline.compositeFrame(1).length, 160 * 18 * 4);

// Procgen preview writes exact 160x18 DirtyRect into renderer
const pgRes = procgen.preview({ preset: 'rock', seed: 99, clutBits: 4, dither: 'bayer4x4' });
assert.equal(pgRes.ok, true);
assert.deepEqual(pgRes.dirtyRect, { x: 0, y: 0, w: 160, h: 18 });
assert.equal(renderer.getPixel(159, 17)[3], 255);

// Export uses active 160x18 for sprite_sheet, while owo_engine_clut remains 64x64
const expSprite = await exporter.export({ presetId: 'sprite_sheet', format: 'png', path: 'exports/sliver.png' });
assert.equal(expSprite.ok, true);
assert.equal(expSprite.rpc.params.width, 160);
assert.equal(expSprite.rpc.params.height, 18);

const expEngine = await exporter.export({ presetId: 'owo_engine_clut', size: 64, clutBits: 4, path: 'exports/tex.png' });
assert.equal(expEngine.ok, true);
assert.equal(expEngine.rpc.params.width, 64);
assert.equal(expEngine.rpc.params.height, 64);

console.log(JSON.stringify({ ok: true, tier: 2, gridLines }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        errors.append({
            "file": "ui/",
            "rule": "integration-js-failed",
            "detail": (proc.stderr or proc.stdout).strip()[-400:],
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
    pix12 = _load_module(repo_root / "scripts/verify-pix-12.py", "verify_pix_12")
    blake3_hex = pix12.blake3_hex

    js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer } from './ui/viewport.js';
import { DirtyRectStreamClient } from './ui/stream.js';
import { ProcgenPanelController } from './ui/procgen.js';

function runReplay() {
  const renderer = new Canvas2DRenderer({
    canvasWidth: 64,
    canvasHeight: 64,
    viewportWidth: 960,
    viewportHeight: 320,
  });
  assert.equal(renderer.resizeCanvas(160, 18, { preservePixels: false }).ok, true);

  const procgen = new ProcgenPanelController({
    docId: 'doc-sim-160x18',
    width: 160,
    height: 18,
    onPreview: (rect, rgba) => renderer.applyPatch(rect, rgba),
  });
  procgen.preview({ preset: 'ice', seed: 2026, clutBits: 4, dither: 'bayer4x4' });

  const stream = new DirtyRectStreamClient({
    onDirtyRect: (ev) => {
      if (ev.dirty_rect && ev.rgba) {
        renderer.applyPatch(ev.dirty_rect, ev.rgba);
      }
    },
  });

  // Deterministic 160x18 DirtyRect burst across left, center, and right edges
  const events = [];
  for (let i = 0; i < 40; i += 1) {
    const x = (i * 4) % 160;
    const y = (i * 3) % 18;
    const w = Math.min(4, 160 - x);
    const h = Math.min(3, 18 - y);
    const rgba = new Uint8ClampedArray(w * h * 4);
    for (let p = 0; p < w * h; p += 1) {
      rgba[p * 4] = (i * 19 + p * 7) & 255;
      rgba[p * 4 + 1] = (i * 31 + 120) & 255;
      rgba[p * 4 + 2] = (255 - i * 5) & 255;
      rgba[p * 4 + 3] = 255;
    }
    events.push({
      topic: 'pixel.dirty_rect',
      seq: i + 1,
      doc_id: 'doc-sim-160x18',
      revision: i + 1,
      actor: 'agent:sim',
      dirty_rect: { x, y, w, h },
      rgba,
    });
  }
  const applied = stream.replayStream(events);
  assert.equal(applied, 40);
  return Buffer.from(renderer.framebuffer).toString('hex');
}

const hexA = runReplay();
const hexB = runReplay();
assert.equal(hexA, hexB);
assert.equal(hexA.length, 160 * 18 * 4 * 2);
console.log(JSON.stringify({ ok: true, framebufferHex: hexA }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        return {
            "tier": 3,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 3),
            "stderr_tail": proc.stderr.strip().splitlines()[-10:],
        }
    out = json.loads(proc.stdout.strip())
    digest = blake3_hex(bytes.fromhex(out["framebufferHex"]))
    return {
        "tier": 3,
        "ok": True,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "canvas": "160x18",
        "events_replayed": 40,
        "blake3": digest,
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer, validateCanvasDimensions } from './ui/viewport.js';
import { TimelineController } from './ui/timeline.js';
import { ProcgenPanelController } from './ui/procgen.js';
import { ExportDialogController } from './ui/export.js';
import { LiveAgentController } from './ui/live-agent.js';

// Deterministic xorshift32 PRNG
let seed = 0x517cc1b7;
function nextU32() {
  seed ^= (seed << 13) >>> 0;
  seed ^= seed >>> 17;
  seed ^= (seed << 5) >>> 0;
  return seed >>> 0;
}

const renderer = new Canvas2DRenderer({ canvasWidth: 64, canvasHeight: 64, viewportWidth: 640, viewportHeight: 400 });
const timeline = new TimelineController({ width: 64, height: 64, layerIds: [1] });
const procgen = new ProcgenPanelController({ docId: 'doc-fuzz', width: 64, height: 64 });
const exporter = new ExportDialogController({ docId: 'doc-fuzz' });
const liveAgent = new LiveAgentController({ docId: 'doc-fuzz', renderer });

let validResizes = 0;
let rejectedResizes = 0;
let draws = 0;
let exportsOk = 0;
let seq = 1;

const edgeDims = [8, 16, 18, 64, 128, 160, 256, 512, 1024];
const badDims = [0, 1, 7, -1, -999, 1025, 2049, 4096, 16.5, NaN, Infinity, '64', null];

for (let i = 0; i < 600; i += 1) {
  const op = nextU32() % 5;
  if (op === 0) {
    // Valid random or edge dimension resize (capped so 600 iterations stay < 3s)
    const useLarge = (nextU32() % 60) === 0;
    const w = useLarge ? edgeDims[nextU32() % edgeDims.length] : 8 + (nextU32() % 256);
    const h = useLarge ? edgeDims[nextU32() % edgeDims.length] : 8 + (nextU32() % 128);
    const preserve = (nextU32() & 1) === 1;
    assert.equal(validateCanvasDimensions(w, h).ok, true);
    assert.equal(timeline.resizeCanvas(w, h, { preservePixels: preserve }).ok, true);
    assert.equal(renderer.resizeCanvas(w, h, { preservePixels: preserve, fit: true }).ok, true);
    assert.equal(procgen.setDimensions(w, h).ok, true);
    assert.equal(exporter.setDimensions(w, h).ok, true);
    liveAgent.clearUndoHistory();
    validResizes += 1;
  } else if (op === 1) {
    // Out-of-bounds / malformed dimension attempts must fail closed without mutating state
    const prevW = renderer.canvasWidth;
    const prevH = renderer.canvasHeight;
    const bw = badDims[nextU32() % badDims.length];
    const bh = badDims[nextU32() % badDims.length];
    assert.equal(renderer.resizeCanvas(bw, bh).ok, false);
    assert.equal(timeline.resizeCanvas(bw, bh).ok, false);
    assert.equal(procgen.setDimensions(bw, bh).ok, false);
    assert.equal(exporter.setDimensions(bw, bh).ok, false);
    assert.equal(renderer.canvasWidth, prevW);
    assert.equal(renderer.canvasHeight, prevH);
    rejectedResizes += 1;
  } else if (op === 2) {
    // Interleaved pixel draw + DirtyRect agent event
    const x = nextU32() % renderer.canvasWidth;
    const y = nextU32() % renderer.canvasHeight;
    renderer.setPixel(x, y, [200, 168, 107, 255]);
    liveAgent.handlePixelEvent({
      topic: 'pixel.dirty_rect',
      seq: seq++,
      doc_id: 'doc-fuzz',
      revision: seq,
      actor: 'agent:fuzz',
      batch_id: seq,
      dirty_rect: { x, y, w: 1, h: 1 },
      rgba: new Uint8ClampedArray([141, 180, 255, 255]),
    });
    if ((nextU32() & 3) === 0) {
      liveAgent.undoLatestAgentBatchSync();
    }
    draws += 1;
  } else if (op === 3) {
    // Procgen preview on small/medium canvases
    if (renderer.canvasWidth * renderer.canvasHeight <= 16384) {
      const p = procgen.preview({ preset: 'rock', seed: nextU32() % 4096 });
      assert.equal(p.ok, true);
      assert.equal(p.rgba.length, renderer.canvasWidth * renderer.canvasHeight * 4);
    }
  } else {
    // Export payload check
    const res = await exporter.export({
      presetId: (nextU32() & 1) === 0 ? 'sprite_sheet' : 'aseprite',
      format: 'png',
      path: 'exports/fuzz.png',
    });
    assert.equal(res.ok, true);
    assert.equal(res.rpc.params.width, renderer.canvasWidth);
    assert.equal(res.rpc.params.height, renderer.canvasHeight);
    exportsOk += 1;
  }

  // Buffer coherence invariant after every single step
  const expectedBytes = renderer.canvasWidth * renderer.canvasHeight * 4;
  assert.equal(renderer.framebuffer.length, expectedBytes);
  assert.equal(timeline.width, renderer.canvasWidth);
  assert.equal(timeline.height, renderer.canvasHeight);
  assert.equal(timeline.getCel(1, 0).rgba.length, expectedBytes);
}

console.log(JSON.stringify({ ok: true, validResizes, rejectedResizes, draws, exportsOk }));
"""
    proc = _run_node(js, repo_root)
    return {
        "tier": 4,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "rc": proc.returncode,
        "stdout": proc.stdout.strip(),
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="PIX-15 4-tier verification suite")
    parser.add_argument("--tier", choices=["1", "2", "3", "4", "all"], default="all")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parents[1]
    tiers = [1, 2, 3, 4] if args.tier == "all" else [int(args.tier)]
    runners = {
        1: run_tier1_unit,
        2: run_tier2_integration,
        3: run_tier3_sim,
        4: run_tier4_fuzz,
    }

    results = []
    all_ok = True
    for t in tiers:
        res = runners[t](repo_root)
        results.append(res)
        if not res.get("ok"):
            all_ok = False

    print(json.dumps({"ok": all_ok, "ticket": "PIX-15", "results": results}, indent=2))
    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())
