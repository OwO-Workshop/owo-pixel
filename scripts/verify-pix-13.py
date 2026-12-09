#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-13 (Animation timeline dock, onion-skin
controls, seeded noise / 8-biome CLUT generator panel & one-click export dialogs):
- Tier 1 (Unit, < 1 s): Timeline grid selection, linked cels, tag range validation,
  onion-skin clamping, seed/preset parameter serialization, and export path validation.
- Tier 2 (Integration, 1-5 s): Strict CSP check + HTML shell wiring + live DirtyRect
  preview updates from procgen panel + end-to-end export RPC triggers via owo-pixeld transport.
- Tier 3 (Sim, 2-10 s): Timeline scrubbing and tag loop playback (forward/reverse/ping_pong)
  locked to deterministic integer millisecond clock.
- Tier 4 (Agent Fuzzing): 20,000+ rapid seed scrubbing, bulk frame add/delete, linked-cel
  churn, and concurrent export clicks never corrupt state.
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


EXPECTED_BIOMES = (
    "rock",
    "sand",
    "mud",
    "snow",
    "ice",
    "wood",
    "brick",
    "foliage",
)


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
    raise RuntimeError("node runtime not found; required for PIX-13 JS verification")


def _run_node(script: str, cwd: Path) -> subprocess.CompletedProcess[str]:
    node_bin = _find_node()
    return subprocess.run(
        [node_bin, "--input-type=module", "-e", script],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )


def _load_pix01(repo_root: Path) -> Any:
    path = repo_root / "scripts/verify-pix-01.py"
    spec = importlib.util.spec_from_file_location("verify_pix_01", str(path))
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
  MAX_ONION_SKIN_FRAMES,
  TimelineController,
  validateTagRange,
  clampFrameDurationMs,
} from './ui/timeline.js';
import {
  BIOME_PRESETS,
  normalizeBiomePreset,
  normalizeSeed,
  serializeProcgenParams,
  generateToroidalPreview,
} from './ui/procgen.js';
import {
  EXPORT_PRESETS,
  validateWorkspaceExportPath,
  buildExportRequest,
} from './ui/export.js';

// 1. Timeline grid selection, frame add/delete floor, duration clamping
const tl = new TimelineController({ width: 16, height: 16, layerIds: [1, 2] });
assert.equal(tl.frames.length, 1);
assert.equal(tl.activeFrameIndex, 0);
assert.equal(tl.deleteFrame(0), false, 'cannot delete the last remaining frame');
assert.equal(tl.frames.length, 1);

const f2 = tl.addFrame(120);
const f3 = tl.addFrame(80);
assert.equal(tl.frames.length, 3);
assert.equal(f2.durationMs, 120);
assert.equal(f3.durationMs, 80);
assert.equal(clampFrameDurationMs(0), 1);
assert.equal(clampFrameDurationMs(-50), 1);
assert.equal(clampFrameDurationMs(NaN), 100);
assert.equal(clampFrameDurationMs(999999), 60000);

// Grid selection
assert.equal(tl.selectCell(2, 1), true);
assert.equal(tl.activeLayerId, 2);
assert.equal(tl.activeFrameIndex, 1);
assert.equal(tl.selectCell(999, 0), false);
assert.equal(tl.selectCell(1, 99), false);

// 2. Linked cels: linking shares celId & buffer; unlinking clones independently
const cel0Before = tl.getCel(1, 0);
const cel1Before = tl.getCel(1, 1);
assert.notEqual(cel0Before.celId, cel1Before.celId);
assert.equal(tl.linkCel(1, 1, 0), true);
assert.equal(tl.isLinkedCel(1, 1), true);
assert.equal(tl.getCel(1, 1).celId, tl.getCel(1, 0).celId);
// Mutating pixel in frame 0 reflects in linked frame 1
tl.getCel(1, 0).rgba[0] = 200;
assert.equal(tl.getCel(1, 1).rgba[0], 200);
// Unlink clones buffer so subsequent writes diverge
assert.equal(tl.unlinkCel(1, 1), true);
assert.equal(tl.isLinkedCel(1, 1), false);
assert.equal(tl.getCel(1, 1).rgba[0], 200);
tl.getCel(1, 1).rgba[0] = 42;
assert.equal(tl.getCel(1, 0).rgba[0], 200);

