#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for Issue #32:
Selection tools (Marquee/Lasso/Magic Wand + clipping), Symmetry (X/Y/Quad),
Bayer Dither (2x2/4x4/8x8), and toroidal 3x3 Tile-Wrap drawing.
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
    raise RuntimeError("node runtime not found; required for #32 JS verification")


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
  SelectionMask,
  bayerThreshold,
  expandMirrorPoints,
  floodFillCoords,
  normalizeDitherMode,
  normalizeMirrorMode,
  rasterizeLine,
  rasterizeRect,
  sampleDitherColor,
  wrapCoord,
} from './ui/selection.js';
import { screenToCanvas } from './ui/viewport.js';

// 1. Toroidal modulo wrapping (including negatives and multi-period)
assert.equal(wrapCoord(0, 16), 0);
assert.equal(wrapCoord(-1, 16), 15);
assert.equal(wrapCoord(-17, 16), 15);
assert.equal(wrapCoord(16, 16), 0);
assert.equal(wrapCoord(35, 16), 3);

// 2. screenToCanvas toroidal 3x3 ghost-tile wrapping vs unwrapped fail-closed
const vpWrap = { zoom: 4, panX: 0, panY: 0, canvasWidth: 16, canvasHeight: 16, tileWrap: true };
assert.deepEqual(screenToCanvas(-4, -4, vpWrap), { x: 15, y: 15, inBounds: true });
assert.deepEqual(screenToCanvas(64, 64, vpWrap), { x: 0, y: 0, inBounds: true });
assert.deepEqual(screenToCanvas(127, 127, vpWrap), { x: 15, y: 15, inBounds: true });
// Outside 3x3 ghost region fails closed
assert.equal(screenToCanvas(-68, 0, vpWrap).inBounds, false);
assert.equal(screenToCanvas(128, 0, vpWrap).inBounds, false);

const vpNoWrap = { zoom: 4, panX: 0, panY: 0, canvasWidth: 16, canvasHeight: 16, tileWrap: false };
assert.deepEqual(screenToCanvas(-4, -4, vpNoWrap), { x: -1, y: -1, inBounds: false });

// 3. SelectionMask: Marquee, Select All, Invert, Clear
const mask = new SelectionMask(16, 16);
assert.equal(mask.hasSelection(), false);
assert.equal(mask.setRect(2, 2, 5, 5), true);
assert.equal(mask.selectedCount, 16);
assert.equal(mask.contains(2, 2), true);
assert.equal(mask.contains(5, 5), true);
assert.equal(mask.contains(6, 5), false);
assert.deepEqual(mask.bounds(), { x: 2, y: 2, w: 4, h: 4 });

mask.invert();
assert.equal(mask.selectedCount, 240);
assert.equal(mask.contains(2, 2), false);
assert.equal(mask.contains(0, 0), true);

mask.selectAll();
assert.equal(mask.selectedCount, 256);
mask.clear();
assert.equal(mask.hasSelection(), false);
assert.equal(mask.bounds(), null);

// 4. SelectionMask: Lasso scanline polygon fill
assert.equal(mask.setLasso([[1, 1], [7, 1], [7, 7], [1, 7]]), true);
assert.equal(mask.selectedCount, 36);
assert.equal(mask.contains(1, 1), true);
assert.equal(mask.contains(6, 6), true);
assert.equal(mask.contains(7, 7), false);
assert.equal(mask.setLasso([[0, 0], [1, 1]]), false);

// 5. SelectionMask: Magic Wand contiguous vs non-contiguous + tolerance
const buf = new Uint8ClampedArray(8 * 8 * 4);
const setPx = (x, y, rgba) => {
  const off = (y * 8 + x) * 4;
  buf[off] = rgba[0]; buf[off + 1] = rgba[1]; buf[off + 2] = rgba[2]; buf[off + 3] = rgba[3];
};
setPx(0, 0, [100, 100, 100, 255]);
setPx(1, 0, [105, 100, 100, 255]); // within tolerance 10
setPx(5, 5, [100, 100, 100, 255]); // disconnected same color

const wMask = new SelectionMask(8, 8);
assert.equal(wMask.setMagicWand(buf, 0, 0, { contiguous: true, tolerance: 0 }), true);
assert.equal(wMask.selectedCount, 1);
assert.equal(wMask.setMagicWand(buf, 0, 0, { contiguous: true, tolerance: 10 }), true);
assert.equal(wMask.selectedCount, 2);
assert.equal(wMask.contains(5, 5), false);
assert.equal(wMask.setMagicWand(buf, 0, 0, { contiguous: false, tolerance: 10 }), true);
assert.equal(wMask.selectedCount, 3);
assert.equal(wMask.contains(5, 5), true);

