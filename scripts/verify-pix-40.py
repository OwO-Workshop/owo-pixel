#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for Issue #40:
Unified Human+Agent Undo/Redo, Live Agent cel persistence & pixel.read_region hydration,
.opix Save/Open, real UI <-> owo-pixeld sync, and stream/takeover/error hardening.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


def _env_with_cargo() -> dict[str, str]:
    env = dict(os.environ)
    cargo_bin_path = Path.home() / ".cargo" / "bin"
    if (cargo_bin_path / "cargo").is_file():
        cargo_bin = str(cargo_bin_path)
        parts = [p for p in env.get("PATH", "").split(os.pathsep) if p and p != cargo_bin]
        env["PATH"] = os.pathsep.join([cargo_bin, *parts])
    return env


def _run(cmd: list[str], cwd: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=cwd,
        env=_env_with_cargo(),
        capture_output=True,
        text=True,
        check=False,
    )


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
    rust_proc = _run(
        ["cargo", "test", "--locked", "-p", "owo-pixeld", "--test", "tier1_2_3_4_pix40"],
        repo_root,
    )
    if rust_proc.returncode != 0:
        return {
            "tier": 1,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 3),
            "error": "rust tier1_2_3_4_pix40 failed",
            "stdout_tail": rust_proc.stdout.strip().splitlines()[-15:],
            "stderr_tail": rust_proc.stderr.strip().splitlines()[-15:],
        }

    js_unit = r"""
import assert from 'node:assert/strict';
import {
  UnifiedHistoryStack,
  applyCelDelta,
  encodeStandaloneOpix,
  decodeStandaloneOpix,
} from './ui/history.js';
import {
  LiveAgentController,
  MAX_READ_REGION_DIM,
  tileDirtyRect,
  computePulseAlpha,
} from './ui/live-agent.js';
import { DirtyRectStreamClient, parseSseBuffer } from './ui/stream.js';
import { Canvas2DRenderer } from './ui/viewport.js';
import { TimelineController } from './ui/timeline.js';

function makeRenderer(w = 16, h = 16) {
  const ctx = {
    imageSmoothingEnabled: true,
    save() {}, restore() {}, fillRect() {}, strokeRect() {}, beginPath() {},
    moveTo() {}, lineTo() {}, stroke() {}, clearRect() {}, drawImage() {},
    putImageData() {}, createImageData: (cw, ch) => ({ width: cw, height: ch, data: new Uint8ClampedArray(cw * ch * 4) }),
    fillText() {}, measureText: () => ({ width: 20 }), setLineDash() {},
    get fillStyle() { return ''; }, set fillStyle(_) {},
    get strokeStyle() { return ''; }, set strokeStyle(_) {},
    get lineWidth() { return 1; }, set lineWidth(_) {},
    get font() { return ''; }, set font(_) {},
    get globalAlpha() { return 1; }, set globalAlpha(_) {},
  };
  return new Canvas2DRenderer({ ctx, canvasWidth: w, canvasHeight: h, viewportWidth: 256, viewportHeight: 256, zoom: 4 });
}

// 1. UnifiedHistoryStack: Agent batch then Human stroke -> Cmd+Z undoes human first, then agent;
//    and extractAgentBatchUndo preserves pixels overwritten by later human strokes.
{
  const hist = new UnifiedHistoryStack();
  const cel = new Uint8ClampedArray(8 * 8 * 4);
  // Agent batch #10 paints pixel 0 and pixel 1
  const dAgent = new Map([
    [0, [0, 0, 0, 0, 200, 168, 107, 255]],
    [4, [0, 0, 0, 0, 200, 168, 107, 255]],
  ]);
  applyCelDelta(cel, dAgent, 'redo');
  hist.pushCelDelta({ actor: 'agent:a1', batchId: 10, label: 'paint', layerId: 1, frameIndex: 0, canvasWidth: 8, canvasHeight: 8, deltas: dAgent }, true);

  // Human paints pixel 1 (overlapping) and pixel 2
  const dHuman = new Map([
    [4, [200, 168, 107, 255, 10, 20, 30, 255]],
    [8, [0, 0, 0, 0, 10, 20, 30, 255]],
  ]);
  applyCelDelta(cel, dHuman, 'redo');
  hist.pushCelDelta({ actor: 'human', batchId: null, label: 'stroke', layerId: 1, frameIndex: 0, canvasWidth: 8, canvasHeight: 8, deltas: dHuman });

  assert.equal(hist.undoLen(), 2);
  // Targeted agent undo must NOT clobber pixel 1 (overwritten by human) or pixel 2!
  const ext = hist.extractAgentBatchUndo(10);
  assert.ok(ext);
  assert.equal(ext.skippedOverlappingPixels, 1);
  applyCelDelta(cel, ext.safeDeltas, 'undo');
  assert.deepEqual([...cel.slice(0, 4)], [0, 0, 0, 0], 'pixel 0 reverted');
  assert.deepEqual([...cel.slice(4, 8)], [10, 20, 30, 255], 'pixel 1 human stroke preserved');
  assert.deepEqual([...cel.slice(8, 12)], [10, 20, 30, 255], 'pixel 2 human stroke preserved');

  // Unified popUndo undoes human stroke, popRedo restores it
  const popped = hist.popUndo();
  assert.equal(popped.actor, 'human');
  applyCelDelta(cel, popped.deltas, 'undo');
  assert.deepEqual([...cel.slice(8, 12)], [0, 0, 0, 0]);
  const redone = hist.popRedo();
  applyCelDelta(cel, redone.deltas, 'redo');
  assert.deepEqual([...cel.slice(8, 12)], [10, 20, 30, 255]);
}

// 2. tileDirtyRect chunking for > 64x64 rects
{
  const tiles = tileDirtyRect({ x: 10, y: 20, w: 130, h: 70 }, MAX_READ_REGION_DIM);
  assert.equal(tiles.length, 6, '130x70 splits into 3x2 = 6 tiles');
  for (const t of tiles) {
    assert.ok(t.w >= 1 && t.w <= 64);
    assert.ok(t.h >= 1 && t.h <= 64);
  }
}

// 3. pixel.read_region hydration when daemon omits rgba, cel persistence across resize/layer toggle
{
  const timeline = new TimelineController({ width: 80, height: 80, layerIds: [1] });
  const renderer = makeRenderer(80, 80);
  const rpcCalls = [];
  const live = new LiveAgentController({
    docId: 'doc_live_1',
    renderer,
    transport: async (_endpoint, body) => {
      rpcCalls.push(body);
      const { w, h } = body.params;
      const pixels = Array.from({ length: w * h }, () => [200, 168, 107, 255]);
      return { output: { pixels } };
    },
    onApplyPatch: (rect, rgba) => {
      const cel = timeline.getCel(1, 0);
      const deltas = new Map();
      let patched = 0;
      for (let dy = 0; dy < rect.h; dy++) {
        for (let dx = 0; dx < rect.w; dx++) {
          const s = (dy * rect.w + dx) * 4;
          const d = ((rect.y + dy) * 80 + (rect.x + dx)) * 4;
          deltas.set(d, [cel.rgba[d], cel.rgba[d+1], cel.rgba[d+2], cel.rgba[d+3], rgba[s], rgba[s+1], rgba[s+2], rgba[s+3]]);
          cel.rgba.set(rgba.subarray(s, s + 4), d);
          patched++;
        }
      }
      renderer.applyPatch({ x: 0, y: 0, w: 80, h: 80 }, timeline.compositeFrame(0));
      return { deltas, patched, layerId: 1, frameIndex: 0 };
    },
  });

  const res = live.handlePixelEvent({
    topic: 'pixel.dirty_rect',
    seq: 1,
    doc_id: 'doc_live_1',
    revision: 1,
    actor: 'agent:painter',
    batch_id: 5,
    dirty_rect: { x: 0, y: 0, w: 70, h: 70 },
    kind: 'paint_batch',
  });
  assert.equal(res.applied, true);
  assert.equal(res.pendingHydration, true);
  const hRes = await res.hydrationPromise;
  assert.equal(hRes.ok, true);
  assert.equal(hRes.tiles, 4, '70x70 requires 2x2 tiles <= 64x64');
  assert.equal(rpcCalls.length, 4);
  // Verify pixel persisted in timeline cel and survives resize (keep pixels)
  const cel = timeline.getCel(1, 0);
  assert.deepEqual([...cel.rgba.slice(0, 4)], [200, 168, 107, 255]);
  timeline.resizeCanvas(96, 96, { preservePixels: true });
  assert.deepEqual([...timeline.getCel(1, 0).rgba.slice(0, 4)], [200, 168, 107, 255]);
}

// 4. Clock-skew pulse immunity & truncated rgba rejection & explicit RPC error propagation (no local_fallback)
{
  let now = 5000;
  const renderer = makeRenderer(8, 8);
  const rpcErrors = [];
  const live = new LiveAgentController({
    docId: 'doc_err',
    renderer,
    nowMs: () => now,
    transport: async () => { throw new Error('ECONNREFUSED'); },
    onRpcError: (method, msg) => rpcErrors.push({ method, msg }),
  });

  // Truncated rgba rejected cleanly without RangeError
  const trunc = live.handlePixelEvent({
    topic: 'pixel.dirty_rect',
    seq: 1,
    actor: 'agent:bad',
    dirty_rect: { x: 0, y: 0, w: 4, h: 4 },
    rgba: new Uint8ClampedArray(8),
  });
  assert.equal(trunc.applied, false);
  assert.equal(trunc.error, 'invalid_rgba_length');

  // Future daemon ts_ms (+60s skew) must NOT drop the brass pulse
  const okEv = live.handlePixelEvent({
    topic: 'pixel.dirty_rect',
    seq: 2,
    actor: 'agent:skew',
    batch_id: 42,
    ts_ms: now + 60000,
    dirty_rect: { x: 0, y: 0, w: 2, h: 2 },
    rgba: new Uint8ClampedArray(16).fill(200),
  });
  assert.equal(okEv.applied, true);
  const overlay = live.getOverlayState(now + 50);
  assert.equal(overlay.pulses.length, 1);
  assert.ok(overlay.pulses[0].alpha > 0);
  assert.equal(live.undoStack[0].preBurstFramebuffer, undefined, 'no full framebuffer snapshot retained');

  // Failed daemon RPC returns ok: false, mode: daemon_error (NEVER ok: true + local_fallback)
  const undoRes = await live.undoLatestAgentBatch();
  assert.equal(undoRes.ok, false);
  assert.equal(undoRes.mode, 'daemon_error');
  assert.equal(undoRes.localApplied, true);
  assert.equal(rpcErrors.length, 1);
}

// 5. DirtyRectStreamClient lastSeq reset on connect(), epoch rollover, and loopback X-OwO-Token fetch auth
{
  const received = [];
  const stream = new DirtyRectStreamClient({
    onDirtyRect: (ev) => received.push(ev.seq),
  });
  assert.equal(stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: 10, epoch: 'boot1' }), true);
  assert.equal(stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: 5, epoch: 'boot1' }), false);
  // Epoch rollover resets seq cleanly
  assert.equal(stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: 1, epoch: 'boot2' }), true);
  assert.deepEqual(received, [10, 1]);

  // Loopback connect() resets lastSeq AND sends X-OwO-Token via fetch
  const seenHeaders = [];
  globalThis.OwOUI = {
    transport: () => 'loopback',
    getToken: () => '0123456789abcdef0123456789abcdef',
  };
  globalThis.fetch = async (_url, init) => {
    seenHeaders.push(init.headers);
    const enc = new TextEncoder();
    let sent = false;
    return {
      ok: true,
      body: {
        getReader: () => ({
          read: async () => {
            if (sent) return { done: true };
            sent = true;
            return { done: false, value: enc.encode('data: {"topic":"pixel.dirty_rect","seq":0}\n\n') };
          },
        }),
      },
    };
  };
  assert.equal(stream.connect('/api/pixel/events'), true);
  assert.equal(stream.lastSeq, -1, 'connect() must reset lastSeq');
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(seenHeaders.length, 1);
  assert.equal(seenHeaders[0]['X-OwO-Token'], '0123456789abcdef0123456789abcdef');
  assert.equal(received[received.length - 1], 0, 'seq: 0 accepted after reconnect');
  stream.disconnect();
  const parsed = parseSseBuffer('data: {"a":1}\n\ndata: partial');
  assert.deepEqual(parsed.events, ['{"a":1}']);
  assert.equal(parsed.remainder, 'data: partial');
}

// 6. Standalone .opix encode/decode round-trip + fail-closed validation
{
  const rgba = new Uint8ClampedArray(8 * 8 * 4);
  rgba.set([200, 168, 107, 255], 0);
  const encoded = encodeStandaloneOpix({
    width: 8,
    height: 8,
    palette: [[200, 168, 107, 255]],
    layers: [{ id: 1, name: 'L1', visible: true, locked: false, opacity: 255, blendMode: 'normal' }],
    frames: [{ id: 1, durationMs: 100 }],
    tags: [],
    cels: [{ layerId: 1, frameIndex: 0, rgba }],
  });
  const dec = decodeStandaloneOpix(encoded);
  assert.equal(dec.ok, true);
  assert.deepEqual([...dec.doc.cels[0].rgba.slice(0, 4)], [200, 168, 107, 255]);
  // Binary OPIX header rejected with clear daemon-required message
  const binRes = decodeStandaloneOpix(new Uint8Array([0x4f, 0x50, 0x49, 0x58, 0x00, 0x01]));
  assert.equal(binRes.ok, false);
  assert.match(binRes.error, /owo-pixeld/);
}

console.log(JSON.stringify({ ok: true, checks: 6 }));
"""
    js_proc = _run_node(js_unit, repo_root)
    ok = js_proc.returncode == 0
    return {
        "tier": 1,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "rust_ok": True,
        "js_out": js_proc.stdout.strip() if ok else js_proc.stderr.strip(),
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    # End-to-end JS UI shell integration with mock daemon RPC + SSE transport (verifying Escape from input/select,
    # doc_create (no doc-active), human stroke sync, agent read_region cel persistence, Cmd+Z/Cmd+Shift+Z, Save/Open, beforeunload)
    integ_js = r"""
import assert from 'node:assert/strict';

class FakeEl {
  constructor(tag, id = '') {
    this.tagName = tag.toUpperCase();
    this.id = id;
    this.dataset = {};
    this.style = {};
    this.children = [];
    this.classList = { toggle() {}, add() {}, remove() {} };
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
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }
  dispatchEvent(ev) {
    for (const fn of this.listeners.get(ev.type) || []) fn(ev);
  }
  setAttribute() {}
  getAttribute() { return ''; }
  appendChild(c) { this.children.push(c); return c; }
  append(...cs) { this.children.push(...cs); }
  replaceChildren(...cs) { this.children = [...cs]; }
  querySelectorAll() { return []; }
  querySelector() { return null; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 512, height: 512 }; }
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

const elements = new Map([
  ['pixel-canvas', new FakeCanvas('pixel-canvas')],
  ['stream-badge', new FakeEl('span', 'stream-badge')],
  ['lock-badge', new FakeEl('span', 'lock-badge')],
  ['undo-btn', new FakeButton('undo-btn')],
  ['redo-btn', new FakeButton('redo-btn')],
  ['file-open-btn', new FakeButton('file-open-btn')],
  ['file-save-btn', new FakeButton('file-save-btn')],
  ['file-open-input', new FakeInput('file-open-input')],
  ['file-dialog', new FakeDialog('file-dialog')],
  ['file-path-input', new FakeInput('file-path-input')],
  ['file-dialog-status', new FakeEl('p', 'file-dialog-status')],
  ['file-dialog-submit-btn', new FakeButton('file-dialog-submit-btn')],
  ['rpc-error-banner', new FakeEl('div', 'rpc-error-banner')],
  ['rpc-error-text', new FakeEl('span', 'rpc-error-text')],
  ['takeover-banner', new FakeEl('div', 'takeover-banner')],
  ['takeover-banner-text', new FakeEl('span', 'takeover-banner-text')],
]);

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

const rpcLog = [];
const daemonPixels = new Map();
globalThis.OwOUI = {
  transport: () => 'loopback',
  getToken: () => 'abcdef0123456789abcdef0123456789',
  toast: () => {},
  call: async (_ep, body) => {
    rpcLog.push(body);
    if (body.method === 'pixel.doc_create') {
      return { output: { doc_id: 'doc_real_7', width: body.params.width, height: body.params.height } };
    }
    if (body.method === 'pixel.palette_get') {
      return { output: { entries: [[16, 17, 19, 255], [200, 168, 107, 255]] } };
    }
    if (body.method === 'pixel.paint_batch') {
      for (const e of body.params.edits) daemonPixels.set(`${e.x},${e.y}`, e.rgba);
      return { output: { revision: 2 } };
    }
    if (body.method === 'pixel.read_region') {
      const { x, y, w, h } = body.params;
      const pixels = [];
      for (let dy = 0; dy < h; dy++) {
        for (let dx = 0; dx < w; dx++) {
          pixels.push(daemonPixels.get(`${x + dx},${y + dy}`) || [99, 88, 77, 255]);
        }
      }
      return { output: { pixels } };
    }
    if (body.method === 'pixel.doc_save') {
      return { output: { doc_id: body.params.doc_id, path: body.params.path, bytes: 128 } };
    }
    if (body.method === 'pixel.doc_open') {
      return {
        output: {
          doc_id: 'doc_opened_8',
          width: 16,
          height: 16,
          layers: [{ id: 1, name: 'Layer 1', visible: true, locked: false, opacity: 255, blend_mode: 'normal' }],
          frames: [{ id: 1, duration_ms: 100 }],
          tags: [],
          palette: [[200, 168, 107, 255]],
        },
      };
    }
    return { output: { ok: true } };
  },
};
globalThis.fetch = async () => ({
  ok: true,
  body: { getReader: () => ({ read: async () => ({ done: true }) }) },
});

await import('./ui/app.js');
await new Promise((r) => setTimeout(r, 30));

const shell = globalThis.__owoPixelShell;
assert.equal(shell.state.docId, 'doc_real_7', 'must use real daemon doc_id, never doc-active');
assert.equal(shell.state.connectionMode, 'connected');
assert.match(elements.get('stream-badge').textContent, /doc_real_7/);

// 1. Agent paints via stream without rgba -> UI hydrates via pixel.read_region into cel
daemonPixels.set('4,4', [255, 0, 128, 255]);
shell.stream.ingestEvent({
  topic: 'pixel.dirty_rect',
  seq: 1,
  doc_id: 'doc_real_7',
  revision: 3,
  actor: 'agent:bot',
  batch_id: 99,
  dirty_rect: { x: 4, y: 4, w: 1, h: 1 },
  kind: 'paint_batch',
});
await new Promise((r) => setTimeout(r, 30));
const cel = shell.timeline.getCel(1, 0);
const off44 = (4 * 64 + 4) * 4;
assert.deepEqual([...cel.rgba.slice(off44, off44 + 4)], [255, 0, 128, 255], 'agent pixel persisted into cel');

// 2. Toggle layer visibility off & on -> agent pixel STILL preserved!
shell.layerOps.setLayerVisible(1, false);
shell.layerOps.setLayerVisible(1, true);
assert.deepEqual([...shell.renderer.getPixel(4, 4)], [255, 0, 128, 255], 'agent pixel survives layer toggle');

// 3. Resize canvas (keep pixels) -> agent pixel STILL preserved, and Cmd+Z undoes resize!
assert.equal(shell.resizeDocument(32, 32, { mode: 'resize' }).ok, true);
assert.deepEqual([...shell.renderer.getPixel(4, 4)], [255, 0, 128, 255], 'agent pixel survives resize');
await shell.undoUnified();
assert.equal(shell.renderer.canvasWidth, 64, 'Cmd+Z restored 64x64');
await shell.redoUnified();
assert.equal(shell.renderer.canvasWidth, 32, 'Cmd+Shift+Z redid 32x32');
await shell.undoUnified();

// 4. Escape inside <input> and <select> STILL engages Instant Human Takeover Lock!
const inputTarget = new FakeInput('brush-size-input');
const selectTarget = new FakeSelect('theme-select');
assert.equal(shell.liveAgent.takeover.active, false);
for (const fn of docListeners.get('keydown') || []) {
  fn({ key: 'Escape', target: inputTarget, metaKey: false, ctrlKey: false, altKey: false, preventDefault() {} });
}
assert.equal(shell.liveAgent.takeover.active, true, 'Escape inside <input> must engage takeover');
await shell.liveAgent.releaseTakeover('human');
for (const fn of docListeners.get('keydown') || []) {
  fn({ key: 'Escape', target: selectTarget, metaKey: false, ctrlKey: false, altKey: false, preventDefault() {} });
}
assert.equal(shell.liveAgent.takeover.active, true, 'Escape inside <select> must engage takeover');

// 5. beforeunload guard when dirty, cleared on Save (.opix), and Open (.opix) hydrates new doc
assert.equal(shell.state.dirty, true);
let prevented = false;
for (const fn of winListeners.get('beforeunload') || []) {
  const ev = { preventDefault() { prevented = true; }, returnValue: undefined };
  fn(ev);
}
assert.equal(prevented, true, 'beforeunload must guard unsaved edits');
const saveRes = await shell.saveProject('art/test.opix');
assert.equal(saveRes.ok, true);
assert.equal(shell.state.dirty, false);

const openRes = await shell.openProjectFromPath('art/test.opix');
assert.equal(openRes.ok, true);
assert.equal(shell.state.docId, 'doc_opened_8');
assert.equal(shell.renderer.canvasWidth, 16);
shell.stream.disconnect();

console.log(JSON.stringify({ ok: true, rpcCount: rpcLog.length }));
"""
    proc = _run_node(integ_js, repo_root)
    ok = proc.returncode == 0
    return {
        "tier": 2,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "out": proc.stdout.strip() if ok else proc.stderr.strip(),
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    sim_js = r"""
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { UnifiedHistoryStack, applyCelDelta, MAX_HISTORY_BYTES } from './ui/history.js';
import { LiveAgentController } from './ui/live-agent.js';
import { TimelineController } from './ui/timeline.js';
import { Canvas2DRenderer } from './ui/viewport.js';

function runSim() {
  const ctx = {
    imageSmoothingEnabled: true,
    save() {}, restore() {}, fillRect() {}, strokeRect() {}, beginPath() {},
    moveTo() {}, lineTo() {}, stroke() {}, clearRect() {}, drawImage() {},
    putImageData() {}, createImageData: (w, h) => ({ width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }),
    fillText() {}, measureText: () => ({ width: 20 }), setLineDash() {},
  };
  const timeline = new TimelineController({ width: 32, height: 32, layerIds: [1] });
  const renderer = new Canvas2DRenderer({ ctx, canvasWidth: 32, canvasHeight: 32, viewportWidth: 256, viewportHeight: 256, zoom: 4 });
  const history = new UnifiedHistoryStack();
  let clock = 1000;

  const live = new LiveAgentController({
    docId: 'doc_sim',
    renderer,
    nowMs: () => clock,
    onApplyPatch: (rect, rgba, meta) => {
      const cel = timeline.getCel(1, 0);
      const deltas = new Map();
      let patched = 0;
      for (let dy = 0; dy < rect.h; dy++) {
        for (let dx = 0; dx < rect.w; dx++) {
          const s = (dy * rect.w + dx) * 4;
          const d = ((rect.y + dy) * 32 + (rect.x + dx)) * 4;
          deltas.set(d, [cel.rgba[d], cel.rgba[d+1], cel.rgba[d+2], cel.rgba[d+3], rgba[s], rgba[s+1], rgba[s+2], rgba[s+3]]);
          cel.rgba.set(rgba.subarray(s, s + 4), d);
          patched++;
        }
      }
      history.pushCelDelta({ actor: meta.actor, batchId: meta.batchId, label: meta.label, layerId: 1, frameIndex: 0, canvasWidth: 32, canvasHeight: 32, dirtyRect: rect, deltas }, true);
      renderer.applyPatch({ x: 0, y: 0, w: 32, h: 32 }, timeline.compositeFrame(0));
      return { deltas, patched, layerId: 1, frameIndex: 0 };
    },
  });

  // Deterministic interleaved Agent batches + Human strokes + Undo + Redo
  for (let i = 0; i < 40; i++) {
    clock += 17;
    if (i % 3 === 0) {
      const x = (i * 5) % 28;
      const y = (i * 7) % 28;
      const rgba = new Uint8ClampedArray(16);
      for (let p = 0; p < 16; p += 4) { rgba[p] = (i * 19) & 255; rgba[p+1] = 168; rgba[p+2] = 107; rgba[p+3] = 255; }
      live.handlePixelEvent({
        topic: 'pixel.dirty_rect', seq: i + 1, actor: 'agent:sim', batch_id: Math.floor(i / 6),
        dirty_rect: { x, y, w: 2, h: 2 }, rgba,
      });
    } else if (i % 3 === 1) {
      const cel = timeline.getCel(1, 0);
      const off = (((i * 3) % 32) * 32 + ((i * 11) % 32)) * 4;
      const d = new Map([[off, [cel.rgba[off], cel.rgba[off+1], cel.rgba[off+2], cel.rgba[off+3], 141, 180, 255, 255]]]);
      applyCelDelta(cel.rgba, d, 'redo');
      history.pushCelDelta({ actor: 'human', batchId: null, label: 'stroke', layerId: 1, frameIndex: 0, canvasWidth: 32, canvasHeight: 32, deltas: d });
      renderer.applyPatch({ x: 0, y: 0, w: 32, h: 32 }, timeline.compositeFrame(0));
    } else if (history.canUndo()) {
      const e = history.popUndo();
      applyCelDelta(timeline.getCel(1, 0).rgba, e.deltas, 'undo');
      renderer.applyPatch({ x: 0, y: 0, w: 32, h: 32 }, timeline.compositeFrame(0));
      if (i % 6 === 5 && history.canRedo()) {
        const r = history.popRedo();
        applyCelDelta(timeline.getCel(1, 0).rgba, r.deltas, 'redo');
        renderer.applyPatch({ x: 0, y: 0, w: 32, h: 32 }, timeline.compositeFrame(0));
      }
    }
    // Zero divergence invariant: cel composite MUST equal renderer.framebuffer at every step
    const comp = timeline.compositeFrame(0);
    assert.equal(Buffer.compare(Buffer.from(comp), Buffer.from(renderer.framebuffer)), 0);
    assert.ok(history.totalBytes() <= MAX_HISTORY_BYTES);
    for (const u of live.undoStack) {
      assert.equal(u.preBurstFramebuffer, undefined);
    }
  }
  const digest = crypto.createHash('sha256').update(Buffer.from(renderer.framebuffer)).digest('hex');
  return { digest, undoLen: history.undoLen(), bytes: history.totalBytes() };
}

const a = runSim();
const b = runSim();
assert.equal(a.digest, b.digest, 'simulation must be bit-identical across runs');
console.log(JSON.stringify({ ok: true, ...a }));
"""
    proc = _run_node(sim_js, repo_root)
    ok = proc.returncode == 0
    return {
        "tier": 3,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "out": proc.stdout.strip() if ok else proc.stderr.strip(),
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    # Static strict CSP audit on ui/index.html and ui/*.js
    index_html = (repo_root / "ui" / "index.html").read_text(encoding="utf-8")
    csp_violations: list[str] = []
    if re.search(r"\bon[a-z]+\s*=", index_html, re.IGNORECASE):
        csp_violations.append("inline on*= handler in ui/index.html")
    if re.search(r"<script(?![^>]*\bsrc=)[^>]*>", index_html, re.IGNORECASE):
        csp_violations.append("inline <script> in ui/index.html")
    if re.search(r"https?://", index_html, re.IGNORECASE):
        csp_violations.append("external URL in ui/index.html")
    for js_file in (repo_root / "ui").glob("*.js"):
        src = js_file.read_text(encoding="utf-8")
        if "WebAssembly" in src or "eval(" in src or "new Function(" in src:
            csp_violations.append(f"disallowed WASM/eval in {js_file.name}")

    fuzz_js = r"""
import assert from 'node:assert/strict';
import { LiveAgentController } from './ui/live-agent.js';
import { DirtyRectStreamClient } from './ui/stream.js';
import { Canvas2DRenderer } from './ui/viewport.js';

const ctx = {
  imageSmoothingEnabled: true,
  save() {}, restore() {}, fillRect() {}, strokeRect() {}, beginPath() {},
  moveTo() {}, lineTo() {}, stroke() {}, clearRect() {}, drawImage() {},
  putImageData() {}, createImageData: (w, h) => ({ width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }),
  fillText() {}, measureText: () => ({ width: 20 }), setLineDash() {},
};
const renderer = new Canvas2DRenderer({ ctx, canvasWidth: 16, canvasHeight: 16, viewportWidth: 128, viewportHeight: 128, zoom: 4 });
let now = 10000;
const live = new LiveAgentController({ docId: 'doc_fuzz', renderer, nowMs: () => now });
const stream = new DirtyRectStreamClient({ onDirtyRect: (ev) => live.handlePixelEvent(ev) });

let state = 0x12345678;
function rng() {
  state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
  return state;
}

const OPS = 2000;
for (let i = 0; i < OPS; i++) {
  now += (rng() % 5);
  const kind = rng() % 6;
  if (kind === 0) {
    // Truncated or oversized rgba
    const w = 1 + (rng() % 8);
    const h = 1 + (rng() % 8);
    const badLen = rng() % 2 === 0 ? Math.max(0, w * h * 4 - 4) : w * h * 4 + 12;
    live.handlePixelEvent({
      topic: 'pixel.dirty_rect',
      seq: i + 1,
      actor: 'agent:fuzz',
      dirty_rect: { x: 0, y: 0, w, h },
      rgba: new Uint8ClampedArray(badLen),
      ts_ms: (rng() % 2 === 0 ? now + 999999 : -5000),
    });
  } else if (kind === 1) {
    // Out-of-order / reset seq & epoch rollover
    stream.ingestEvent({
      topic: 'pixel.dirty_rect',
      seq: rng() % 50,
      epoch: `e${rng() % 4}`,
      actor: 'agent:fuzz',
      dirty_rect: { x: 0, y: 0, w: 2, h: 2 },
      rgba: new Uint8ClampedArray(16).fill(255),
    });
  } else if (kind === 2) {
    // Rapid takeover engage / agent release attempt (must fail closed)
    live.takeover.engage('human', 'escape_key', now);
    assert.equal(live.takeover.release('agent:evil', now).ok, false);
  } else if (kind === 3) {
    live.takeover.release('human', now);
  } else if (kind === 4) {
    live.undoLatestAgentBatchSync();
  } else {
    live.getOverlayState(now);
  }
}
console.log(JSON.stringify({ ok: true, ops: OPS }));
"""
    proc = _run_node(fuzz_js, repo_root)
    ok = proc.returncode == 0 and len(csp_violations) == 0
    return {
        "tier": 4,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "csp_violations": csp_violations,
        "out": proc.stdout.strip() if proc.returncode == 0 else proc.stderr.strip(),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="4-Tier verification suite for Issue #40")
    parser.add_argument("--tier", choices=["1", "2", "3", "4", "all"], default="all")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    tiers = [1, 2, 3, 4] if args.tier == "all" else [int(args.tier)]
    runners = {
        1: run_tier1_unit,
        2: run_tier2_integration,
        3: run_tier3_sim,
        4: run_tier4_fuzz,
    }
    results = [runners[t](repo_root) for t in tiers]
    all_ok = all(r["ok"] for r in results)
    summary = {
        "ticket": "PIX-40",
        "ok": all_ok,
        "tiers": results,
    }
    print(json.dumps(summary, indent=2))
    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())