// 3. Tag range validation
assert.equal(validateTagRange({ name: 'idle', from: 0, to: 2, direction: 'forward' }, 3).ok, true);
assert.equal(validateTagRange({ name: '', from: 0, to: 1, direction: 'forward' }, 3).ok, false);
assert.equal(validateTagRange({ name: 'bad', from: 2, to: 1, direction: 'forward' }, 3).ok, false);
assert.equal(validateTagRange({ name: 'oob', from: 0, to: 3, direction: 'forward' }, 3).ok, false);
assert.equal(validateTagRange({ name: 'neg', from: -1, to: 1, direction: 'forward' }, 3).ok, false);
assert.equal(validateTagRange({ name: 'dir', from: 0, to: 1, direction: 'sideways' }, 3).ok, false);

const tagRes = tl.addTag({ name: 'walk', from: 0, to: 2, direction: 'ping_pong' });
assert.equal(tagRes.ok, true);
assert.equal(tl.tags.length, 1);
assert.equal(tl.setActiveTag('walk'), true);
assert.equal(tl.setActiveTag('nonexistent'), false);

// 4. Onion-skin controls & clamping
assert.equal(MAX_ONION_SKIN_FRAMES, 16);
tl.setOnionSkin({ enabled: true, prevFrames: 99, nextFrames: -5, opacity: 200 });
assert.equal(tl.onionSkin.enabled, true);
assert.equal(tl.onionSkin.prevFrames, 16);
assert.equal(tl.onionSkin.nextFrames, 0);
assert.equal(tl.onionSkin.opacity, 100);
tl.setOnionSkin({ enabled: true, prevFrames: 1, nextFrames: 1, opacity: 40 });
tl.seekFrame(1);
const ghosts = tl.getOnionSkinGhosts();
assert.equal(ghosts.length, 2);
assert.equal(ghosts[0].frameIndex, 0);
assert.equal(ghosts[0].role, 'prev');
assert.equal(ghosts[1].frameIndex, 2);
assert.equal(ghosts[1].role, 'next');

// 5. Procgen 8-biome presets & parameter serialization
assert.equal(BIOME_PRESETS.length, 8);
const ids = BIOME_PRESETS.map((b) => b.id);
assert.deepEqual(ids, ['rock', 'sand', 'mud', 'snow', 'ice', 'wood', 'brick', 'foliage']);
assert.equal(normalizeBiomePreset('.rock'), 'rock');
assert.equal(normalizeBiomePreset('red_rock_canyon'), 'rock');
assert.equal(normalizeBiomePreset('.foliage'), 'foliage');
assert.equal(normalizeBiomePreset('retro_foliage'), 'foliage');
assert.equal(normalizeBiomePreset('invalid_biome'), null);
assert.equal(normalizeSeed(-7), 0);
assert.equal(normalizeSeed(42.9), 42);
assert.equal(normalizeSeed('1337'), 1337);

const ser = serializeProcgenParams({
  docId: 'doc-1',
  preset: '.rock',
  seed: 1337,
  clutBits: 4,
  dither: 'bayer4x4',
  width: 64,
  height: 64,
});
assert.equal(ser.ok, true);
assert.equal(ser.rpc.method, 'pixel.noise_generate');
assert.equal(ser.rpc.params.preset, 'rock');
assert.equal(ser.rpc.params.seed, 1337);
assert.equal(ser.rpc.params.clut_bits, 4);
assert.equal(ser.rpc.params.dither, 'bayer4x4');
assert.equal(serializeProcgenParams({ docId: 'doc-1', preset: 'bogus', seed: 1 }).ok, false);

// Deterministic toroidal preview output
const p1 = generateToroidalPreview({ preset: 'rock', seed: 42, width: 16, height: 16, clutBits: 4, dither: 'bayer4x4' });
const p2 = generateToroidalPreview({ preset: 'rock', seed: 42, width: 16, height: 16, clutBits: 4, dither: 'bayer4x4' });
const p3 = generateToroidalPreview({ preset: 'rock', seed: 43, width: 16, height: 16, clutBits: 4, dither: 'bayer4x4' });
assert.equal(p1.rgba.length, 16 * 16 * 4);
assert.deepEqual(Array.from(p1.rgba), Array.from(p2.rgba), 'identical seed/preset must be bit-identical');
assert.notDeepEqual(Array.from(p1.rgba), Array.from(p3.rgba), 'different seeds must produce distinct output');