// 6. MirrorMode expansion (none, x, y, quad)
assert.deepEqual(expandMirrorPoints(1, 2, 16, 16, 'none', false), [[1, 2]]);
assert.deepEqual(expandMirrorPoints(1, 2, 16, 16, 'x', false), [[1, 2], [14, 2]]);
assert.deepEqual(expandMirrorPoints(1, 2, 16, 16, 'y', false), [[1, 2], [1, 13]]);
assert.deepEqual(expandMirrorPoints(1, 2, 16, 16, 'quad', false), [[1, 2], [14, 2], [1, 13], [14, 13]]);
assert.equal(normalizeMirrorMode('bogus'), 'none');

// 7. Ordered Bayer 2x2 / 4x4 / 8x8 deterministic thresholds
assert.deepEqual(bayerThreshold('bayer2x2', 0, 0), { threshold: 0, levels: 4 });
assert.deepEqual(bayerThreshold('bayer2x2', 1, 0), { threshold: 2, levels: 4 });
assert.deepEqual(bayerThreshold('bayer4x4', 3, 2), { threshold: 9, levels: 16 });
assert.deepEqual(bayerThreshold('bayer8x8', 7, 7), { threshold: 21, levels: 64 });
const fg = [200, 168, 107, 255];
const bg = [10, 20, 30, 255];
assert.deepEqual(sampleDitherColor(0, 0, 'bayer2x2', fg, bg, 128), fg);
assert.deepEqual(sampleDitherColor(1, 0, 'bayer2x2', fg, bg, 128), bg);
assert.deepEqual(sampleDitherColor(1, 0, 'none', fg, bg, 128), fg);
assert.equal(normalizeDitherMode('floyd'), 'none');

// 8. Rasterizers, cross-seam wrapped marquee, & clipped flood fill
assert.equal(rasterizeLine(0, 0, 3, 0).length, 4);
assert.equal(rasterizeRect(0, 0, 2, 2).length, 8);
const seamSel = new SelectionMask(16, 16);
seamSel.setRect(14, 2, 18, 3, { wrap: true });
assert.equal(seamSel.selectedCount, 10);
assert.equal(seamSel.contains(15, 2), true);
assert.equal(seamSel.contains(0, 2), true);
assert.equal(seamSel.contains(2, 3), true);
assert.equal(seamSel.contains(8, 2), false);
const clipSel = new SelectionMask(8, 8);
clipSel.setRect(0, 0, 1, 1);
const ff = floodFillCoords(buf, 8, 8, 0, 1, { tolerance: 0, wrap: false, selection: clipSel });
assert.equal(ff.every(([x, y]) => clipSel.contains(x, y)), true);

