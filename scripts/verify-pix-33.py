#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for Issue #33 (Eyedropper palette fix,
custom color picker, swatch CRUD, FG/BG colors, daemon sync, and Procgen CLUT sync):
- Tier 1 (Unit): Non-destructive Eyedropper lookup, swatch CRUD & CLUT bounds (1..=256),
  strict hex/RGBA parsing, FG/BG swap, and Procgen 4-bit/8-bit CLUT generation.
- Tier 2 (Integration): Strict CSP check, #palette-dock DOM controls, pixel.palette_set
  / pixel.palette_get daemon RPCs, onDocChanged refresh, Procgen 4-bit/8-bit CLUT sync,
  and right-click secondary painting vs left-click primary painting.
- Tier 3 (Sim): Deterministic artist workflow replay + strict CSP / UI tree hygiene.
- Tier 4 (Agent Fuzzing): 5,000+ deterministic fuzz ops across Eyedropper clicks,
  deleting to 1 swatch, 4-bit/8-bit CLUT switches, malformed inputs, and out-of-order
  concurrent onDocChanged palette_get responses.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import subprocess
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
    raise RuntimeError("node runtime not found; required for #33 JS verification")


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
  DEFAULT_PALETTE,
  MIN_PALETTE_SIZE,
  MAX_PALETTE_SIZE,
  PaletteController,
  normalizeRgba,
  parseHexColor,
  rgbaToHex,
} from './ui/palette.js';
import { BIOME_PRESETS, buildBiomeClut, generateToroidalPreview } from './ui/procgen.js';

assert.equal(MIN_PALETTE_SIZE, 1);
assert.equal(MAX_PALETTE_SIZE, 256);
assert.equal(DEFAULT_PALETTE.length, 16);
assert.equal(rgbaToHex(DEFAULT_PALETTE[4]), '#C8A86B');

// Hex & RGBA parsing (strict, fail-closed)
assert.deepEqual(parseHexColor('#C8A86B'), [200, 168, 107, 255]);
assert.deepEqual(parseHexColor('c8a86b'), [200, 168, 107, 255]);
assert.deepEqual(parseHexColor('#0fA'), [0, 255, 170, 255]);
for (const bad of ['', '#', '#12', '#12345', '#1234567', '#GGGGGG', 'rgb(1,2,3)', null, undefined, 123, NaN]) {
  assert.equal(parseHexColor(bad), null, `expected invalid hex rejected: ${String(bad)}`);
}
assert.deepEqual(normalizeRgba([10, 20, 30, 255]), [10, 20, 30, 255]);
for (const bad of [null, [], [1, 2, 3], [1, 2, 3, 4, 5], [NaN, 0, 0, 255], [-1, 0, 0, 255], [256, 0, 0, 255], [1.5, 0, 0, 255]]) {
  assert.equal(normalizeRgba(bad), null, `expected invalid rgba rejected: ${JSON.stringify(bad)}`);
}

// Eyedropper: non-destructive match leaves OwO Brass (#C8A86B) intact
const ctrl = new PaletteController({ docId: 'doc-unit' });
assert.equal(ctrl.activeColorIndex, 4);
assert.equal(ctrl.secondaryColorIndex, 0);
const pickExisting = ctrl.pickColor([141, 180, 255, 255], 'primary');
assert.equal(pickExisting.ok, true);
assert.equal(pickExisting.matched, true);
assert.equal(pickExisting.index, 6);
assert.equal(ctrl.activeColorIndex, 6);
assert.deepEqual(ctrl.palette[4], [200, 168, 107, 255], 'OwO Brass slot 4 must not be corrupted');

// Eyedropper: transparent pixel is a no-op
const pickTransparent = ctrl.pickColor([0, 0, 0, 0], 'primary');
assert.equal(pickTransparent.ok, false);
assert.equal(ctrl.activeColorIndex, 6);

// Eyedropper: novel color appends without mutating active swatch
const pickNovel = ctrl.pickColor([17, 170, 85, 255], 'primary');
assert.equal(pickNovel.ok, true);
assert.equal(pickNovel.added, true);
assert.equal(pickNovel.index, 16);
assert.equal(ctrl.palette.length, 17);
assert.equal(ctrl.activeColorIndex, 16);
assert.deepEqual(ctrl.palette[6], [141, 180, 255, 255]);
assert.deepEqual(ctrl.palette[4], [200, 168, 107, 255]);