// 6. Export presets & fail-closed path validation
assert.ok(EXPORT_PRESETS.owo_engine_clut);
assert.ok(EXPORT_PRESETS.owo_buddy);
assert.ok(EXPORT_PRESETS.sprite_sheet);
assert.ok(EXPORT_PRESETS.aseprite);

assert.equal(validateWorkspaceExportPath('exports/rock_64.png').ok, true);
assert.equal(validateWorkspaceExportPath('../escape.png').ok, false);
assert.equal(validateWorkspaceExportPath('a/../../etc/passwd').ok, false);
assert.equal(validateWorkspaceExportPath('/etc/passwd').ok, false);
assert.equal(validateWorkspaceExportPath('bad\0null.png').ok, false);
assert.equal(validateWorkspaceExportPath('.').ok, false);
assert.equal(validateWorkspaceExportPath('./').ok, false);
assert.equal(validateWorkspaceExportPath('exports/').ok, false);
assert.equal(validateWorkspaceExportPath('exports/.').ok, false);
assert.equal(validateWorkspaceExportPath('exports/tab\tbad.png').ok, false);
assert.equal(validateWorkspaceExportPath('').ok, false);

const expReq = buildExportRequest({
  docId: 'doc-1',
  presetId: 'owo_engine_clut',
  path: 'exports/canyon_64.png',
  size: 64,
  clutBits: 4,
});
assert.equal(expReq.ok, true);
assert.equal(expReq.rpc.method, 'pixel.export_workspace');
assert.equal(expReq.rpc.params.format, 'png');
assert.equal(expReq.rpc.params.preset, 'owo_engine_clut');
assert.equal(expReq.rpc.params.clut_bits, 4);

console.log(JSON.stringify({ ok: true, unit_assertions: 54 }));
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

    # 1. Strict CSP check across entire ui/ tree
    pix01 = _load_pix01(repo_root)
    for v in pix01.check_ui_tree(repo_root / "ui"):
        errors.append(v)

    # 2. Required PIX-13 JS modules and HTML elements
    for rel in (
        "ui/timeline.js",
        "ui/procgen.js",
        "ui/export.js",
        "ui/index.html",
        "ui/styles.css",
        "ui/app.js",
        "ui/viewport.js",
        "ui/stream.js",
    ):
        if not (repo_root / rel).is_file():
            errors.append({"code": "missing_ui_file", "file": rel, "message": f"missing {rel}"})

    index_path = repo_root / "ui/index.html"
    if index_path.is_file():
        html = index_path.read_text(encoding="utf-8")
        for needle in (
            'id="timeline-dock"',
            'id="timeline-play-btn"',
            'id="timeline-stop-btn"',
            'id="timeline-prev-btn"',
            'id="timeline-next-btn"',
            'id="timeline-add-frame-btn"',
            'id="timeline-del-frame-btn"',
            'id="timeline-link-cel-btn"',
            'id="timeline-tag-select"',
            'id="onion-skin-toggle"',
            'id="procgen-dock"',
            'id="procgen-biome-select"',
            'id="procgen-seed-input"',
            'id="procgen-apply-btn"',
            'id="export-open-btn"',
            'id="export-dialog"',
            'id="export-run-btn"',
        ):
            if needle not in html:
                errors.append({"code": "missing_pix13_element", "file": "ui/index.html", "message": f"missing {needle}"})
        for biome in EXPECTED_BIOMES:
            if f'value="{biome}"' not in html:
                errors.append({"code": "missing_biome_option", "file": "ui/index.html", "message": f"missing biome {biome}"})

    # 3. Live DirtyRect preview updates from procgen panel + end-to-end export triggers via mock owo-pixeld
    integ_js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer } from './ui/viewport.js';
