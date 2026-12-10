#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for Issue #37:
Timeline playback, scrubbing, tag CRUD, strict duration validation, Link Cel UX,
FPS & onion-skin opacity controls, and staging-canvas onion-skin rendering.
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
    raise RuntimeError("node runtime not found; required for #37 JS verification")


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
  TimelineController,
  parseStrictFrameDurationMs,
  durationMsToFps,
  fpsToDurationMs,
  clampFrameDurationMs,
} from './ui/timeline.js';

// 1. Tag CRUD: addTag, updateTag, deleteTag
const tl = new TimelineController({ width: 16, height: 16, layerIds: [1, 2] });
tl.addFrame(100);
tl.addFrame(120);
tl.addFrame(80);
assert.equal(tl.frames.length, 4);

assert.equal(tl.addTag({ name: 'idle', from: 0, to: 1, direction: 'forward' }).ok, true);
assert.equal(tl.addTag({ name: 'walk', from: 1, to: 3, direction: 'ping_pong' }).ok, true);
assert.equal(tl.setActiveTag('idle'), true);

// Rename and narrow active tag via updateTag
const upd = tl.updateTag('idle', { name: 'idle_v2', from: 0, to: 2, direction: 'reverse' });
assert.equal(upd.ok, true);
assert.equal(tl.activeTag, 'idle_v2', 'activeTag must follow renamed tag');
assert.equal(tl.effectiveDirection(), 'reverse');
assert.deepEqual(tl.activeSequence(), [2, 1, 0]);

// Duplicate name collision rejected fail-closed
const dup = tl.updateTag('idle_v2', { name: 'walk', from: 0, to: 2, direction: 'forward' });
assert.equal(dup.ok, false);
assert.equal(tl.activeTag, 'idle_v2');

// Out-of-bounds update rejected
assert.equal(tl.updateTag('idle_v2', { name: 'idle_v2', from: 0, to: 99, direction: 'forward' }).ok, false);
assert.equal(tl.updateTag('missing', { name: 'x', from: 0, to: 1, direction: 'forward' }).ok, false);

// Delete active tag clears activeTag cleanly
assert.equal(tl.deleteTag('idle_v2'), true);
assert.equal(tl.activeTag, null);
assert.equal(tl.tags.length, 1);
assert.equal(tl.deleteTag('idle_v2'), false);

// 2. Non-looping play() rewind after finishing at end of sequence
const nl = new TimelineController({ width: 8, height: 8, layerIds: [1] });
nl.addFrame(50);
nl.addFrame(50);
nl.setFrameDuration(0, 50);
nl.setLooping(false);
nl.play();
nl.advanceMs(50);
assert.equal(nl.activeFrameIndex, 1);
nl.advanceMs(100);
assert.equal(nl.state, 'stopped');
assert.equal(nl.activeFrameIndex, 2);
assert.equal(nl.sequencePos, 2);

// Re-pressing play() from stopped-at-end must rewind to 0 and report frameChanged: true
const rewindSnap = nl.play();
assert.equal(rewindSnap.frameChanged, true, 'non-looping play() rewind must report frameChanged: true');
assert.equal(nl.state, 'playing');
assert.equal(nl.sequencePos, 0);
assert.equal(nl.activeFrameIndex, 0);
assert.equal(nl.accumulatedMs, 0);
nl.advanceMs(50);
assert.equal(nl.state, 'playing');
assert.equal(nl.activeFrameIndex, 1);

// Pausing on last frame must NOT rewind when resumed
nl.advanceMs(40);
nl.pause();
assert.equal(nl.state, 'paused');
assert.equal(nl.activeFrameIndex, 1);
nl.play();
assert.equal(nl.activeFrameIndex, 1, 'resuming from pause must not rewind');

// 3. setDirection() with and without active tag
const dt = new TimelineController({ width: 8, height: 8, layerIds: [1] });
dt.addFrame(100);
dt.addFrame(100);
dt.addTag({ name: 'run', from: 0, to: 2, direction: 'forward' });
dt.setActiveTag('run');
assert.equal(dt.effectiveDirection(), 'forward');
assert.deepEqual(dt.activeSequence(), [0, 1, 2]);
assert.equal(dt.setDirection('reverse'), true);
assert.equal(dt.effectiveDirection(), 'reverse');
assert.equal(dt.tags[0].direction, 'reverse');
assert.deepEqual(dt.activeSequence(), [2, 1, 0]);
assert.equal(dt.activeFrameIndex, 2, 'setDirection with active tag must sync immediately');
assert.equal(dt.setDirection('invalid_dir'), false);

dt.setActiveTag(null);
assert.equal(dt.effectiveDirection(), 'forward', 'global direction untouched by active-tag edit');
assert.equal(dt.setDirection('ping_pong'), true);
assert.equal(dt.effectiveDirection(), 'ping_pong');
assert.deepEqual(dt.activeSequence(), [0, 1, 2, 1]);