// Eyedropper: secondary target selects BG without disturbing FG
const pickBg = ctrl.pickColor([255, 106, 92, 255], 'secondary');
assert.equal(pickBg.ok, true);
assert.equal(pickBg.index, 11);
assert.equal(ctrl.secondaryColorIndex, 11);
assert.equal(ctrl.activeColorIndex, 16);

// X swap deterministic round-trip
ctrl.swapColors();
assert.equal(ctrl.activeColorIndex, 11);
assert.equal(ctrl.secondaryColorIndex, 16);
ctrl.swapColors();
assert.equal(ctrl.activeColorIndex, 16);
assert.equal(ctrl.secondaryColorIndex, 11);

// Swatch CRUD & bounds (1..=256)
const editBad = ctrl.editSwatch(0, '#ZZZZZZ');
assert.equal(editBad.ok, false);
const editOk = ctrl.editSwatch(16, '#224466');
assert.equal(editOk.ok, true);
assert.deepEqual(ctrl.palette[16], [0x22, 0x44, 0x66, 255]);

// Remove active swatch at end -> clamps activeColorIndex safely
const remLast = ctrl.removeSwatch(16);
assert.equal(remLast.ok, true);
assert.equal(ctrl.palette.length, 16);
assert.equal(ctrl.activeColorIndex, 15);
assert.equal(ctrl.secondaryColorIndex, 11);

// Delete down to 1 swatch -> refuses deleting the last remaining swatch
while (ctrl.palette.length > 1) {
  const r = ctrl.removeSwatch(ctrl.palette.length - 1);
  assert.equal(r.ok, true);
  assert.ok(ctrl.activeColorIndex >= 0 && ctrl.activeColorIndex < ctrl.palette.length);
  assert.ok(ctrl.secondaryColorIndex >= 0 && ctrl.secondaryColorIndex < ctrl.palette.length);
}
const remEmpty = ctrl.removeSwatch(0);
assert.equal(remEmpty.ok, false);
assert.equal(ctrl.palette.length, 1);

// Fill to 256 -> rejects 257th add; Eyedropper selects closest without mutating or exceeding 256
for (let i = 1; i < 256; i += 1) {
  const r = ctrl.addSwatch([i, (i * 3) & 255, (i * 7) & 255, 255]);
  assert.equal(r.ok, true);
}
assert.equal(ctrl.palette.length, 256);
assert.equal(ctrl.addSwatch([1, 2, 3, 255]).ok, false);
const snapshot256 = ctrl.palette.map((c) => c.slice());
const pickAtCap = ctrl.pickColor([200, 100, 50, 255], 'primary');
assert.equal(pickAtCap.ok, true);
assert.equal(ctrl.palette.length, 256);
assert.deepEqual(ctrl.palette, snapshot256, 'full-palette eyedropper must never mutate existing swatches');

// Procgen CLUT builders (4-bit 16-color and 8-bit 256-color)
for (const biome of BIOME_PRESETS) {
  const c4 = buildBiomeClut(biome.id, 4);
  const c8 = buildBiomeClut(biome.id, 8);
  assert.equal(c4.length, 16);
  assert.equal(c8.length, 256);
  assert.deepEqual(c4[0], [...biome.clut16[0], 255]);
  assert.deepEqual(c4[15], [...biome.clut16[15], 255]);
  assert.deepEqual(c8[0], [...biome.clut16[0], 255]);
  assert.deepEqual(c8[255], [...biome.clut16[15], 255]);
}
const prev4 = generateToroidalPreview({ preset: 'rock', seed: 1337, clutBits: 4, width: 16, height: 16 });
assert.equal(prev4.clut.length, 16);
const prev8 = generateToroidalPreview({ preset: 'ice', seed: 42, clutBits: 8, width: 16, height: 16 });
assert.equal(prev8.clut.length, 256);