import { DirtyRectStreamClient } from './ui/stream.js';
import { ProcgenPanelController, BIOME_PRESETS } from './ui/procgen.js';
import { ExportDialogController } from './ui/export.js';

const mockCtx = {
  imageSmoothingEnabled: true,
  fillStyle: '',
  strokeStyle: '',
  lineWidth: 1,
  globalAlpha: 1,
  clearRect() {},
  fillRect() {},
  beginPath() {},
  moveTo() {},
  lineTo() {},
  stroke() {},
  save() {},
  restore() {},
};

const renderer = new Canvas2DRenderer({
  ctx: mockCtx,
  canvasWidth: 64,
  canvasHeight: 64,
  viewportWidth: 256,
  viewportHeight: 256,
  zoom: 4,
});

const rpcCalls = [];
const mockTransport = async (endpoint, body) => {
  rpcCalls.push({ endpoint, body });
  return { ok: true, endpoint, method: body.method, path: body.params?.path ?? null };
};

const stream = new DirtyRectStreamClient({
  onDirtyRect: (ev) => {
    if (ev.dirty_rect && ev.rgba) {
      renderer.applyPatch(ev.dirty_rect, ev.rgba);
      renderer.renderNow();
    }
  },
});

let previewCount = 0;
const procgen = new ProcgenPanelController({
  docId: 'doc-integ-1',
  width: 64,
  height: 64,
  onPreview: (dirtyRect, rgba) => {
    previewCount += 1;
    renderer.applyPatch(dirtyRect, rgba);
    renderer.renderNow();
  },
  transport: mockTransport,
});

// Live DirtyRect preview across all 8 biomes (must NOT poison daemon stream.lastSeq)
const digests = new Set();
for (const biome of BIOME_PRESETS) {
  const res = procgen.preview({ preset: biome.id, seed: 101, clutBits: 4, dither: 'bayer4x4' });
  assert.equal(res.ok, true);
  assert.equal(res.dirtyRect.w, 64);
  assert.equal(res.dirtyRect.h, 64);
  assert.equal(mockCtx.imageSmoothingEnabled, false);
  // Sample first 16 bytes to confirm distinct biome outputs
  digests.add(Array.from(renderer.framebuffer.slice(0, 16)).join(','));
}
assert.equal(previewCount, 8);
assert.equal(stream.lastSeq, -1, 'local procgen previews must never advance daemon stream.lastSeq');
assert.ok(digests.size >= 6, 'biomes should produce distinct textures');

// Apply to daemon RPC (including error-handling check for rejected transport & structured errors)
const applyRes = await procgen.applyToDaemon({ layerId: 1, frameId: 2 });
assert.equal(applyRes.ok, true);
assert.equal(rpcCalls.length, 1);
assert.equal(rpcCalls[0].endpoint, '/api/pixel/rpc');
assert.equal(rpcCalls[0].body.method, 'pixel.noise_generate');
assert.equal(rpcCalls[0].body.params.layer_id, 1);
assert.equal(rpcCalls[0].body.params.frame_id, 2);

const failingProcgen = new ProcgenPanelController({
  docId: 'doc-err',
  transport: async () => ({ ok: false, error: 'human_takeover_active' }),
});
const errRes = await failingProcgen.applyToDaemon();
assert.equal(errRes.ok, false);
assert.equal(errRes.error, 'human_takeover_active');

// End-to-end export triggers across all 4 export presets
const exporter = new ExportDialogController({
  docId: 'doc-integ-1',
  transport: mockTransport,
});

const r1 = await exporter.export({ presetId: 'owo_engine_clut', path: 'exports/rock_128.png', size: 128, clutBits: 8 });
assert.equal(r1.ok, true);
const r2 = await exporter.export({ presetId: 'owo_buddy', path: 'exports/buddy_16x16.png' });
assert.equal(r2.ok, true);
const r3 = await exporter.export({ presetId: 'sprite_sheet', path: 'exports/hero.gif', format: 'gif' });
assert.equal(r3.ok, true);
const r4 = await exporter.export({ presetId: 'aseprite', path: 'exports/hero.aseprite' });
assert.equal(r4.ok, true);
assert.equal(rpcCalls.length, 5);