// 4. deleteFrame() resets accumulatedMs
const df = new TimelineController({ width: 8, height: 8, layerIds: [1] });
df.addFrame(100);
df.addFrame(100);
df.play();
df.advanceMs(45);
assert.equal(df.accumulatedMs, 45);
assert.equal(df.deleteFrame(2), true);
assert.equal(df.accumulatedMs, 0, 'deleteFrame must reset accumulatedMs');

// 5. insertFrame() preserves & expands activeTag and shifts later tags
const ins = new TimelineController({ width: 8, height: 8, layerIds: [1] });
ins.addFrame(100);
ins.addFrame(100);
ins.addFrame(100); // 4 frames: 0,1,2,3
ins.addTag({ name: 'a', from: 0, to: 1, direction: 'forward' });
ins.addTag({ name: 'b', from: 2, to: 3, direction: 'forward' });
ins.setActiveTag('a');
ins.seekFrame(1);
const inserted = ins.insertFrame(2, 150, 1);
assert.ok(inserted && inserted.durationMs === 150);
assert.equal(ins.frames.length, 5);
assert.equal(ins.activeTag, 'a', 'activeTag must remain active after insertFrame');
assert.deepEqual(ins.tags[0], { name: 'a', from: 0, to: 2, direction: 'forward' });
assert.deepEqual(ins.tags[1], { name: 'b', from: 3, to: 4, direction: 'forward' });

// 6. Strict duration validation & FPS helpers
assert.equal(parseStrictFrameDurationMs(250).ok, true);
assert.equal(parseStrictFrameDurationMs('250').durationMs, 250);
for (const bad of ['', '   ', 'abc', '12.5', 12.5, 0, '0', -10, '-10', 60001, '60001', NaN, Infinity, null, undefined, true]) {
  assert.equal(parseStrictFrameDurationMs(bad).ok, false, `must reject invalid duration ${String(bad)}`);
}
const sd = new TimelineController({ width: 8, height: 8, layerIds: [1] });
assert.equal(sd.setFrameDuration(0, 250), true);
assert.equal(sd.frames[0].durationMs, 250);
assert.equal(sd.setFrameDuration(0, ''), false);
assert.equal(sd.setFrameDuration(0, NaN), false);
assert.equal(sd.setFrameDuration(0, 0), false);
assert.equal(sd.setFrameDuration(0, 99999), false);
assert.equal(sd.frames[0].durationMs, 250, 'invalid duration must not mutate frame timing');
assert.equal(clampFrameDurationMs(0), 1, 'clampFrameDurationMs preserved');
assert.equal(durationMsToFps(100), 10);
assert.equal(durationMsToFps(50), 20);
assert.equal(fpsToDurationMs(10).durationMs, 100);
assert.equal(fpsToDurationMs(24).durationMs, 42);
assert.equal(fpsToDurationMs(0).ok, false);
assert.equal(fpsToDurationMs('').ok, false);
assert.equal(fpsToDurationMs(1001).ok, false);

// 7. Non-adjacent linkCel()
const lk = new TimelineController({ width: 4, height: 4, layerIds: [1] });
lk.addFrame(100);
lk.addFrame(100);
lk.addFrame(100);
lk.getCel(1, 0).rgba[0] = 77;
lk.getCel(1, 0).rgba[3] = 255;
assert.equal(lk.linkCel(1, 3, 0), true, 'Frame 4 -> Frame 1 non-adjacent link');
assert.equal(lk.isLinkedCel(1, 3), true);
assert.equal(lk.getCel(1, 3).rgba[0], 77);
assert.equal(lk.unlinkCel(1, 3), true);
assert.equal(lk.isLinkedCel(1, 3), false);

