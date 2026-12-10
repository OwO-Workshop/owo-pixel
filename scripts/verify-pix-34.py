#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for Issue #34:
Complete Layer Management across UI, TimelineController, owo-pixel-core, and owo-pixeld
(delete, reorder, opacity, 6 blend modes, lock, rename, monotonic IDs, activeLayerId sync).
"""

from __future__ import annotations

import argparse
import json
import os
import re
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
    raise RuntimeError("node runtime not found; required for #34 JS verification")


def _run_node(script: str, cwd: Path) -> subprocess.CompletedProcess[str]:
    node_bin = _find_node()
    return subprocess.run(
        [node_bin, "--input-type=module", "-e", script],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )


def _env_with_cargo() -> dict[str, str]:
    env = dict(os.environ)
    cargo_bin_path = Path.home() / ".cargo" / "bin"
    if (cargo_bin_path / "cargo").is_file():
        cargo_bin = str(cargo_bin_path)
        parts = [p for p in env.get("PATH", "").split(os.pathsep) if p and p != cargo_bin]
        env["PATH"] = os.pathsep.join([cargo_bin, *parts])
    return env


def run_tier1_unit(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import {
  BLEND_MODES,
  TimelineController,
  blendPixel,
  div255,
} from './ui/timeline.js';

// 1. Exact bit-for-bit match against owo-pixel-core::blend_pixel reference vectors
assert.deepEqual(BLEND_MODES, ['normal', 'multiply', 'screen', 'overlay', 'add', 'subtract']);
assert.equal(div255(0), 0);
assert.equal(div255(255), 1);
assert.equal(div255(65025), 255);
assert.equal(div255(999999), 255);

const refVectors = [
  ['normal',   [150, 125, 140, 255]],
  ['multiply', [89,  104, 131, 255]],
  ['screen',   [161, 171, 209, 255]],
  ['overlay',  [129, 138, 190, 255]],
  ['add',      [178, 200, 228, 255]],
  ['subtract', [50,  100, 160, 255]],
];
for (const [mode, expected] of refVectors) {
  const actual = blendPixel(mode, 100, 150, 200, 255, 200, 100, 80, 255, 128);
  assert.deepEqual(actual, expected, `blendPixel mismatch for ${mode}`);
}

// 2. TimelineController removeLayer, reorderLayer, moveLayer, linked-cel preservation
const tl = new TimelineController({ width: 8, height: 8, layerIds: [1, 2] });
tl.addFrame(100);
assert.equal(tl.linkCel(1, 1, 0), true);
assert.equal(tl.isLinkedCel(1, 1), true);

// Paint bottom layer (2) and top layer (1)
const cel2 = tl.getCel(2, 0);
const cel1 = tl.getCel(1, 0);
cel2.rgba.set([100, 150, 200, 255], 0);
cel1.rgba.set([200, 100, 80, 255], 0);

// Composite with all 6 blend modes + opacity 128 on layer 1
for (const [mode, expected] of refVectors) {
  const props = new Map([
    [1, { opacity: 128, blendMode: mode }],
    [2, { opacity: 255, blendMode: 'normal' }],
  ]);
  const out = tl.compositeFrame(0, new Set([1, 2]), props);
  assert.deepEqual(Array.from(out.slice(0, 4)), expected, `compositeFrame mismatch for ${mode}`);
}

// Reorder layer 2 above layer 1 -> linked cel on layer 1 stays intact, z-order flips
assert.equal(tl.moveLayer(2, -1), true);
assert.deepEqual(tl.layerIds, [2, 1]);
assert.equal(tl.isLinkedCel(1, 1), true);
const flipped = tl.compositeFrame(0, new Set([1, 2]), new Map([
  [2, { opacity: 255, blendMode: 'normal' }],
  [1, { opacity: 255, blendMode: 'normal' }],
]));
assert.deepEqual(Array.from(flipped.slice(0, 4)), [100, 150, 200, 255]);

// Delete layer 2 -> activeLayerId stays valid, last remaining layer cannot be deleted
tl.selectCell(2, 0);
assert.equal(tl.removeLayer(2), true);
assert.deepEqual(tl.layerIds, [1]);
assert.equal(tl.activeLayerId, 1);
assert.equal(tl.removeLayer(1), false, 'must refuse deleting last layer');

// Monotonic IDs across add/delete/add (no collision)
let nextId = 3;
const seen = new Set([1, 2]);
for (let i = 0; i < 5; i += 1) {
  const id = nextId++;
  assert.equal(seen.has(id), false);
  seen.add(id);
  assert.equal(tl.addLayer(id), true);
  assert.equal(tl.removeLayer(id), true);
}

console.log(JSON.stringify({ ok: true, blendModesVerified: refVectors.length, monotonicChecked: 5 }));
"""
    js_proc = _run_node(js, repo_root)
    rust_core = subprocess.run(
        ["cargo", "test", "-p", "owo-pixel-core", "--test", "tier1_pix34_layer_unit"],
        cwd=str(repo_root),
        env=_env_with_cargo(),
        capture_output=True,
        text=True,
        check=False,
    )
    wasm_check = subprocess.run(
        ["cargo", "check", "--target", "wasm32-unknown-unknown", "-p", "owo-pixel-core", "-p", "owo-pixel-procgen"],
        cwd=str(repo_root),
        env=_env_with_cargo(),
        capture_output=True,
        text=True,
        check=False,
    )
    ok = js_proc.returncode == 0 and rust_core.returncode == 0 and wasm_check.returncode == 0
    return {
        "tier": "tier1_unit",
        "ok": ok,
        "duration_ms": int((time.monotonic() - t0) * 1000),
        "js_rc": js_proc.returncode,
        "js_stdout": js_proc.stdout.strip(),
        "js_stderr": js_proc.stderr.strip(),
        "rust_core_rc": rust_core.returncode,
        "wasm32_rc": wasm_check.returncode,
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    # Static UI + headless DOM-mocked app.js integration check for write-protection, rename, add/delete/reorder, activeLayerId sync
    js = r"""
import assert from 'node:assert/strict';
import fs from 'node:fs';

// Verify index.html has all required Layer Dock IDs and zero inline handlers/styles
const html = fs.readFileSync('./ui/index.html', 'utf8');
for (const id of [
  'layer-dock',
  'layer-list',
  'layer-add-btn',
  'layer-del-btn',
  'layer-up-btn',
  'layer-down-btn',
  'layer-blend-select',
  'layer-opacity-input',
  'layer-opacity-readout',
  'layer-feedback',
]) {
  assert.ok(html.includes(`id="${id}"`), `missing #${id} in ui/index.html`);
}
for (const mode of ['normal', 'multiply', 'screen', 'overlay', 'add', 'subtract']) {
  assert.ok(html.includes(`value="${mode}"`), `missing blend mode option ${mode}`);
}

// Verify app.js wires monotonic nextLayerId, activeLayerId sync, and locked/hidden guards
const appSrc = fs.readFileSync('./ui/app.js', 'utf8');
assert.ok(appSrc.includes('nextLayerId: 3'), 'missing monotonic nextLayerId');
assert.ok(!appSrc.includes('const nextId = state.layers.length + 1'), 'stale colliding nextId still present');
assert.ok(appSrc.includes('timeline.selectCell(nextId, timeline.activeFrameIndex)'), 'addLayer must sync timeline.activeLayerId');
assert.ok(appSrc.includes('checkActiveLayerWritable("apply procgen")'), 'procgen apply must guard locked/hidden layer');
assert.ok(appSrc.includes('checkActiveLayerWritable(state.activeTool === "eraser" ? "erase" : "draw")'), 'pencil/eraser must guard locked/hidden layer');

// Minimal DOM harness to boot initEditorShell and verify live interactions
class MockEl {
  constructor(tag = 'div', id = '') {
    this.tagName = tag.toUpperCase();
    this.id = id;
    this.className = '';
    this.dataset = {};
    this.attributes = new Map();
    this.children = [];
    this.listeners = new Map();
    this.textContent = '';
    this.value = '';
    this.hidden = false;
    this.disabled = false;
    this.width = 512;
    this.height = 512;
    this.clientWidth = 512;
    this.clientHeight = 512;
    this.classList = {
      _set: new Set(),
      toggle(cls, force) { if (force) this._set.add(cls); else this._set.delete(cls); },
      add(cls) { this._set.add(cls); },
      remove(cls) { this._set.delete(cls); },
    };
  }
  setAttribute(k, v) { this.attributes.set(k, String(v)); }
  getAttribute(k) { return this.attributes.get(k) ?? null; }
  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }
  dispatchEvent(ev) {
    for (const fn of this.listeners.get(ev.type) || []) fn(ev);
  }
  click() {
    this.dispatchEvent({ type: 'click', stopPropagation() {}, preventDefault() {} });
  }
  appendChild(c) { this.children.push(c); return c; }
  append(...cs) { for (const c of cs) this.children.push(c); }
  replaceChildren(...cs) { this.children = [...cs]; }
  querySelector() { return null; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 512, height: 512 }; }
  getContext() {
    return {
      imageSmoothingEnabled: false,
      fillStyle: '',
      strokeStyle: '',
      lineWidth: 1,
      globalAlpha: 1,
      clearRect() {},
      fillRect() {},
      strokeRect() {},
      beginPath() {},
      moveTo() {},
      lineTo() {},
      stroke() {},
      save() {},
      restore() {},
      drawImage() {},
      setLineDash() {},
      fillText() {},
      createImageData(w, h) { return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }; },
      putImageData() {},
    };
  }
}

globalThis.HTMLCanvasElement = class extends MockEl {};
globalThis.HTMLButtonElement = class extends MockEl {};
globalThis.HTMLSelectElement = class extends MockEl {};
globalThis.HTMLInputElement = class extends MockEl {};
globalThis.HTMLTextAreaElement = class extends MockEl {};
globalThis.HTMLDialogElement = class extends MockEl {};

const byId = new Map();
const makeEl = (tag, id) => {
  const Cls = tag === 'canvas' ? globalThis.HTMLCanvasElement
    : tag === 'button' ? globalThis.HTMLButtonElement
    : tag === 'select' ? globalThis.HTMLSelectElement
    : tag === 'input' ? globalThis.HTMLInputElement
    : MockEl;
  const el = new Cls(tag, id);
  byId.set(id, el);
  return el;
};

makeEl('canvas', 'pixel-canvas');
makeEl('ul', 'layer-list');
makeEl('button', 'layer-add-btn');
makeEl('button', 'layer-del-btn');
makeEl('button', 'layer-up-btn');
makeEl('button', 'layer-down-btn');
makeEl('select', 'layer-blend-select');
makeEl('input', 'layer-opacity-input');
makeEl('span', 'layer-opacity-readout');
makeEl('div', 'layer-feedback');
makeEl('button', 'procgen-apply-btn');
makeEl('span', 'procgen-status');
makeEl('button', 'timeline-link-cel-btn');

globalThis.window = { addEventListener() {}, devicePixelRatio: 1 };
globalThis.requestAnimationFrame = () => 1;
globalThis.cancelAnimationFrame = () => {};
globalThis.document = {
  readyState: 'complete',
  documentElement: { dataset: {} },
  getElementById(id) { return byId.get(id) || null; },
  createElement(tag) {
    if (tag === 'canvas') return new globalThis.HTMLCanvasElement(tag);
    if (tag === 'button') return new globalThis.HTMLButtonElement(tag);
    if (tag === 'input') return new globalThis.HTMLInputElement(tag);
    if (tag === 'select') return new globalThis.HTMLSelectElement(tag);
    return new MockEl(tag);
  },
  querySelector() { return null; },
  querySelectorAll() { return []; },
  addEventListener() {},
};

await import('./ui/app.js');
const shell = globalThis.__owoPixelShell;
assert.ok(shell && shell.layerOps, 'shell.layerOps must be exposed');

// Click #layer-add-btn -> monotonic ID 3 and timeline.activeLayerId synced!
byId.get('layer-add-btn').click();
assert.equal(shell.state.activeLayerId, 3);
assert.equal(shell.timeline.activeLayerId, 3);

// Delete layer 3, then add again -> next ID must be 4 (no collision with 1, 2, 3)
assert.equal(shell.layerOps.deleteLayer(3).ok, true);
byId.get('layer-add-btn').click();
assert.equal(shell.state.activeLayerId, 4);
assert.equal(shell.timeline.activeLayerId, 4);

// Verify click + dblclick inline rename mounts input without detaching nameSpan
const firstRow = byId.get('layer-list').children[0];
const nameSpan = firstRow.children[0];
firstRow.click();
nameSpan.dispatchEvent({ type: 'dblclick', stopPropagation() {}, preventDefault() {} });
const mountedAfterDbl = byId.get('layer-list').children[0].children[0];
assert.equal(mountedAfterDbl.tagName, 'INPUT', 'click + dblclick must mount inline rename input');
assert.equal(shell.layerOps.renameLayer(4, 'FX Glow').ok, true);
assert.equal(shell.state.layers[0].name, 'FX Glow');
assert.equal(shell.layerOps.setLayerOpacity(4, '').ok, false, 'empty string opacity rejected');
assert.equal(shell.layerOps.setLayerOpacity(4, null).ok, false, 'null opacity rejected');
assert.equal(shell.layerOps.setLayerOpacity(4, 128).ok, true);
assert.equal(shell.layerOps.setLayerBlendMode(4, 'multiply').ok, true);
assert.equal(shell.layerOps.moveLayer(4, 1).ok, true);
assert.equal(shell.state.layers[1].id, 4);

// Locked write-protection blocks stroke, procgen apply, and timeline link/unlink with feedback
shell.timeline.addFrame(100);
shell.timeline.selectCell(4, 1);
assert.equal(shell.layerOps.setLayerLocked(4, true).ok, true);
assert.equal(shell.layerOps.deleteLayer(4).ok, false);
assert.equal(shell.layerOps.renameLayer(4, 'Nope').ok, false);
const celBefore = new Uint8ClampedArray(shell.timeline.getCel(4, 1).rgba);
shell.layerOps.applyPointerToolAt({ x: 2, y: 2, inBounds: true }, false, 'down');
assert.deepEqual(shell.timeline.getCel(4, 1).rgba, celBefore, 'locked layer must not be painted');
assert.ok(byId.get('layer-feedback').textContent.includes('locked'), 'locked feedback shown');
byId.get('procgen-apply-btn').click();
assert.deepEqual(shell.timeline.getCel(4, 1).rgba, celBefore, 'locked layer must block procgen apply');
assert.ok(byId.get('procgen-status').textContent.includes('locked'), 'procgen locked feedback shown');
byId.get('timeline-link-cel-btn').click();
assert.equal(shell.timeline.isLinkedCel(4, 1), false, 'locked layer must block timeline cel link');

// Hidden write-protection blocks stroke & procgen apply with feedback
assert.equal(shell.layerOps.setLayerLocked(4, false).ok, true);
assert.equal(shell.layerOps.setLayerVisible(4, false).ok, true);
shell.layerOps.applyPointerToolAt({ x: 3, y: 3, inBounds: true }, false, 'down');
assert.deepEqual(shell.timeline.getCel(4, 1).rgba, celBefore, 'hidden layer must not be painted');
assert.ok(byId.get('layer-feedback').textContent.includes('hidden'), 'hidden feedback shown');
byId.get('procgen-apply-btn').click();
assert.deepEqual(shell.timeline.getCel(4, 1).rgba, celBefore, 'hidden layer must block procgen apply');
assert.ok(byId.get('procgen-status').textContent.includes('hidden'), 'procgen hidden feedback shown');

// Show & unlock -> stroke succeeds
assert.equal(shell.layerOps.setLayerVisible(4, true).ok, true);
shell.layerOps.applyPointerToolAt({ x: 3, y: 3, inBounds: true }, false, 'down');
const off = (3 * shell.renderer.canvasWidth + 3) * 4;
assert.ok(shell.timeline.getCel(4, 1).rgba[off + 3] > 0, 'unlocked visible layer accepts paint');

console.log(JSON.stringify({ ok: true, activeLayerId: shell.state.activeLayerId, layers: shell.state.layers.length }));
"""
    js_proc = _run_node(js, repo_root)
    rust_daemon = subprocess.run(
        ["cargo", "test", "-p", "owo-pixeld", "--test", "tier2_pix34_layer_integration"],
        cwd=str(repo_root),
        env=_env_with_cargo(),
        capture_output=True,
        text=True,
        check=False,
    )
    ok = js_proc.returncode == 0 and rust_daemon.returncode == 0
    return {
        "tier": "tier2_integration",
        "ok": ok,
        "duration_ms": int((time.monotonic() - t0) * 1000),
        "js_rc": js_proc.returncode,
        "js_stdout": js_proc.stdout.strip(),
        "js_stderr": js_proc.stderr.strip(),
        "rust_daemon_rc": rust_daemon.returncode,
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    # Strict CSP check on ui/index.html, ui/app.js, ui/timeline.js, ui/styles.css
    csp_violations: list[str] = []
    html = (repo_root / "ui" / "index.html").read_text(encoding="utf-8")
    if re.search(r"\bon[a-z]+\s*=", html, re.IGNORECASE):
        csp_violations.append("inline on* handler in ui/index.html")
    if re.search(r"\bstyle\s*=", html, re.IGNORECASE):
        csp_violations.append("inline style attribute in ui/index.html")
    if re.search(r"https?://", html, re.IGNORECASE):
        csp_violations.append("external URL in ui/index.html")
    for rel in ("ui/app.js", "ui/timeline.js"):
        src = (repo_root / rel).read_text(encoding="utf-8")
        if "WebAssembly" in src or "eval(" in src or "new Function" in src:
            csp_violations.append(f"forbidden WASM/eval construct in {rel}")

    pix01 = subprocess.run(
        [sys.executable, str(repo_root / "scripts" / "verify-pix-01.py"), "--tier", "all"],
        cwd=str(repo_root),
        env=_env_with_cargo(),
        capture_output=True,
        text=True,
        check=False,
    )
    ok = len(csp_violations) == 0 and pix01.returncode == 0
    return {
        "tier": "tier3_sim",
        "ok": ok,
        "duration_ms": int((time.monotonic() - t0) * 1000),
        "csp_violations": csp_violations,
        "verify_pix_01_rc": pix01.returncode,
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import { BLEND_MODES, TimelineController } from './ui/timeline.js';

let seed = 0x12345678;
const nextU32 = () => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed;
};

const tl = new TimelineController({ width: 16, height: 16, layerIds: [1, 2] });
const layers = [
  { id: 1, name: 'Layer 1', visible: true, locked: false, opacity: 255, blendMode: 'normal' },
  { id: 2, name: 'Background', visible: true, locked: false, opacity: 255, blendMode: 'normal' },
];
let nextId = 3;
const seenIds = new Set([1, 2]);

for (let step = 0; step < 300; step += 1) {
  assert.ok(layers.length >= 1, 'must never reach 0 layers');
  assert.deepEqual(layers.map((l) => l.id), tl.layerIds, 'UI and timeline layer order diverged');
  assert.ok(tl.layerIds.includes(tl.activeLayerId), 'activeLayerId invalid');

  const op = nextU32() % 9;
  const idx = nextU32() % layers.length;
  const layer = layers[idx];

  if (op === 0 && layers.length < 10) {
    const id = nextId++;
    assert.equal(seenIds.has(id), false, `ID collision ${id}`);
    seenIds.add(id);
    layers.unshift({ id, name: `L${id}`, visible: true, locked: false, opacity: 255, blendMode: 'normal' });
    assert.equal(tl.addLayer(id), true);
    assert.equal(tl.selectCell(id, 0), true);
  } else if (op === 1) {
    if (layers.length > 1 && !layer.locked) {
      assert.equal(tl.removeLayer(layer.id), true);
      layers.splice(idx, 1);
    } else if (layers.length === 1) {
      assert.equal(tl.removeLayer(layer.id), false);
    }
  } else if (op === 2) {
    const delta = (nextU32() & 1) === 0 ? -1 : 1;
    const target = idx + delta;
    if (target >= 0 && target < layers.length) {
      assert.equal(tl.moveLayer(layer.id, delta), true);
      const [item] = layers.splice(idx, 1);
      layers.splice(target, 0, item);
    } else {
      assert.equal(tl.moveLayer(layer.id, delta), false);
    }
  } else if (op === 3) {
    layer.locked = !layer.locked;
  } else if (op === 4) {
    layer.visible = !layer.visible;
  } else if (op === 5) {
    layer.opacity = nextU32() % 256;
  } else if (op === 6) {
    layer.blendMode = BLEND_MODES[nextU32() % BLEND_MODES.length];
  } else if (op === 7 && !layer.locked) {
    layer.name = `Renamed_${step}`;
  } else if (op === 8) {
    const cel = tl.getCel(layer.id, 0);
    if (!layer.locked && layer.visible && cel) {
      const x = nextU32() % 16;
      const y = nextU32() % 16;
      const off = (y * 16 + x) * 4;
      cel.rgba[off] = nextU32() & 255;
      cel.rgba[off + 1] = nextU32() & 255;
      cel.rgba[off + 2] = nextU32() & 255;
      cel.rgba[off + 3] = 255;
    }
  }

  const vis = new Set(layers.filter((l) => l.visible).map((l) => l.id));
  const props = new Map(layers.map((l) => [l.id, { opacity: l.opacity, blendMode: l.blendMode }]));
  const comp1 = tl.compositeFrame(0, vis, props);
  const comp2 = tl.compositeFrame(0, vis, props);
  assert.deepEqual(comp1, comp2, 'compositeFrame must be deterministic');
}

console.log(JSON.stringify({ ok: true, steps: 300, uniqueIdsAllocated: seenIds.size }));
"""
    js_proc = _run_node(js, repo_root)
    rust_fuzz = subprocess.run(
        ["cargo", "test", "-p", "owo-pixeld", "--test", "tier2_pix34_layer_integration", "tier4_fuzz_layer_lifecycle_invariants"],
        cwd=str(repo_root),
        env=_env_with_cargo(),
        capture_output=True,
        text=True,
        check=False,
    )
    ok = js_proc.returncode == 0 and rust_fuzz.returncode == 0
    return {
        "tier": "tier4_fuzz",
        "ok": ok,
        "duration_ms": int((time.monotonic() - t0) * 1000),
        "js_rc": js_proc.returncode,
        "js_stdout": js_proc.stdout.strip(),
        "js_stderr": js_proc.stderr.strip(),
        "rust_fuzz_rc": rust_fuzz.returncode,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify Issue #34 Layer Management (4 tiers).")
    parser.add_argument("--tier", choices=("1", "2", "3", "4", "all"), default="all")
    args = parser.parse_args()
    repo_root = Path(__file__).resolve().parent.parent

    results: list[dict[str, Any]] = []
    if args.tier in ("1", "all"):
        results.append(run_tier1_unit(repo_root))
    if args.tier in ("2", "all"):
        results.append(run_tier2_integration(repo_root))
    if args.tier in ("3", "all"):
        results.append(run_tier3_sim(repo_root))
    if args.tier in ("4", "all"):
        results.append(run_tier4_fuzz(repo_root))

    summary = {"issue": 34, "ok": all(r["ok"] for r in results), "results": results}
    print(json.dumps(summary, indent=2))
    return 0 if summary["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