// Fail-closed path traversal never reaches transport
const bad = await exporter.export({ presetId: 'owo_engine_clut', path: '../../etc/passwd', size: 64, clutBits: 4 });
assert.equal(bad.ok, false);
assert.equal(rpcCalls.length, 5, 'rejected path must never invoke transport');

console.log(JSON.stringify({ ok: true, biomes_previewed: 8, rpc_calls: rpcCalls.length }));
"""
    proc = _run_node(integ_js, repo_root)
    if proc.returncode != 0:
        errors.append(
            {
                "code": "integration_failed",
                "file": "ui/procgen.js",
                "message": proc.stderr.strip() or proc.stdout.strip() or "node integration failed",
            }
        )

    return {
        "tier": 2,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "errors": errors,
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    sim_js = r"""
import assert from 'node:assert/strict';
import { TimelineController } from './ui/timeline.js';

function runDeterministicTrace() {
  const tl = new TimelineController({ width: 16, height: 16, layerIds: [1] });
  // 4 frames: 100ms, 50ms, 150ms, 100ms (total 400ms)
  tl.setFrameDuration(0, 100);
  tl.addFrame(50);
  tl.addFrame(150);
  tl.addFrame(100);

  assert.equal(tl.addTag({ name: 'walk', from: 1, to: 3, direction: 'ping_pong' }).ok, true);
  assert.equal(tl.addTag({ name: 'rev', from: 0, to: 2, direction: 'reverse' }).ok, true);

  const trace = [];
  // 1. Forward full-timeline playback
  tl.play();
  for (const dt of [0, 50, 50, 50, 150, 100, 400, 125]) {
    const tick = tl.advanceMs(dt);
    trace.push(['fwd', dt, tick.frameIndex, tick.accumulatedMs, tick.loopsCompleted, tick.state]);
  }
  // Expected after 0+50+50=100 -> f1(0ms); +50 -> f2(0ms); +150 -> f3(0ms); +100 -> f0(0ms, loop 1);
  // +400 -> f0(0ms, loop 1); +125 -> f1(25ms)
  assert.equal(tl.activeFrameIndex, 1);
  assert.equal(tl.accumulatedMs, 25);
  assert.equal(tl.completedLoops, 2);

  // 2. Ping-pong tag loop: frames [1, 2, 3, 2] -> durations [50, 150, 100, 150] = 450ms/cycle
  assert.equal(tl.setActiveTag('walk'), true);
  assert.deepEqual(tl.activeSequence(), [1, 2, 3, 2]);
  tl.play();
  const ppFrames = [tl.activeFrameIndex];
  for (const dt of [50, 150, 100, 150, 50]) {
    const tick = tl.advanceMs(dt);
    ppFrames.push(tick.frameIndex);
    trace.push(['pp', dt, tick.frameIndex, tick.accumulatedMs, tick.loopsCompleted, tick.state]);
  }
  assert.deepEqual(ppFrames, [1, 2, 3, 2, 1, 2]);
  assert.equal(tl.completedLoops, 1);

  // 3. Reverse tag non-looping: frames [2, 1, 0] -> durations [150, 50, 100] = 300ms then stop at frame 0
  assert.equal(tl.setActiveTag('rev'), true);
  assert.deepEqual(tl.activeSequence(), [2, 1, 0]);
  tl.setLooping(false);
  tl.play();
  const revEnd = tl.advanceMs(500);
  assert.equal(revEnd.frameIndex, 0);
  assert.equal(revEnd.state, 'stopped');
  assert.equal(revEnd.loopsCompleted, 1);
  trace.push(['rev', 500, revEnd.frameIndex, revEnd.accumulatedMs, revEnd.loopsCompleted, revEnd.state]);

  // 4. Scrubbing outside active tag clears activeTag and resets accumulatedMs
  const scrub = tl.seekFrame(3);
  assert.equal(scrub.frameIndex, 3);
  assert.equal(tl.activeTag, null);
  assert.equal(tl.accumulatedMs, 0);
  trace.push(['scrub', 0, scrub.frameIndex, scrub.accumulatedMs, scrub.loopsCompleted, scrub.state]);

  return JSON.stringify(trace);
}