console.log(JSON.stringify({ ok: true, checks: 7 }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        raise RuntimeError(f"Tier 1 unit failed:\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}")
    return {
        "tier": "unit",
        "ok": True,
        "duration_ms": int((time.monotonic() - t0) * 1000),
        "details": json.loads(proc.stdout.strip().splitlines()[-1]),
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    pix01 = _load_module(repo_root / "scripts/verify-pix-01.py", "verify_pix_01")
    csp_issues = pix01.check_ui_tree(repo_root / "ui")
    if csp_issues:
        raise RuntimeError(f"Strict CSP violations: {csp_issues}")

    html = (repo_root / "ui/index.html").read_text(encoding="utf-8")
    for required_id in (
        'id="timeline-tag-dialog"',
        'id="timeline-tag-name-input"',
        'id="timeline-tag-from-input"',
        'id="timeline-tag-to-input"',
        'id="timeline-tag-dir-select"',
        'id="timeline-tag-save-btn"',
        'id="timeline-tag-delete-btn"',
        'id="timeline-edit-tag-btn"',
        'id="timeline-del-tag-btn"',
        'id="timeline-link-source-select"',
        'id="timeline-fps-input"',
        'id="onion-opacity-input"',
        'id="onion-opacity-readout"',
    ):
        if required_id not in html:
            raise RuntimeError(f"ui/index.html missing required control {required_id}")

    js = r"""
import assert from 'node:assert/strict';

class MockClassList {
  constructor() { this._set = new Set(); }
  toggle(cls, force) {
    if (force === undefined) {
      if (this._set.has(cls)) { this._set.delete(cls); return false; }
      this._set.add(cls); return true;
    }
    if (force) { this._set.add(cls); return true; }
    this._set.delete(cls); return false;
  }
  contains(cls) { return this._set.has(cls); }
}

class MockEl {
  constructor(tag, id = '') {
    this.tagName = tag.toUpperCase();
    this.id = id;
    this.children = [];
    this.parentNode = null;
    this.dataset = {};
    this.attrs = {};
    this.listeners = new Map();
    this.classList = new MockClassList();
    this.className = '';
    this.textContent = '';
    this.value = '';
    this.disabled = false;
    this.hidden = false;
    this.open = false;
    this.title = '';
    this.replaceChildrenCount = 0;
  }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  getAttribute(k) { return this.attrs[k] ?? null; }
  appendChild(c) { c.parentNode = this; this.children.push(c); return c; }
  append(...nodes) { for (const n of nodes) this.appendChild(n); }
  replaceChildren(...nodes) {
    this.replaceChildrenCount += 1;
    this.children = [];
    for (const n of nodes) this.appendChild(n);
  }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }
  dispatchEvent(ev) {
    ev.target = ev.target ?? this;
    ev.currentTarget = this;
    ev.preventDefault = ev.preventDefault || (() => {});
    ev.stopPropagation = ev.stopPropagation || (() => {});
    for (const fn of (this.listeners.get(ev.type) || [])) fn(ev);
    if (ev.bubbles && this.parentNode) {
      this.parentNode.dispatchEvent(ev);
    }
  }
  click() {
    if (this.disabled) return;
    this.dispatchEvent({ type: 'click', bubbles: true });
  }
  focus() { globalThis.document.activeElement = this; }
  blur() { if (globalThis.document.activeElement === this) globalThis.document.activeElement = null; }
  select() {}
  showModal() { this.open = true; }
  close() { this.open = false; }
  closest(sel) {
    let cur = this;
    while (cur) {
      if (sel === '[data-frame-index]' && cur.dataset && cur.dataset.frameIndex !== undefined) return cur;
      cur = cur.parentNode;
    }
    return null;
  }
  querySelectorAll(sel) {
    const out = [];
    const walk = (n) => {
      for (const c of n.children) {
        if (sel === '.pixel-ruler-cell' && c.className.includes('pixel-ruler-cell')) out.push(c);
        else if (sel === '.pixel-cel-cell' && c.className.includes('pixel-cel-cell')) out.push(c);
        else if (sel === '.pixel-tag-chip' && c.className.includes('pixel-tag-chip')) out.push(c);
        walk(c);
      }
    };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
}

class MockCanvas extends MockEl {
  constructor(id = '') {
    super('canvas', id);
    this.width = 512;
    this.height = 512;
    this.clientWidth = 512;
    this.clientHeight = 512;
  }
  getBoundingClientRect() { return { left: 0, top: 0, width: 512, height: 512 }; }
  getContext() {
    return {
      imageSmoothingEnabled: false,
      clearRect() {}, fillRect() {}, strokeRect() {}, drawImage() {},
      save() {}, restore() {}, beginPath() {}, moveTo() {}, lineTo() {}, stroke() {},
      setLineDash() {}, measureText() { return { width: 10 }; }, fillText() {},
      createImageData(w, h) { return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }; },
      putImageData() {},
    };
  }
}

globalThis.HTMLCanvasElement = MockCanvas;
globalThis.HTMLButtonElement = class extends MockEl {};
globalThis.HTMLInputElement = class extends MockEl {};
globalThis.HTMLSelectElement = class extends MockEl {};
globalThis.HTMLTextAreaElement = class extends MockEl {};
globalThis.HTMLDialogElement = class extends MockEl {};

const byId = new Map();
function makeEl(tag, id, initVal = '') {
  let el;
  if (tag === 'canvas') el = new MockCanvas(id);
  else if (tag === 'button') el = new globalThis.HTMLButtonElement(tag, id);
  else if (tag === 'input') el = new globalThis.HTMLInputElement(tag, id);
  else if (tag === 'select') el = new globalThis.HTMLSelectElement(tag, id);
  else if (tag === 'dialog') el = new globalThis.HTMLDialogElement(tag, id);
  else el = new MockEl(tag, id);
  el.value = initVal;
  byId.set(id, el);
  return el;
}

makeEl('canvas', 'pixel-canvas');
makeEl('span', 'hud-frame');
makeEl('span', 'hud-canvas');
makeEl('span', 'hud-dirty');
makeEl('span', 'zoom-readout');
makeEl('button', 'timeline-prev-btn');
makeEl('button', 'timeline-play-btn');
makeEl('button', 'timeline-stop-btn');
makeEl('button', 'timeline-next-btn');
makeEl('button', 'timeline-loop-btn');
makeEl('select', 'timeline-dir-select', 'forward');
makeEl('button', 'timeline-add-frame-btn');
makeEl('button', 'timeline-dup-frame-btn');
makeEl('button', 'timeline-del-frame-btn');
makeEl('button', 'timeline-link-cel-btn');
makeEl('select', 'timeline-link-source-select', '');
makeEl('input', 'timeline-duration-input', '100');
makeEl('input', 'timeline-fps-input', '10');
makeEl('select', 'timeline-tag-select', '');
makeEl('button', 'timeline-add-tag-btn');
makeEl('button', 'timeline-edit-tag-btn');
makeEl('button', 'timeline-del-tag-btn');
makeEl('div', 'timeline-tag-bars');
makeEl('div', 'timeline-grid');
makeEl('div', 'onion-skin-group');
makeEl('button', 'onion-skin-toggle');
makeEl('input', 'onion-prev-input', '1');
makeEl('input', 'onion-next-input', '1');
makeEl('input', 'onion-opacity-input', '35');
makeEl('span', 'onion-opacity-readout');
makeEl('dialog', 'timeline-tag-dialog');
makeEl('h2', 'timeline-tag-dialog-title');
makeEl('input', 'timeline-tag-name-input', '');
makeEl('input', 'timeline-tag-from-input', '1');
makeEl('input', 'timeline-tag-to-input', '1');
makeEl('select', 'timeline-tag-dir-select', 'forward');
makeEl('p', 'timeline-tag-status');
makeEl('button', 'timeline-tag-save-btn');
makeEl('button', 'timeline-tag-delete-btn');
makeEl('button', 'timeline-tag-cancel-btn');
makeEl('button', 'timeline-tag-close-btn');

const docListeners = new Map();
const rafQueue = [];
globalThis.window = { addEventListener() {}, devicePixelRatio: 1 };
globalThis.requestAnimationFrame = (cb) => { rafQueue.push(cb); return rafQueue.length; };
globalThis.cancelAnimationFrame = () => {};
globalThis.document = {
  readyState: 'complete',
  activeElement: null,
  documentElement: { dataset: {} },
  getElementById(id) { return byId.get(id) || null; },
  createElement(tag) {
    if (tag === 'canvas') return new MockCanvas();
    if (tag === 'button') return new globalThis.HTMLButtonElement(tag);
    if (tag === 'input') return new globalThis.HTMLInputElement(tag);
    if (tag === 'select') return new globalThis.HTMLSelectElement(tag);
    return new MockEl(tag);
  },
  querySelector() { return null; },
  querySelectorAll() { return []; },
  addEventListener(type, fn) {
    if (!docListeners.has(type)) docListeners.set(type, []);
    docListeners.get(type).push(fn);
  },
  dispatchKey(key, target = null, opts = {}) {
    const ev = {
      type: 'keydown',
      key,
      target: target || { tagName: 'BODY' },
      metaKey: Boolean(opts.metaKey),
      ctrlKey: Boolean(opts.ctrlKey),
      altKey: Boolean(opts.altKey),
      shiftKey: Boolean(opts.shiftKey),
      preventDefault() {},
      stopPropagation() {},
    };
    for (const fn of (docListeners.get('keydown') || [])) fn(ev);
  },
};

await import('./ui/app.js');
const shell = globalThis.__owoPixelShell;
const { timeline } = shell;

// A. Link Cel disabled on Frame 1 when only 1 frame exists
assert.equal(byId.get('timeline-link-cel-btn').disabled, true, 'Link Cel disabled with only 1 frame');
assert.equal(byId.get('timeline-link-source-select').disabled, true);

// Add 3 more frames (total 4)
byId.get('timeline-add-frame-btn').click();
byId.get('timeline-add-frame-btn').click();
byId.get('timeline-add-frame-btn').click();
assert.equal(timeline.frames.length, 4);

// B. Link Cel supports non-adjacent frames (Frame 4 -> Frame 1) and Frame 1 -> Frame 3
timeline.seekFrame(3);
shell.timelineOps.refreshTimelineView();
byId.get('timeline-link-source-select').value = '0';
byId.get('timeline-link-cel-btn').click();
assert.equal(timeline.isLinkedCel(1, 3), true, 'Frame 4 linked to Frame 1');
assert.equal(timeline.getCel(1, 3).celId, timeline.getCel(1, 0).celId);

// C. Strict duration input validation restores previous valid value
const durInput = byId.get('timeline-duration-input');
durInput.value = '250';
durInput.dispatchEvent({ type: 'change' });
assert.equal(timeline.frames[3].durationMs, 250);
assert.equal(byId.get('timeline-fps-input').value, '4');

durInput.value = '';
durInput.dispatchEvent({ type: 'change' });
assert.equal(timeline.frames[3].durationMs, 250, 'empty duration must not write 1ms');
assert.equal(durInput.value, '250', 'empty duration must restore previous valid value');

durInput.value = 'not-a-number';
durInput.dispatchEvent({ type: 'change' });
assert.equal(timeline.frames[3].durationMs, 250, 'NaN duration must not write 100ms');
assert.equal(durInput.value, '250');

// D. FPS input updates duration & rejects invalid FPS
const fpsInput = byId.get('timeline-fps-input');
fpsInput.value = '20';
fpsInput.dispatchEvent({ type: 'change' });
assert.equal(timeline.frames[3].durationMs, 50);
assert.equal(durInput.value, '50');
fpsInput.value = '';
fpsInput.dispatchEvent({ type: 'change' });
assert.equal(timeline.frames[3].durationMs, 50);
assert.equal(fpsInput.value, '20');

// E. Tag CRUD via dialog UI (create, edit, direction sync, delete)
byId.get('timeline-add-tag-btn').click();
assert.equal(byId.get('timeline-tag-dialog').open, true);
byId.get('timeline-tag-name-input').value = 'walk_cycle';
byId.get('timeline-tag-from-input').value = '2';
byId.get('timeline-tag-to-input').value = '4';
byId.get('timeline-tag-dir-select').value = 'forward';
byId.get('timeline-tag-save-btn').click();
assert.equal(byId.get('timeline-tag-dialog').open, false);
assert.equal(timeline.tags.length, 1);
assert.deepEqual(timeline.tags[0], { name: 'walk_cycle', from: 1, to: 3, direction: 'forward' });

// Duplicate tag name in create mode rejected fail-closed
byId.get('timeline-add-tag-btn').click();
byId.get('timeline-tag-name-input').value = 'walk_cycle';
byId.get('timeline-tag-save-btn').click();
assert.equal(byId.get('timeline-tag-dialog').open, true, 'duplicate create must stay open');
assert.equal(byId.get('timeline-tag-status').dataset.tone, 'error');
byId.get('timeline-tag-cancel-btn').click();

// Activate tag & change #timeline-dir-select -> updates active tag & syncs
byId.get('timeline-tag-select').value = 'walk_cycle';
byId.get('timeline-tag-select').dispatchEvent({ type: 'change' });
assert.equal(timeline.activeTag, 'walk_cycle');
assert.equal(byId.get('timeline-dir-select').value, 'forward');

byId.get('timeline-dir-select').value = 'ping_pong';
byId.get('timeline-dir-select').dispatchEvent({ type: 'change' });
assert.equal(timeline.tags[0].direction, 'ping_pong');
assert.equal(timeline.effectiveDirection(), 'ping_pong');
assert.equal(byId.get('timeline-dir-select').value, 'ping_pong');

// + Frame while tag is active preserves activeTag and expands range
byId.get('timeline-add-frame-btn').click();
assert.equal(timeline.activeTag, 'walk_cycle', '+ Frame must preserve activeTag');
assert.equal(timeline.frames.length, 5);
assert.equal(timeline.tags[0].to, 4);

// Edit tag via #timeline-edit-tag-btn
byId.get('timeline-edit-tag-btn').click();
assert.equal(byId.get('timeline-tag-dialog').open, true);
byId.get('timeline-tag-name-input').value = 'sprint';
byId.get('timeline-tag-save-btn').click();
assert.equal(timeline.activeTag, 'sprint');
assert.equal(timeline.tags[0].name, 'sprint');

// F. Incremental playback DOM updates: zero replaceChildren() & focused duration input untouched
timeline.setActiveTag(null);
timeline.seekFrame(0);
shell.timelineOps.refreshTimelineView();
const grid = byId.get('timeline-grid');
const tagBars = byId.get('timeline-tag-bars');
const tagSelect = byId.get('timeline-tag-select');
const linkSourceSelect = byId.get('timeline-link-source-select');
const gridRebuildsBefore = grid.replaceChildrenCount;
const barsRebuildsBefore = tagBars.replaceChildrenCount;
const selectRebuildsBefore = tagSelect.replaceChildrenCount;
const linkSourceRebuildsBefore = linkSourceSelect.replaceChildrenCount;

// Start playback and focus duration input while typing
rafQueue.length = 0;
byId.get('timeline-play-btn').click();
durInput.focus();
durInput.value = '33'; // user mid-typing

// Drive playback rAF ticks FIFO and verify frames actually advance
const startFrame = timeline.activeFrameIndex;
let now = 1000;
for (let i = 0; i < 6 && rafQueue.length > 0; i += 1) {
  const cb = rafQueue.shift();
  cb(now);
  now += 120;
}
assert.notEqual(timeline.activeFrameIndex, startFrame, 'playback ticks must advance activeFrameIndex');
assert.equal(grid.replaceChildrenCount, gridRebuildsBefore, 'playback tick must NOT rebuild timeline-grid');
assert.equal(tagBars.replaceChildrenCount, barsRebuildsBefore, 'playback tick must NOT rebuild timeline-tag-bars');
assert.equal(tagSelect.replaceChildrenCount, selectRebuildsBefore, 'playback tick must NOT rebuild timeline-tag-select');
assert.equal(linkSourceSelect.replaceChildrenCount, linkSourceRebuildsBefore, 'playback tick must NOT rebuild timeline-link-source-select');
assert.equal(durInput.value, '33', 'playback tick must NOT overwrite focused duration input');
durInput.blur();
byId.get('timeline-play-btn').click(); // pause

// G. Drag-scrubbing across timeline ruler cells & keyboard shortcuts (ArrowLeft/ArrowRight/,/.)
timeline.seekFrame(0);
shell.timelineOps.refreshTimelineView();
const rulerCells = grid.querySelectorAll('.pixel-ruler-cell');
assert.equal(rulerCells.length, 5);
const gridBeforeScrub = grid.replaceChildrenCount;
grid.dispatchEvent({ type: 'pointerdown', button: 0, pointerId: 1, target: rulerCells[1] });
assert.equal(timeline.activeFrameIndex, 1);
grid.dispatchEvent({ type: 'pointermove', pointerId: 1, target: rulerCells[3] });
assert.equal(timeline.activeFrameIndex, 3);
grid.dispatchEvent({ type: 'pointerup', pointerId: 1, target: rulerCells[3] });
assert.equal(grid.replaceChildrenCount, gridBeforeScrub, 'drag-scrub must update playhead in place');

globalThis.document.dispatchKey('ArrowLeft');
assert.equal(timeline.activeFrameIndex, 2);
globalThis.document.dispatchKey('.');
assert.equal(timeline.activeFrameIndex, 3);
globalThis.document.dispatchKey(',');
assert.equal(timeline.activeFrameIndex, 2);
globalThis.document.dispatchKey('ArrowRight');
assert.equal(timeline.activeFrameIndex, 3);
// Keyboard shortcuts must respect focused inputs
globalThis.document.dispatchKey('ArrowLeft', durInput);
assert.equal(timeline.activeFrameIndex, 3, 'ArrowLeft in focused input must not step frame');

// H. Onion-skin opacity control
byId.get('onion-skin-toggle').click();
assert.equal(timeline.onionSkin.enabled, true);
const opacityInput = byId.get('onion-opacity-input');
opacityInput.value = '60';
opacityInput.dispatchEvent({ type: 'input' });
assert.equal(timeline.onionSkin.opacity, 60);
assert.equal(byId.get('onion-opacity-readout').textContent, '60%');

// Delete tag via #timeline-del-tag-btn
timeline.setActiveTag('sprint');
shell.timelineOps.refreshTimelineView();
byId.get('timeline-del-tag-btn').click();
assert.equal(timeline.tags.length, 0);
assert.equal(timeline.activeTag, null);

console.log(JSON.stringify({ ok: true, checks: 8 }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        raise RuntimeError(f"Tier 2 integration failed:\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}")
    return {
        "tier": "integration",
        "ok": True,
        "duration_ms": int((time.monotonic() - t0) * 1000),
        "details": json.loads(proc.stdout.strip().splitlines()[-1]),
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer, tintOnionGhostRgba } from './ui/viewport.js';

const stageCreations = [];
const putImageSnapshots = [];

globalThis.document = {
  createElement(tag) {
    assert.equal(tag, 'canvas');
    const stage = {
      width: 0,
      height: 0,
      getContext() {
        return {
          imageSmoothingEnabled: true,
          createImageData(w, h) {
            return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
          },
          putImageData(img) {
            putImageSnapshots.push(new Uint8ClampedArray(img.data));
          },
        };
      },
    };
    stageCreations.push(stage);
    return stage;
  },
};

const drawImageCalls = [];
let fillRectCalls = 0;
const mainCtx = {
  imageSmoothingEnabled: true,
  globalAlpha: 1,
  save() {},
  restore() {},
  clearRect() {},
  fillRect() { fillRectCalls += 1; },
  strokeRect() {},
  drawImage(img, x, y, w, h) {
    drawImageCalls.push({
      img,
      x,
      y,
      w,
      h,
      smoothing: this.imageSmoothingEnabled,
      alpha: this.globalAlpha,
    });
  },
};

const renderer = new Canvas2DRenderer({
  ctx: mainCtx,
  canvasWidth: 8,
  canvasHeight: 8,
  viewportWidth: 128,
  viewportHeight: 128,
  zoom: 4,
});

const prevBuf = new Uint8ClampedArray(8 * 8 * 4);
prevBuf[0] = 100; prevBuf[1] = 80; prevBuf[2] = 120; prevBuf[3] = 200;
const nextBuf = new Uint8ClampedArray(8 * 8 * 4);
nextBuf[4] = 100; nextBuf[5] = 80; nextBuf[6] = 120; nextBuf[7] = 180;

renderer.setOnionOverlays([
  { rgba: prevBuf, alpha: 0.35, role: 'prev' },
  { rgba: nextBuf, alpha: 0.25, role: 'next' },
]);

fillRectCalls = 0;
drawImageCalls.length = 0;
putImageSnapshots.length = 0;

renderer._drawOnionOverlays(mainCtx, 10, 20);

assert.equal(fillRectCalls, 0, '_drawOnionOverlays must issue 0 ctx.fillRect calls');
assert.equal(drawImageCalls.length, 2, '_drawOnionOverlays must issue exactly 1 ctx.drawImage per ghost');
assert.equal(drawImageCalls[0].smoothing, false, 'imageSmoothingEnabled must be false');
assert.equal(drawImageCalls[1].smoothing, false, 'imageSmoothingEnabled must be false');
assert.equal(drawImageCalls[0].w, 32);
assert.equal(drawImageCalls[0].h, 32);
assert.equal(drawImageCalls[0].alpha, 0.35);
assert.equal(drawImageCalls[1].alpha, 0.25);

// Verify exact pure-integer cool-blue (prev) & warm-amber (next) tint math
const prevOut = putImageSnapshots[0];
assert.deepEqual(Array.from(prevOut.slice(0, 4)), [50, 60, 184, 200], 'prev cool-blue tint exact');
assert.deepEqual(Array.from(prevOut.slice(4, 8)), [0, 0, 0, 0], 'transparent pixel cleared');
const nextOut = putImageSnapshots[1];
assert.deepEqual(Array.from(nextOut.slice(0, 4)), [0, 0, 0, 0], 'previous ghost pixels cleared on reuse');
assert.deepEqual(Array.from(nextOut.slice(4, 8)), [140, 60, 60, 180], 'next warm-amber tint exact');

// Verify staging canvas is reused across renders (no new canvas allocation)
const countBeforeReuse = stageCreations.length;
renderer._drawOnionOverlays(mainCtx, 10, 20);
assert.equal(stageCreations.length, countBeforeReuse, 'onion staging canvas must be reused');

// Verify direct tintOnionGhostRgba helper parity
const direct = new Uint8ClampedArray(8 * 8 * 4);
tintOnionGhostRgba(prevBuf, direct, 'prev');
assert.deepEqual(direct, prevOut);

console.log(JSON.stringify({ ok: true, draw_image_calls: 2, fill_rect_calls: 0 }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        raise RuntimeError(f"Tier 3 sim failed:\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}")
    return {
        "tier": "sim",
        "ok": True,
        "duration_ms": int((time.monotonic() - t0) * 1000),
        "details": json.loads(proc.stdout.strip().splitlines()[-1]),
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import { TimelineController, TAG_DIRECTIONS } from './ui/timeline.js';
import { Canvas2DRenderer } from './ui/viewport.js';

// Deterministic PRNG (xorshift32)
let seed = 0x37c0ffee;
function nextU32() {
  seed ^= (seed << 13) >>> 0;
  seed ^= (seed >>> 17) >>> 0;
  seed ^= (seed << 5) >>> 0;
  return seed >>> 0;
}

// 1. Rapid tag CRUD, frame mutations, scrubbing, non-looping replay & duration fuzzing (3000 ops)
const tl = new TimelineController({ width: 16, height: 16, layerIds: [1, 2] });
for (let i = 0; i < 6; i += 1) tl.addFrame(100);

let ops = 0;
for (let i = 0; i < 3000; i += 1) {
  const op = nextU32() % 10;
  const n = tl.frames.length;
  if (op === 0 && n < 20) {
    tl.insertFrame(nextU32() % (n + 1), 1 + (nextU32() % 500));
  } else if (op === 1 && n > 2) {
    tl.deleteFrame(nextU32() % n);
    assert.equal(tl.accumulatedMs, 0);
  } else if (op === 2) {
    const a = nextU32() % n;
    const b = a + (nextU32() % (n - a));
    tl.addTag({ name: `t_${nextU32() % 6}`, from: a, to: b, direction: TAG_DIRECTIONS[nextU32() % 3] });
  } else if (op === 3 && tl.tags.length > 0) {
    const tag = tl.tags[nextU32() % tl.tags.length];
    const a = nextU32() % n;
    const b = a + (nextU32() % (n - a));
    tl.updateTag(tag.name, { name: `t_${nextU32() % 8}`, from: a, to: b, direction: TAG_DIRECTIONS[nextU32() % 3] });
  } else if (op === 4 && tl.tags.length > 0) {
    tl.deleteTag(tl.tags[nextU32() % tl.tags.length].name);
  } else if (op === 5) {
    const targetTag = tl.tags.length > 0 && (nextU32() % 2 === 0) ? tl.tags[nextU32() % tl.tags.length].name : null;
    tl.setActiveTag(targetTag);
  } else if (op === 6) {
    tl.setDirection(TAG_DIRECTIONS[nextU32() % 3]);
  } else if (op === 7) {
    tl.setLooping((nextU32() & 1) === 0);
    tl.play();
    tl.advanceMs(nextU32() % 600);
  } else if (op === 8) {
    tl.seekFrame(nextU32() % n);
  } else {
    const before = tl.frames[tl.activeFrameIndex].durationMs;
    const bad = ['', NaN, -1, 0, 70000, 'oops'][nextU32() % 6];
    assert.equal(tl.setFrameDuration(tl.activeFrameIndex, bad), false);
    assert.equal(tl.frames[tl.activeFrameIndex].durationMs, before);
  }
  assert.ok(tl.activeFrameIndex >= 0 && tl.activeFrameIndex < tl.frames.length);
  if (tl.activeTag !== null) {
    assert.ok(tl.tags.some((t) => t.name === tl.activeTag), 'activeTag must always exist in tags');
  }
  ops += 1;
}

// 2. Large-canvas (128x128 & 512x512) onion-skin staging-canvas stress
globalThis.document = {
  createElement() {
    return {
      width: 0,
      height: 0,
      getContext() {
        return {
          imageSmoothingEnabled: false,
          createImageData(w, h) { return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }; },
          putImageData() {},
        };
      },
    };
  },
};

for (const dim of [128, 512]) {
  let fillRects = 0;
  let drawImages = 0;
  const ctx = {
    imageSmoothingEnabled: false,
    globalAlpha: 1,
    save() {}, restore() {}, clearRect() {}, strokeRect() {},
    fillRect() { fillRects += 1; },
    drawImage() { drawImages += 1; },
  };
  const r = new Canvas2DRenderer({ ctx, canvasWidth: dim, canvasHeight: dim, viewportWidth: dim, viewportHeight: dim, zoom: 1 });
  const g1 = new Uint8ClampedArray(dim * dim * 4);
  const g2 = new Uint8ClampedArray(dim * dim * 4);
  for (let i = 0; i < g1.length; i += 4) {
    g1[i] = 200; g1[i + 1] = 160; g1[i + 2] = 100; g1[i + 3] = 255;
    g2[i] = 120; g2[i + 1] = 180; g2[i + 2] = 220; g2[i + 3] = 255;
  }
  r.setOnionOverlays([
    { rgba: g1, alpha: 0.35, role: 'prev' },
    { rgba: g2, alpha: 0.35, role: 'next' },
  ]);
  fillRects = 0;
  drawImages = 0;
  r._drawOnionOverlays(ctx, 0, 0);
  assert.equal(fillRects, 0, `${dim}x${dim} onion-skin must issue 0 fillRect calls`);
  assert.equal(drawImages, 2, `${dim}x${dim} onion-skin must issue 2 drawImage calls`);
}

console.log(JSON.stringify({ ok: true, fuzz_ops: ops, large_canvases: [128, 512] }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        raise RuntimeError(f"Tier 4 fuzz failed:\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}")
    return {
        "tier": "fuzz",
        "ok": True,
        "duration_ms": int((time.monotonic() - t0) * 1000),
        "details": json.loads(proc.stdout.strip().splitlines()[-1]),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="4-Tier verification for Issue #37")
    parser.add_argument("--tier", choices=("unit", "integration", "sim", "fuzz", "all"), default="all")
    args = parser.parse_args()
    repo_root = Path(__file__).resolve().parent.parent

    runners = {
        "unit": run_tier1_unit,
        "integration": run_tier2_integration,
        "sim": run_tier3_sim,
        "fuzz": run_tier4_fuzz,
    }
    tiers = list(runners.keys()) if args.tier == "all" else [args.tier]
    results = []
    for tier in tiers:
        results.append(runners[tier](repo_root))
    print(json.dumps({"suite": "verify-pix-37", "ok": True, "results": results}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