console.log('TIER1_JS_OK');
"""
    js_proc = _run_node(js, repo_root)
    rs_proc = subprocess.run(
        ["cargo", "test", "--locked", "-p", "owo-pixeld", "--test", "tier1_2_3_4_pix32"],
        cwd=repo_root,
        env=_env_with_cargo(),
        capture_output=True,
        text=True,
        check=False,
    )
    ok = js_proc.returncode == 0 and "TIER1_JS_OK" in js_proc.stdout and rs_proc.returncode == 0
    return {
        "tier": 1,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "js_rc": js_proc.returncode,
        "rs_rc": rs_proc.returncode,
        "js_stderr": js_proc.stderr.strip().splitlines()[-8:],
        "rs_tail": rs_proc.stdout.strip().splitlines()[-8:],
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    v01 = _load_module(repo_root / "scripts" / "verify-pix-01.py", "verify_pix_01")
    csp_errors = v01.check_ui_tree(repo_root / "ui")

    html = (repo_root / "ui" / "index.html").read_text(encoding="utf-8")
    required_ids = [
        'id="symmetry-select"',
        'id="dither-select"',
        'id="sel-all-btn"',
        'id="sel-clear-btn"',
        'id="sel-invert-btn"',
        'id="sel-readout"',
        'id="wand-contiguous-toggle"',
        'id="wand-tolerance-input"',
    ]
    missing_ids = [tok for tok in required_ids if tok not in html]

    app_js = (repo_root / "ui" / "app.js").read_text(encoding="utf-8")
    required_wiring = [
        'id: "select", label: "Select", key: "M"',
        'id: "lasso", label: "Lasso", key: "O"',
        'id: "wand", label: "Wand", key: "W"',
        "runSelectAll()",
        "runClearSelection()",
        "runInvertSelection()",
        "selection.hasSelection()",
        "selection.setRect(",
        "selection.setLasso(",
        "selection.setMagicWand(",
        "expandMirrorPoints(",
        "sampleDitherColor(",
    ]
    missing_wiring = [tok for tok in required_wiring if tok not in app_js]

    js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer } from './ui/viewport.js';
import { SelectionMask } from './ui/selection.js';

// Verify Canvas2D marching-ants & symmetry guide rendering without WASM or inline styles
const ops = [];
const mockCtx = {
  imageSmoothingEnabled: true,
  globalAlpha: 1,
  fillStyle: '',
  strokeStyle: '',
  lineWidth: 1,
  lineDashOffset: 0,
  save() { ops.push('save'); },
  restore() { ops.push('restore'); },
  clearRect() {},
  fillRect() {},
  strokeRect() { ops.push('strokeRect'); },
  beginPath() { ops.push('beginPath'); },
  moveTo(x, y) { ops.push(['moveTo', x, y]); },
  lineTo(x, y) { ops.push(['lineTo', x, y]); },
  rect(x, y, w, h) { ops.push(['rect', x, y, w, h]); },
  stroke() { ops.push('stroke'); },
  setLineDash(d) { ops.push(['dash', d]); },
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
const sel = new SelectionMask(16, 16);
sel.setRect(2, 2, 5, 5);
ren.setSelectionMask(sel);
ren.setMirrorMode('quad');
ren.renderNow();

assert.equal(mockCtx.imageSmoothingEnabled, false);
assert.equal(ops.some((o) => Array.isArray(o) && o[0] === 'dash' && o[1].length === 2 && o[1][0] === 4), true, 'marching ants dash rendered');
assert.equal(ops.some((o) => Array.isArray(o) && o[0] === 'dash' && o[1].length === 2 && o[1][0] === 5), true, 'symmetry guide dash rendered');
console.log('TIER2_UI_OK');
"""
    js_proc = _run_node(js, repo_root)
    ok = (
        not csp_errors
        and not missing_ids
        and not missing_wiring
        and js_proc.returncode == 0
        and "TIER2_UI_OK" in js_proc.stdout
    )
    return {
        "tier": 2,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "csp_errors": csp_errors,
        "missing_ids": missing_ids,
        "missing_wiring": missing_wiring,
        "js_rc": js_proc.returncode,
        "js_stderr": js_proc.stderr.strip().splitlines()[-8:],
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import {
  SelectionMask,
  expandMirrorPoints,
  sampleDitherColor,
} from './ui/selection.js';
import { Canvas2DRenderer, screenToCanvas } from './ui/viewport.js';
import { generateToroidalPreview } from './ui/procgen.js';

function runSession() {
  const ren = new Canvas2DRenderer({
    canvasWidth: 32,
    canvasHeight: 32,
    viewportWidth: 256,
    viewportHeight: 256,
    zoom: 4,
    panX: 0,
    panY: 0,
    tileWrap: true,
  });
  const sel = new SelectionMask(32, 32);
  // 1. Marquee [8..23, 8..23] then invert -> interior [8..23, 8..23] is UNSELECTED
  sel.setRect(8, 8, 23, 23);
  sel.invert();

  const fg = [200, 168, 107, 255];
  const bg = [24, 32, 48, 255];

  // 2. Toroidal ghost-tile stroke + Quad symmetry + Bayer 4x4 dither + strict clipping
  const screenSamples = [[-4, -4], [0, 4], [128, 128], [40, 40]];
  for (const [sx, sy] of screenSamples) {
    const pt = screenToCanvas(sx, sy, ren.viewportState());
    assert.equal(pt.inBounds, true);
    for (const [px, py] of expandMirrorPoints(pt.x, pt.y, 32, 32, 'quad', true)) {
      if (!sel.contains(px, py)) {
        continue;
      }
      const c = sampleDitherColor(px, py, 'bayer4x4', fg, bg, 128);
      ren.setPixel(px, py, c);
    }
  }

  // 3. Procgen Apply clipped to selection
  const gen = generateToroidalPreview({ preset: 'rock', seed: 1337, width: 32, height: 32, clutBits: 4, dither: 'bayer4x4' });
  for (let y = 0; y < 32; y += 1) {
    for (let x = 0; x < 32; x += 1) {
      if (!sel.contains(x, y)) {
        continue;
      }
      const off = (y * 32 + x) * 4;
      ren.setPixel(x, y, [gen.rgba[off], gen.rgba[off + 1], gen.rgba[off + 2], gen.rgba[off + 3]]);
    }
  }

  // Assert zero pixel leaks inside unselected interior [8..23, 8..23]
  for (let y = 8; y <= 23; y += 1) {
    for (let x = 8; x <= 23; x += 1) {
      assert.deepEqual(ren.getPixel(x, y), [0, 0, 0, 0], `leak at (${x},${y})`);
    }
  }

  return crypto.createHash('sha256').update(ren.framebuffer).digest('hex');
}

const h1 = runSession();
const h2 = runSession();
assert.equal(h1, h2, 'simulation must be bit-identical across runs');
console.log(`SIM_SHA256=${h1}`);
"""
    proc = _run_node(js, repo_root)
    sim_hash = None
    for line in proc.stdout.splitlines():
        if line.startswith("SIM_SHA256="):
            sim_hash = line.split("=", 1)[1].strip()
    ok = proc.returncode == 0 and sim_hash is not None
    return {
        "tier": 3,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "sim_sha256": sim_hash,
        "stderr": proc.stderr.strip().splitlines()[-8:],
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import {
  SelectionMask,
  expandMirrorPoints,
  sampleDitherColor,
} from './ui/selection.js';
import { Canvas2DRenderer, screenToCanvas } from './ui/viewport.js';

// Degenerate 1x1 and max 2048x2048 canvas bounds checks
const tiny = new SelectionMask(1, 1);
tiny.setRect(0, 0, 0, 0);
assert.equal(tiny.selectedCount, 1);
tiny.invert();
assert.equal(tiny.selectedCount, 0);

const huge = new SelectionMask(2048, 2048);
huge.setRect(2040, 2040, 2060, 2060);
assert.equal(huge.selectedCount, 64);

// Adversarial fuzz: lock selection to [0..7, 0..7] on 16x16 canvas and hammer 2500 ops
const ren = new Canvas2DRenderer({ canvasWidth: 16, canvasHeight: 16, zoom: 4, panX: 0, panY: 0, tileWrap: true });
const sel = new SelectionMask(16, 16);
sel.setRect(0, 0, 7, 7);

const mirrors = ['none', 'x', 'y', 'quad', 'invalid'];
const dithers = ['none', 'bayer2x2', 'bayer4x4', 'bayer8x8', 'invalid'];
let rng = 0x12345678;
const nextInt = () => {
  rng = (Math.imul(rng, 1664525) + 1013904223) | 0;
  return rng;
};

let ops = 0;
for (let i = 0; i < 2500; i += 1) {
  const sx = (nextInt() % 320) - 160;
  const sy = (nextInt() % 320) - 160;
  ren.setTileWrap((i & 1) === 0);
  const pt = screenToCanvas(sx, sy, ren.viewportState());
  if (pt.inBounds) {
    const mirror = mirrors[i % mirrors.length];
    const dither = dithers[(i >> 2) % dithers.length];
    for (const [px, py] of expandMirrorPoints(pt.x, pt.y, 16, 16, mirror, ren.tileWrap)) {
      if (sel.hasSelection() && !sel.contains(px, py)) {
        continue;
      }
      const c = sampleDitherColor(px, py, dither, [255, 100, 50, 255], [10, 20, 30, 255], i & 255);
      ren.setPixel(px, py, c);
    }
  }
  ops += 1;
}

// Verify zero out-of-selection pixel leaks
for (let y = 0; y < 16; y += 1) {
  for (let x = 0; x < 16; x += 1) {
    if (x >= 8 || y >= 8) {
      assert.deepEqual(ren.getPixel(x, y), [0, 0, 0, 0], `fuzz leak at (${x},${y})`);
    }
  }
}

// Malformed lasso polygons fail closed without throwing
const badMask = new SelectionMask(16, 16);
assert.equal(badMask.setLasso([]), false);
assert.equal(badMask.setLasso([[0, 0], [5, 5]]), false);
assert.equal(badMask.setLasso(new Array(5000).fill([1, 1])), false);
assert.equal(badMask.setLasso([[NaN, 0], [1, 1], [2, 2]]), false);

console.log(`FUZZ_OPS=${ops}`);
"""
    proc = _run_node(js, repo_root)
    ops = 0
    for line in proc.stdout.splitlines():
        if line.startswith("FUZZ_OPS="):
            ops = int(line.split("=", 1)[1].strip())
    ok = proc.returncode == 0 and ops >= 2500
    return {
        "tier": 4,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "ops": ops,
        "stderr": proc.stderr.strip().splitlines()[-8:],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="PIX-32 4-Tier Verification Suite")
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
    overall_ok = all(r["ok"] for r in results)
    print(json.dumps({"ok": overall_ok, "ticket": "PIX-32", "results": results}, indent=2))
    return 0 if overall_ok else 1


if __name__ == "__main__":
    sys.exit(main())