console.log(JSON.stringify({ ok: true, checked: 'tier1_unit' }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        raise RuntimeError(f"Tier 1 JS unit tests failed:\n{proc.stdout}\n{proc.stderr}")
    return {"tier": 1, "ok": True, "elapsed_s": round(time.monotonic() - t0, 3)}


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()

    # 1. Strict CSP hygiene on ui/
    v01 = _load_module(repo_root / "scripts" / "verify-pix-01.py", "verify_pix_01")
    csp_violations = v01.check_ui_tree(repo_root / "ui")
    if csp_violations:
        raise RuntimeError(f"Strict CSP violations in ui/: {csp_violations}")

    # 2. Required DOM controls in ui/index.html
    html = (repo_root / "ui" / "index.html").read_text(encoding="utf-8")
    required_ids = (
        'id="palette-dock"',
        'id="palette-active-hex"',
        'id="palette-fg-chip"',
        'id="palette-bg-chip"',
        'id="palette-swap-btn"',
        'id="palette-color-input"',
        'id="palette-hex-input"',
        'id="palette-add-btn"',
        'id="palette-edit-btn"',
        'id="palette-remove-btn"',
        'id="palette-grid"',
    )
    missing = [rid for rid in required_ids if rid not in html]
    if missing:
        raise RuntimeError(f"ui/index.html missing required palette controls: {missing}")

    # 3. Integration: daemon RPCs (pixel.palette_set / pixel.palette_get), onDocChanged,
    #    Procgen 4-bit/8-bit CLUT sync, and app.js right-click / X-swap / eyedropper wiring.
    js = r"""
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { PaletteController } from './ui/palette.js';
import { ProcgenPanelController } from './ui/procgen.js';
import { DirtyRectStreamClient } from './ui/stream.js';

const rpcs = [];
let daemonEntries = [
  [10, 20, 30, 255],
  [40, 50, 60, 255],
  [200, 168, 107, 255],
];

const transport = async (endpoint, body) => {
  rpcs.push({ endpoint, body });
  if (body.method === 'pixel.palette_get') {
    return { doc_id: body.params.doc_id, color_mode: 'Indexed8', entries: daemonEntries.map((c) => c.slice()) };
  }
  if (body.method === 'pixel.palette_set') {
    const { index, rgba } = body.params;
    while (daemonEntries.length <= index) {
      daemonEntries.push([0, 0, 0, 255]);
    }
    daemonEntries[index] = rgba.slice();
    return { doc_id: body.params.doc_id, revision: rpcs.length, index };
  }
  return { ok: true };
};

let changeCount = 0;
const palette = new PaletteController({
  docId: 'doc-int',
  transport,
  onChange: () => { changeCount += 1; },
});

// Initial daemon sync via pixel.palette_get
const initSync = await palette.syncFromDaemon();
assert.equal(initSync.ok, true);
assert.equal(palette.palette.length, 3);
assert.equal(palette.activeColorIndex, 2); // clamped from 4 -> 2
assert.equal(rpcs[0].body.method, 'pixel.palette_get');
assert.equal(rpcs[0].body.params.doc_id, 'doc-int');

// Edit swatch -> dispatches pixel.palette_set
const editRes = palette.editSwatch(1, '#AABBCC');
assert.equal(editRes.ok, true);
await editRes.syncPromise;
const setCalls = rpcs.filter((r) => r.body.method === 'pixel.palette_set');
assert.ok(setCalls.length >= 1, 'editSwatch must dispatch pixel.palette_set');
assert.deepEqual(setCalls[0].body.params, {
  doc_id: 'doc-int',
  actor: 'human',
  index: 1,
  rgba: [0xaa, 0xbb, 0xcc, 255],
});

// Add swatch -> dispatches pixel.palette_set for new index
const addRes = palette.addSwatch('#112233');
assert.equal(addRes.ok, true);
await addRes.syncPromise;
assert.equal(palette.palette.length, 4);
const lastSet = rpcs.filter((r) => r.body.method === 'pixel.palette_set').at(-1);
assert.equal(lastSet.body.params.index, 3);
assert.deepEqual(lastSet.body.params.rgba, [0x11, 0x22, 0x33, 255]);

// Remove swatch -> shifts and syncs remaining indices via pixel.palette_set
const remRes = palette.removeSwatch(1);
assert.equal(remRes.ok, true);
await remRes.syncPromise;
assert.equal(palette.palette.length, 3);

// onDocChanged triggers pixel.palette_get and updates palette
daemonEntries = Array.from({ length: 8 }, (_, i) => [i * 20, i * 10, 100, 255]);
let hudClutLabel = '';
let docChangedSyncPromise = null;
const stream = new DirtyRectStreamClient({
  onDocChanged: () => {
    docChangedSyncPromise = palette.syncFromDaemon().then(() => {
      hudClutLabel = `64×64 · CLUT-${palette.palette.length}`;
    });
  },
});
stream.ingestEvent({ topic: 'pixel.doc.changed', seq: 1, doc_id: 'doc-int', revision: 5 });
await docChangedSyncPromise;
assert.equal(palette.palette.length, 8);
assert.equal(hudClutLabel, '64×64 · CLUT-8');

// Procgen Preview (4-bit and 8-bit) syncs palette length & HUD label
const procgen = new ProcgenPanelController({ docId: 'doc-int', width: 32, height: 32 });
const p4 = procgen.preview({ preset: 'rock', seed: 1337, clutBits: 4 });
assert.equal(p4.ok, true);
assert.equal(p4.clut.length, 16);
palette.replacePalette(p4.clut);
assert.equal(palette.palette.length, 16);

const p8 = procgen.preview({ preset: 'foliage', seed: 99, clutBits: 8 });
assert.equal(p8.ok, true);
assert.equal(p8.clut.length, 256);
palette.replacePalette(p8.clut);
assert.equal(palette.palette.length, 256);

// Switching back to 4-bit clamps active/secondary indices from high 8-bit slots
palette.selectPrimary(240);
palette.selectSecondary(255);
palette.replacePalette(p4.clut);
assert.equal(palette.palette.length, 16);
assert.equal(palette.activeColorIndex, 15);
assert.equal(palette.secondaryColorIndex, 15);

// Static wiring verification in ui/app.js
const appSrc = fs.readFileSync('./ui/app.js', 'utf8');
for (const needle of [
  'PaletteController',
  'secondaryColorIndex',
  'contextmenu',
  'palette.syncFromDaemon',
  'palette.replacePalette',
  'palette.pickColor',
  'palette.swapColors',
  'ev.button === 2',
]) {
  assert.ok(appSrc.includes(needle), `ui/app.js missing expected wiring: ${needle}`);
}
assert.ok(changeCount > 0);
console.log(JSON.stringify({ ok: true, rpcs: rpcs.length, changeCount }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        raise RuntimeError(f"Tier 2 integration tests failed:\n{proc.stdout}\n{proc.stderr}")
    return {"tier": 2, "ok": True, "elapsed_s": round(time.monotonic() - t0, 3)}


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    # Deterministic replay of an artist session: paint FG/BG, eyedropper, CRUD, procgen 4b/8b
    js = r"""
import assert from 'node:assert/strict';
import { PaletteController, rgbaToHex } from './ui/palette.js';
import { ProcgenPanelController } from './ui/procgen.js';
import { TimelineController } from './ui/timeline.js';

function runSession() {
  const palette = new PaletteController({ docId: 'doc-sim' });
  const timeline = new TimelineController({ width: 16, height: 16, layerIds: [1] });
  const procgen = new ProcgenPanelController({ docId: 'doc-sim', width: 16, height: 16 });
  const cel = timeline.getCel(1, 0);

  const paint = (x, y, secondary) => {
    const rgba = secondary ? palette.secondaryColor() : palette.primaryColor();
    const off = (y * 16 + x) * 4;
    cel.rgba[off] = rgba[0];
    cel.rgba[off + 1] = rgba[1];
    cel.rgba[off + 2] = rgba[2];
    cel.rgba[off + 3] = rgba[3];
  };
  const readPx = (x, y) => {
    const off = (y * 16 + x) * 4;
    return [cel.rgba[off], cel.rgba[off + 1], cel.rgba[off + 2], cel.rgba[off + 3]];
  };

  // Paint (0,0) with FG (OwO Brass #C8A86B), (1,0) with BG (#101113)
  paint(0, 0, false);
  paint(1, 0, true);
  assert.equal(rgbaToHex(readPx(0, 0)), '#C8A86B');
  assert.equal(rgbaToHex(readPx(1, 0)), '#101113');

  // Swap FG/BG (X) and paint (2,0) with new FG (#101113), (3,0) with new BG (#C8A86B)
  palette.swapColors();
  paint(2, 0, false);
  paint(3, 0, true);
  assert.equal(rgbaToHex(readPx(2, 0)), '#101113');
  assert.equal(rgbaToHex(readPx(3, 0)), '#C8A86B');

  // Eyedropper sample (0,0) -> selects index 4 without mutating any slot
  const pick = palette.pickColor(readPx(0, 0), 'primary');
  assert.equal(pick.ok, true);
  assert.equal(pick.index, 4);
  assert.equal(rgbaToHex(palette.palette[4]), '#C8A86B');

  // Add custom swatch, edit it, switch procgen 8-bit then 4-bit
  palette.addSwatch('#FF00AA');
  palette.editSwatch(palette.palette.length - 1, '#00FFAA');
  const p8 = procgen.preview({ preset: 'sand', seed: 77, clutBits: 8 });
  palette.replacePalette(p8.clut);
  assert.equal(palette.palette.length, 256);
  const p4 = procgen.preview({ preset: 'rock', seed: 1337, clutBits: 4 });
  palette.replacePalette(p4.clut);
  assert.equal(palette.palette.length, 16);

  return {
    len: palette.palette.length,
    fg: palette.activeColorIndex,
    bg: palette.secondaryColorIndex,
    fgHex: rgbaToHex(palette.primaryColor()),
    px0: Array.from(readPx(0, 0)),
    px3: Array.from(readPx(3, 0)),
  };
}

const a = runSession();
const b = runSession();
assert.deepEqual(a, b, 'deterministic replay must produce identical state');
console.log(JSON.stringify({ ok: true, replay: a }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        raise RuntimeError(f"Tier 3 sim replay failed:\n{proc.stdout}\n{proc.stderr}")
    return {"tier": 3, "ok": True, "elapsed_s": round(time.monotonic() - t0, 3)}


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import { PaletteController, MAX_PALETTE_SIZE, MIN_PALETTE_SIZE } from './ui/palette.js';
import { BIOME_PRESETS, buildBiomeClut } from './ui/procgen.js';

// Deterministic xorshift32 PRNG
let rng = 0x33c0ffee;
function nextU32() {
  rng ^= (rng << 13) >>> 0;
  rng ^= (rng >>> 17) >>> 0;
  rng ^= (rng << 5) >>> 0;
  return rng >>> 0;
}

const ctrl = new PaletteController({ docId: 'doc-fuzz' });
const OPS = 5000;

for (let i = 0; i < OPS; i += 1) {
  const op = nextU32() % 8;
  if (op === 0) {
    // Eyedropper on transparent/opaque/random pixel — must NEVER mutate existing swatches
    const before = ctrl.palette.map((c) => c.slice());
    const alpha = (nextU32() % 4 === 0) ? 0 : 255;
    const sample = [nextU32() & 255, nextU32() & 255, nextU32() & 255, alpha];
    const target = (nextU32() & 1) ? 'secondary' : 'primary';
    ctrl.pickColor(sample, target);
    for (let k = 0; k < before.length; k += 1) {
      assert.deepEqual(ctrl.palette[k], before[k], `eyedropper mutated existing slot ${k} at op ${i}`);
    }
  } else if (op === 1) {
    // Add swatch
    ctrl.addSwatch([nextU32() & 255, nextU32() & 255, nextU32() & 255, 255]);
  } else if (op === 2) {
    // Remove swatch (including attempting removal at length 1)
    const idx = nextU32() % Math.max(1, ctrl.palette.length);
    ctrl.removeSwatch(idx);
  } else if (op === 3) {
    // Edit swatch (valid or invalid)
    const idx = nextU32() % (ctrl.palette.length + 2);
    const val = (nextU32() & 1) ? `#${(nextU32() & 0xffffff).toString(16).padStart(6, '0')}` : 'not-a-color';
    ctrl.editSwatch(idx, val);
  } else if (op === 4) {
    // Swap FG/BG
    ctrl.swapColors();
  } else if (op === 5) {
    // Switch between 4-bit and 8-bit Procgen CLUTs
    const biome = BIOME_PRESETS[nextU32() % BIOME_PRESETS.length];
    const bits = (nextU32() & 1) ? 8 : 4;
    ctrl.replacePalette(buildBiomeClut(biome.id, bits));
  } else if (op === 6) {
    // Drain down to 1 swatch and try extra delete
    while (ctrl.palette.length > 1) {
      ctrl.removeSwatch(ctrl.palette.length - 1);
    }
    assert.equal(ctrl.removeSwatch(0).ok, false);
  } else {
    // Malformed replacePalette must fail closed
    const prevLen = ctrl.palette.length;
    const bad = ctrl.replacePalette([]);
    assert.equal(bad.ok, false);
    assert.equal(ctrl.palette.length, prevLen);
  }

  assert.ok(ctrl.palette.length >= MIN_PALETTE_SIZE && ctrl.palette.length <= MAX_PALETTE_SIZE);
  assert.ok(Number.isInteger(ctrl.activeColorIndex) && ctrl.activeColorIndex >= 0 && ctrl.activeColorIndex < ctrl.palette.length);
  assert.ok(Number.isInteger(ctrl.secondaryColorIndex) && ctrl.secondaryColorIndex >= 0 && ctrl.secondaryColorIndex < ctrl.palette.length);
}

// Concurrent out-of-order onDocChanged pixel.palette_get race test
const resolvers = [];
const raceCtrl = new PaletteController({
  docId: 'doc-race',
  transport: async () => new Promise((resolve) => { resolvers.push(resolve); }),
});
const p1 = raceCtrl.syncFromDaemon();
const p2 = raceCtrl.syncFromDaemon();
assert.equal(resolvers.length, 2);
// Resolve newer request FIRST, then stale request SECOND
resolvers[1]({ entries: [[1, 2, 3, 255], [4, 5, 6, 255]] });
await p2;
assert.equal(raceCtrl.palette.length, 2);
assert.deepEqual(raceCtrl.palette[0], [1, 2, 3, 255]);

resolvers[0]({ entries: [[99, 99, 99, 255]] });
const r1 = await p1;
assert.equal(r1.stale, true, 'stale out-of-order palette_get must be ignored');
assert.equal(raceCtrl.palette.length, 2, 'stale response must not overwrite newer palette');
assert.deepEqual(raceCtrl.palette[0], [1, 2, 3, 255]);

// Local edit during an in-flight syncFromDaemon() must invalidate the stale daemon response
let resolveInFlight = null;
const localRaceCtrl = new PaletteController({
  docId: 'doc-local-race',
  transport: async (_endpoint, body) => {
    if (body.method === 'pixel.palette_get') {
      return new Promise((resolve) => { resolveInFlight = resolve; });
    }
    return { ok: true };
  },
});
const pendingSync = localRaceCtrl.syncFromDaemon();
assert.equal(localRaceCtrl.editSwatch(0, '#ABCDEF').ok, true);
resolveInFlight({ color_mode: 'Indexed8', entries: [[1, 1, 1, 255]] });
const syncRes = await pendingSync;
assert.equal(syncRes.stale, true, 'in-flight palette_get must not overwrite newer local edit');
assert.deepEqual(localRaceCtrl.palette[0], [0xab, 0xcd, 0xef, 255]);

// Indexed4 daemon cap (16 entries) and Rgba32 empty entries no-op
const i4Ctrl = new PaletteController({
  docId: 'doc-i4',
  transport: async () => ({
    color_mode: 'Indexed4',
    entries: Array.from({ length: 16 }, (_, k) => [k * 10, k * 10, k * 10, 255]),
  }),
});
assert.equal((await i4Ctrl.syncFromDaemon()).ok, true);
assert.equal(i4Ctrl.maxPaletteSize, 16);
assert.equal(i4Ctrl.addSwatch('#112233').ok, false, 'Indexed4 mode must reject 17th swatch');

const rgbaCtrl = new PaletteController({
  docId: 'doc-rgba',
  transport: async () => ({ color_mode: 'Rgba32', entries: [] }),
});
const rgbaRes = await rgbaCtrl.syncFromDaemon();
assert.equal(rgbaRes.ok, true);
assert.equal(rgbaRes.empty, true);
assert.equal(rgbaCtrl.palette.length, 16, 'Rgba32 empty entries must preserve local swatches');

console.log(JSON.stringify({ ok: true, ops: OPS, raceSafe: true }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        raise RuntimeError(f"Tier 4 fuzz tests failed:\n{proc.stdout}\n{proc.stderr}")
    return {"tier": 4, "ok": True, "elapsed_s": round(time.monotonic() - t0, 3), "fuzz_ops": 5000}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Issue #33 4-Tier verification suite")
    parser.add_argument("--tier", choices=("1", "2", "3", "4", "all"), default="all")
    parser.add_argument("--repo-root", default=None)
    args = parser.parse_args(argv)

    repo_root = Path(args.repo_root).resolve() if args.repo_root else Path(__file__).resolve().parent.parent
    tiers = ("1", "2", "3", "4") if args.tier == "all" else (args.tier,)
    results: list[dict[str, Any]] = []
    for t in tiers:
        if t == "1":
            results.append(run_tier1_unit(repo_root))
        elif t == "2":
            results.append(run_tier2_integration(repo_root))
        elif t == "3":
            results.append(run_tier3_sim(repo_root))
        elif t == "4":
            results.append(run_tier4_fuzz(repo_root))
    print(json.dumps({"ok": True, "results": results}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