const runA = runDeterministicTrace();
const runB = runDeterministicTrace();
assert.equal(runA, runB, 'deterministic integer ms playback trace must match identically across runs');
console.log(JSON.stringify({ ok: true, trace_steps: JSON.parse(runA).length, deterministic: true }));
"""
    proc = _run_node(sim_js, repo_root)
    if proc.returncode != 0:
        return {
            "tier": 3,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 3),
            "error": proc.stderr.strip() or proc.stdout.strip(),
        }
    out = json.loads(proc.stdout.strip())
    return {
        "tier": 3,
        "ok": bool(out.get("ok")),
        "elapsed_s": round(time.monotonic() - t0, 3),
        **out,
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    fuzz_js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer } from './ui/viewport.js';
import { DirtyRectStreamClient } from './ui/stream.js';
import { TimelineController } from './ui/timeline.js';
import { ProcgenPanelController, BIOME_PRESETS } from './ui/procgen.js';
import { ExportDialogController } from './ui/export.js';

let seed = 0x50495833;
function nextU32() {
  seed ^= (seed << 13) >>> 0;
  seed ^= (seed >>> 17) >>> 0;
  seed ^= (seed << 5) >>> 0;
  return seed >>> 0;
}

let smoothingViolations = 0;
const mockCtx = {
  imageSmoothingEnabled: true,
  fillStyle: '',
  strokeStyle: '',
  lineWidth: 1,
  globalAlpha: 1,
  clearRect() { if (this.imageSmoothingEnabled !== false) smoothingViolations++; },
  fillRect() {},
  beginPath() {},
  moveTo() {},
  lineTo() {},
  stroke() {},
  save() {},
  restore() {},
};

const renderer = new Canvas2DRenderer({
  ctx: mockCtx,
  canvasWidth: 16,
  canvasHeight: 16,
  viewportWidth: 128,
  viewportHeight: 128,
  zoom: 8,
});

const stream = new DirtyRectStreamClient({
  onDirtyRect: (ev) => {
    if (ev.dirty_rect && ev.rgba) {
      renderer.applyPatch(ev.dirty_rect, ev.rgba);
      renderer.renderNow();
    }
  },
});

let previewApplied = 0;
const procgen = new ProcgenPanelController({
  docId: 'doc-fuzz',
  width: 16,
  height: 16,
  onPreview: (dirtyRect, rgba) => {
    previewApplied += 1;
    renderer.applyPatch(dirtyRect, rgba);
    renderer.renderNow();
  },
});

// Phase 1: 10,000 rapid seed scrubbing & biome switches
const PROCGEN_OPS = 10000;
for (let i = 0; i < PROCGEN_OPS; i++) {
  const biome = BIOME_PRESETS[nextU32() % BIOME_PRESETS.length].id;
  const s = nextU32();
  const clutBits = (nextU32() & 1) === 0 ? 4 : 8;
  const dither = (nextU32() & 1) === 0 ? 'bayer4x4' : 'none';
  const res = procgen.preview({ preset: biome, seed: s, clutBits, dither });
  assert.equal(res.ok, true);
}
assert.equal(smoothingViolations, 0);
assert.equal(previewApplied, PROCGEN_OPS);
assert.equal(stream.lastSeq, -1, 'fuzz seed scrubbing must leave daemon stream.lastSeq untouched');

// Phase 2: 8,000 bulk frame add/delete, linked-cel churn, tag edits & clock advances
const TIMELINE_OPS = 8000;
const tl = new TimelineController({ width: 8, height: 8, layerIds: [1, 2] });
tl.play();
const dirs = ['forward', 'reverse', 'ping_pong'];
for (let i = 0; i < TIMELINE_OPS; i++) {
  const op = nextU32() % 7;
  if (op === 0 && tl.frames.length < 32) {
    tl.addFrame(1 + (nextU32() % 500));
  } else if (op === 1) {
    tl.deleteFrame(nextU32() % tl.frames.length);
  } else if (op === 2 && tl.frames.length >= 2) {
    const a = nextU32() % tl.frames.length;
    const b = nextU32() % tl.frames.length;
    tl.linkCel(1, a, b);
  } else if (op === 3) {
    tl.unlinkCel(1, nextU32() % tl.frames.length);
  } else if (op === 4) {
    const a = nextU32() % tl.frames.length;
    const b = nextU32() % tl.frames.length;
    const from = Math.min(a, b);
    const to = Math.max(a, b);
    tl.addTag({ name: `t${i % 4}`, from, to, direction: dirs[nextU32() % 3] });
    if ((nextU32() & 1) === 0) {
      tl.setActiveTag(`t${i % 4}`);
    } else {
      tl.setActiveTag(null);
    }
  } else if (op === 5) {
    tl.seekFrame(nextU32() % tl.frames.length);
  } else {
    tl.advanceMs(nextU32() % 2000);
  }
  assert.ok(tl.frames.length >= 1, 'frame count must never drop below 1');
  assert.ok(tl.activeFrameIndex >= 0 && tl.activeFrameIndex < tl.frames.length);
  assert.ok(Number.isInteger(tl.accumulatedMs) && tl.accumulatedMs >= 0);
}

// Phase 3: 2,000 concurrent export click storm (verify zero overlapping in-flight writes)
const EXPORT_OPS = 2000;
let activeInFlight = 0;
let maxObservedConcurrent = 0;
let completedTransportCalls = 0;

const exporter = new ExportDialogController({
  docId: 'doc-fuzz',
  transport: async (_ep, body) => {
    activeInFlight += 1;
    if (activeInFlight > maxObservedConcurrent) {
      maxObservedConcurrent = activeInFlight;
    }
    await Promise.resolve();
    activeInFlight -= 1;
    completedTransportCalls += 1;
    return { ok: true, path: body.params.path };
  },
});

for (let batch = 0; batch < EXPORT_OPS / 10; batch++) {
  const promises = [];
  for (let k = 0; k < 10; k++) {
    promises.push(
      exporter.export({
        presetId: k % 2 === 0 ? 'owo_engine_clut' : 'owo_buddy',
        path: `exports/f_${batch}_${k}.png`,
        size: 64,
        clutBits: 4,
      })
    );
  }
  await Promise.all(promises);
}
assert.equal(maxObservedConcurrent, 1, 'concurrent export clicks must never overlap transport writes');
assert.equal(exporter.inFlight, false, 'inFlight lock must cleanly reset after bursts');
assert.equal(completedTransportCalls, EXPORT_OPS / 10, 'exactly one export per concurrent burst should execute');

console.log(JSON.stringify({
  ok: true,
  procgen_ops: PROCGEN_OPS,
  timeline_ops: TIMELINE_OPS,
  export_ops: EXPORT_OPS,
  total_ops: PROCGEN_OPS + TIMELINE_OPS + EXPORT_OPS,
  max_observed_concurrent_exports: maxObservedConcurrent,
  smoothing_violations: smoothingViolations,
}));
"""
    proc = _run_node(fuzz_js, repo_root)
    if proc.returncode != 0:
        return {
            "tier": 4,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 3),
            "error": proc.stderr.strip() or proc.stdout.strip(),
        }
    out = json.loads(proc.stdout.strip())
    return {
        "tier": 4,
        "ok": bool(out.get("ok")),
        "elapsed_s": round(time.monotonic() - t0, 3),
        **out,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="PIX-13 4-Tier verification suite")
    parser.add_argument("--tier", choices=("1", "2", "3", "4", "all"), default="all")
    parser.add_argument("--repo-root", default=None)
    args = parser.parse_args(argv)

    repo_root = Path(args.repo_root).resolve() if args.repo_root else Path(__file__).resolve().parent.parent

    results: list[dict[str, Any]] = []
    tiers = ("1", "2", "3", "4") if args.tier == "all" else (args.tier,)
    for t in tiers:
        if t == "1":
            results.append(run_tier1_unit(repo_root))
        elif t == "2":
            results.append(run_tier2_integration(repo_root))
        elif t == "3":
            results.append(run_tier3_sim(repo_root))
        elif t == "4":
            results.append(run_tier4_fuzz(repo_root))

    overall_ok = all(r["ok"] for r in results)
    print(json.dumps({"ok": overall_ok, "results": results}, indent=2))
    return 0 if overall_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
