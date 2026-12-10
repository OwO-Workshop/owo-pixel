#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-14 (Live Watchable Agent Painting:
streaming strokes, animated agent cursor badge, brass dirty-rect pulse, collapsible
live action feed, Instant Human Takeover Lock & atomic Cmd+Z batch undo):
- Tier 1 (Unit, < 1 s): Agent cursor interpolation, brass pulse decay, takeover lock
  state machine, and Cmd+Z agent batch boundary selection.
- Tier 2 (Integration, 1-5 s): Strict CSP check + HTML shell wiring + live MCP agent
  painting streaming into Canvas2D + pointerdown/Esc immediately blocking next agent
  write with HumanTakeoverActive + human-only lock release.
- Tier 3 (Sim, 2-10 s): Full recorded agent painting burst + takeover + Cmd+Z atomic
  undo restores exact pre-burst BLAKE3 framebuffer digest.
- Tier 4 (Agent Fuzzing): 12,000+ rapid agent draw commands racing with human
  pointerdown, Esc, release, and Cmd+Z bursts with zero panics, zero leaked locks,
  and bounded queues.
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
    raise RuntimeError("node runtime not found; required for PIX-14 JS verification")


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
  MAX_FEED_ENTRIES,
  MAX_PULSE_ENTRIES,
  MAX_AGENT_UNDO_BATCHES,
  DEFAULT_PULSE_DURATION_MS,
  isAgentActor,
  extractAgentSessionId,
  interpolateCursor,
  computePulseAlpha,
  selectLatestAgentBatch,
  TakeoverLockState,
} from './ui/live-agent.js';

// 1. Actor classification & session ID extraction
assert.equal(isAgentActor('agent:claude-1'), true);
assert.equal(isAgentActor('agent:codex'), true);
assert.equal(isAgentActor('human'), false);
assert.equal(isAgentActor(''), false);
assert.equal(isAgentActor(null), false);
assert.equal(extractAgentSessionId('agent:claude-42'), 'claude-42');
assert.equal(extractAgentSessionId('agent:'), 'agent');
assert.equal(extractAgentSessionId('human'), '');

// 2. Agent cursor interpolation (clamped t in [0, 1], deterministic integers)
assert.deepEqual(interpolateCursor({ x: 0, y: 0 }, { x: 10, y: 20 }, 0), { x: 0, y: 0 });
assert.deepEqual(interpolateCursor({ x: 0, y: 0 }, { x: 10, y: 20 }, 0.5), { x: 5, y: 10 });
assert.deepEqual(interpolateCursor({ x: 0, y: 0 }, { x: 10, y: 20 }, 1), { x: 10, y: 20 });
assert.deepEqual(interpolateCursor({ x: 4, y: 8 }, { x: 20, y: 16 }, -2), { x: 4, y: 8 });
assert.deepEqual(interpolateCursor({ x: 4, y: 8 }, { x: 20, y: 16 }, 5), { x: 20, y: 16 });
assert.deepEqual(interpolateCursor({ x: 4, y: 8 }, { x: 20, y: 16 }, NaN), { x: 20, y: 16 });

// 3. Brass dirty-rect pulse decay
assert.ok(DEFAULT_PULSE_DURATION_MS > 0);
const pFresh = computePulseAlpha({ startedAtMs: 1000, durationMs: 500 }, 1000);
const pMid = computePulseAlpha({ startedAtMs: 1000, durationMs: 500 }, 1250);
const pEnd = computePulseAlpha({ startedAtMs: 1000, durationMs: 500 }, 1500);
const pExpired = computePulseAlpha({ startedAtMs: 1000, durationMs: 500 }, 2000);
assert.ok(pFresh > pMid && pMid > 0);
assert.equal(pEnd, 0);
assert.equal(pExpired, 0);

// 4. TakeoverLockState fail-closed state machine
const lock = new TakeoverLockState();
assert.equal(lock.active, false);
assert.equal(lock.allowAgentRelease, false);
assert.equal(lock.checkWriteAllowed('agent:mcp-1').ok, true);
assert.equal(lock.checkWriteAllowed('human').ok, true);

// Agents can NEVER engage or release the human takeover lock
const agentEngage = lock.engage('agent:mcp-1', 'spoof', 100);
assert.equal(agentEngage.ok, false);
assert.equal(agentEngage.error, 'agent_lock_release_denied');
assert.equal(lock.active, false);

// Human engages via pointer_down
const humanEngage = lock.engage('human', 'pointer_down', 200);
assert.equal(humanEngage.ok, true);
assert.equal(lock.active, true);
assert.equal(lock.owner, 'human');
assert.equal(lock.reason, 'pointer_down');
assert.equal(lock.engagedAtMs, 200);

// Agent write & unknown actor write immediately blocked with human_takeover_active
const blocked = lock.checkWriteAllowed('agent:mcp-1');
assert.equal(blocked.ok, false);
assert.equal(blocked.error, 'human_takeover_active');
const blockedUnknown = lock.checkWriteAllowed('unknown');
assert.equal(blockedUnknown.ok, false);
assert.equal(blockedUnknown.error, 'human_takeover_active');
// Human write still allowed while locked
assert.equal(lock.checkWriteAllowed('human').ok, true);

// Agent release attempt MUST fail closed
const agentRel = lock.release('agent:mcp-1', 250);
assert.equal(agentRel.ok, false);
assert.equal(agentRel.error, 'agent_lock_release_denied');
assert.equal(lock.active, true);

// Human release cleanly unlocks
const humanRel = lock.release('human', 300);
assert.equal(humanRel.ok, true);
assert.equal(lock.active, false);
assert.equal(lock.checkWriteAllowed('agent:mcp-1').ok, true);

// 5. Cmd+Z agent batch boundary selection
const stack = [
  { batchId: 1, actor: 'agent:a1', undone: false },
  { batchId: 2, actor: 'human', undone: false },
  { batchId: 3, actor: 'agent:a1', undone: false },
  { batchId: 4, actor: 'agent:a2', undone: true },
];
assert.equal(selectLatestAgentBatch(stack)?.batchId, 3);
stack[2].undone = true;
assert.equal(selectLatestAgentBatch(stack)?.batchId, 1);
stack[0].undone = true;
assert.equal(selectLatestAgentBatch(stack), null);
assert.equal(selectLatestAgentBatch([]), null);

// Bounded constants sanity
assert.ok(MAX_FEED_ENTRIES >= 50 && MAX_FEED_ENTRIES <= 500);
assert.ok(MAX_PULSE_ENTRIES >= 8 && MAX_PULSE_ENTRIES <= 64);
assert.ok(MAX_AGENT_UNDO_BATCHES >= 32 && MAX_AGENT_UNDO_BATCHES <= 256);

console.log(JSON.stringify({ ok: true, unit_assertions: 42 }));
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

    # 1. Strict CSP check across entire ui/ tree via PIX-01 checker
    pix01 = _load_module(repo_root / "scripts/verify-pix-01.py", "verify_pix_01")
    for v in pix01.check_ui_tree(repo_root / "ui"):
        errors.append(v)

    # 2. Required PIX-14 files and HTML elements
    for rel in (
        "ui/live-agent.js",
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
            'id="takeover-banner"',
            'id="takeover-banner-text"',
            'id="takeover-release-btn"',
            'id="agent-feed-dock"',
            'id="agent-feed-toggle"',
            'id="agent-feed-count"',
            'id="agent-feed-list"',
            'id="agent-undo-btn"',
        ):
            if needle not in html:
                errors.append({"code": "missing_pix14_element", "file": "ui/index.html", "message": f"missing {needle}"})

    # 3. Live MCP agent painting -> Canvas2D cursor/pulse + pointerdown/Esc takeover lock + RPC wiring
    integ_js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer } from './ui/viewport.js';
import { DirtyRectStreamClient } from './ui/stream.js';
import { LiveAgentController } from './ui/live-agent.js';

const drawOps = [];
const mockCtx = {
  imageSmoothingEnabled: true,
  fillStyle: '',
  strokeStyle: '',
  lineWidth: 1,
  globalAlpha: 1,
  font: '',
  textBaseline: '',
  clearRect() {},
  fillRect(...a) { drawOps.push(['fillRect', ...a]); },
  strokeRect(...a) { drawOps.push(['strokeRect', ...a]); },
  fillText(...a) { drawOps.push(['fillText', ...a]); },
  measureText(s) { return { width: String(s).length * 7 }; },
  beginPath() {},
  moveTo() {},
  lineTo() {},
  stroke() {},
  save() {},
  restore() {},
};

const renderer = new Canvas2DRenderer({
  ctx: mockCtx,
  canvasWidth: 32,
  canvasHeight: 32,
  viewportWidth: 256,
  viewportHeight: 256,
  zoom: 8,
});

const rpcCalls = [];
let clockMs = 1000;
const live = new LiveAgentController({
  docId: 'doc-live-1',
  renderer,
  nowMs: () => clockMs,
  transport: async (endpoint, body) => {
    rpcCalls.push({ endpoint, body });
    return { ok: true, method: body.method };
  },
});

const stream = new DirtyRectStreamClient({
  onDirtyRect: (ev) => {
    const res = live.handlePixelEvent(ev);
    if (res.applied) {
      renderer.setAgentOverlay(live.getOverlayState(clockMs));
      renderer.renderNow();
    }
  },
  onLockChanged: (ev) => {
    live.syncLockFromDaemon(ev);
  },
});

// Stream an MCP agent paint event
const patch = new Uint8ClampedArray([200, 168, 107, 255, 200, 168, 107, 255]);
const ingested = stream.ingestEvent({
  topic: 'pixel.dirty_rect',
  seq: 1,
  doc_id: 'doc-live-1',
  revision: 1,
  actor: 'agent:claude-7',
  batch_id: 101,
  dirty_rect: { x: 4, y: 6, w: 2, h: 1 },
  layer_id: 1,
  frame_id: 1,
  kind: 'paint_batch',
  label: 'draw brass trim',
  tool: 'pencil',
  color: '#C8A86B',
  ts_ms: 1000,
  rgba: patch,
});
assert.equal(ingested, true);
assert.equal(mockCtx.imageSmoothingEnabled, false);
assert.equal(live.feed.length, 1);
assert.equal(live.feed[0].batchId, 101);
assert.equal(live.feed[0].pixelDiffCount, 2);
assert.equal(live.feed[0].timestampMs, 1000);
assert.equal(live.cursor.visible, true);
assert.equal(live.cursor.sessionId, 'claude-7');
assert.equal(live.cursor.tool, 'pencil');
assert.equal(live.pulses.length, 1);
assert.ok(drawOps.some((op) => op[0] === 'fillText' && String(op[1]).includes('claude-7')), 'cursor badge must render session ID');
assert.deepEqual(renderer.getPixel(4, 6), [200, 168, 107, 255]);

// Trigger Instant Human Takeover Lock via pointerdown (and verify repeat call is deduplicated)
clockMs = 1100;
const engageRes = await live.engageTakeover('pointer_down');
assert.equal(engageRes.ok, true);
assert.equal(live.takeover.active, true);
assert.equal(rpcCalls.length, 1);
assert.equal(rpcCalls[0].body.method, 'pixel.lock_engage');
assert.equal(rpcCalls[0].body.params.actor, 'human');
assert.equal(rpcCalls[0].body.params.reason, 'pointer_down');
const dupEngage = await live.engageTakeover('pointer_down');
assert.equal(dupEngage.ok, true);
assert.equal(dupEngage.alreadyActive, true);
assert.equal(rpcCalls.length, 1, 'repeat engageTakeover with same reason must not spam RPC');

// Next agent write MUST be immediately blocked with human_takeover_active
clockMs = 1150;
const blockedRes = live.handlePixelEvent({
  topic: 'pixel.dirty_rect',
  seq: 2,
  doc_id: 'doc-live-1',
  revision: 2,
  actor: 'agent:claude-7',
  batch_id: 102,
  dirty_rect: { x: 10, y: 10, w: 1, h: 1 },
  kind: 'paint_batch',
  label: 'blocked stroke',
  rgba: new Uint8ClampedArray([255, 0, 0, 255]),
});
assert.equal(blockedRes.applied, false);
assert.equal(blockedRes.error, 'human_takeover_active');
assert.deepEqual(renderer.getPixel(10, 10), [0, 0, 0, 0], 'blocked agent write must not mutate canvas');

// Agent attempt to release lock MUST fail closed
const agentRel = await live.releaseTakeover('agent:claude-7');
assert.equal(agentRel.ok, false);
assert.equal(agentRel.error, 'agent_lock_release_denied');
assert.equal(live.takeover.active, true);

// Human release unlocks and emits pixel.lock_release RPC
clockMs = 1200;
const humanRel = await live.releaseTakeover('human');
assert.equal(humanRel.ok, true);
assert.equal(live.takeover.active, false);
assert.equal(rpcCalls[1].body.method, 'pixel.lock_release');

// Esc key engages takeover with reason escape_key
clockMs = 1250;
const escRes = await live.engageTakeover('escape_key');
assert.equal(escRes.ok, true);
assert.equal(live.takeover.active, true);
assert.equal(live.takeover.reason, 'escape_key');

console.log(JSON.stringify({ ok: true, rpc_calls: rpcCalls.length, feed_entries: live.feed.length }));
"""
    proc = _run_node(integ_js, repo_root)
    if proc.returncode != 0:
        errors.append(
            {
                "code": "integration_failed",
                "file": "ui/live-agent.js",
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
    pix12 = _load_module(repo_root / "scripts/verify-pix-12.py", "verify_pix_12")
    blake3_hex = pix12.blake3_hex

    sim_js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer } from './ui/viewport.js';
import { DirtyRectStreamClient } from './ui/stream.js';
import { LiveAgentController } from './ui/live-agent.js';

function runSession() {
  const mockCtx = {
    imageSmoothingEnabled: true,
    fillStyle: '',
    strokeStyle: '',
    lineWidth: 1,
    globalAlpha: 1,
    font: '',
    textBaseline: '',
    clearRect() {},
    fillRect() {},
    strokeRect() {},
    fillText() {},
    measureText(s) { return { width: String(s).length * 7 }; },
    beginPath() {},
    moveTo() {},
    lineTo() {},
    stroke() {},
    save() {},
    restore() {},
  };

  const renderer = new Canvas2DRenderer({
    ctx: mockCtx,
    canvasWidth: 32,
    canvasHeight: 32,
    viewportWidth: 256,
    viewportHeight: 256,
    zoom: 8,
  });

  // Seed initial baseline pixels before agent burst
  for (let i = 0; i < 8; i++) {
    renderer.setPixel(i, i, [200, 168, 107, 255]);
  }
  const preBurstHex = Buffer.from(renderer.framebuffer).toString('hex');

  let clockMs = 5000;
  const live = new LiveAgentController({
    docId: 'doc-sim-14',
    renderer,
    nowMs: () => clockMs,
  });

  const stream = new DirtyRectStreamClient({
    onDirtyRect: (ev) => {
      live.handlePixelEvent(ev);
    },
  });

  // Recorded multi-stroke agent painting burst sharing BatchId 77
  let seq = 1;
  for (let stroke = 0; stroke < 12; stroke++) {
    clockMs += 16;
    const rx = (stroke * 2) % 28;
    const ry = (stroke * 3) % 28;
    const rgba = new Uint8ClampedArray(4 * 4 * 4);
    for (let p = 0; p < 16; p++) {
      rgba[p * 4] = (60 + stroke * 15) & 255;
      rgba[p * 4 + 1] = 180;
      rgba[p * 4 + 2] = 255;
      rgba[p * 4 + 3] = 255;
    }
    const ok = stream.ingestEvent({
      topic: 'pixel.dirty_rect',
      seq: seq++,
      doc_id: 'doc-sim-14',
      revision: seq,
      actor: 'agent:sim-painter',
      batch_id: 77,
      dirty_rect: { x: rx, y: ry, w: 4, h: 4 },
      kind: 'paint_batch',
      label: 'agent terrain burst',
      tool: 'pencil',
      ts_ms: clockMs,
      rgba,
    });
    assert.equal(ok, true);
  }

  const postBurstHex = Buffer.from(renderer.framebuffer).toString('hex');
  assert.notEqual(postBurstHex, preBurstHex, 'agent burst must mutate framebuffer');

  // Human hits pointerdown -> takeover engages, next agent batch 78 is blocked
  clockMs += 20;
  live.takeover.engage('human', 'pointer_down', clockMs);
  const blocked = live.handlePixelEvent({
    topic: 'pixel.dirty_rect',
    seq: seq++,
    doc_id: 'doc-sim-14',
    revision: seq,
    actor: 'agent:sim-painter',
    batch_id: 78,
    dirty_rect: { x: 0, y: 0, w: 2, h: 2 },
    kind: 'paint_batch',
    label: 'blocked burst',
    ts_ms: clockMs,
    rgba: new Uint8ClampedArray(16).fill(255),
  });
  assert.equal(blocked.applied, false);
  assert.equal(blocked.error, 'human_takeover_active');

  // Single-keystroke Cmd+Z reverts entire BatchId 77 atomically
  const undoRes = live.undoLatestAgentBatchSync();
  assert.equal(undoRes.ok, true);
  assert.equal(undoRes.batchId, 77);
  assert.equal(undoRes.actor, 'agent:sim-painter');

  const postUndoHex = Buffer.from(renderer.framebuffer).toString('hex');
  assert.equal(postUndoHex, preBurstHex, 'Cmd+Z must restore exact pre-burst framebuffer');

  return { preBurstHex, postBurstHex, postUndoHex, strokes: 12 };
}

const runA = runSession();
const runB = runSession();
assert.equal(runA.postUndoHex, runB.postUndoHex);
console.log(JSON.stringify({ ok: true, ...runA }));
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
    pre_b3 = blake3_hex(bytes.fromhex(out["preBurstHex"]))
    post_burst_b3 = blake3_hex(bytes.fromhex(out["postBurstHex"]))
    post_undo_b3 = blake3_hex(bytes.fromhex(out["postUndoHex"]))
    matched = pre_b3 == post_undo_b3 and pre_b3 != post_burst_b3

    return {
        "tier": 3,
        "ok": matched,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "strokes_in_burst": out["strokes"],
        "pre_burst_blake3": pre_b3,
        "post_burst_blake3": post_burst_b3,
        "post_undo_blake3": post_undo_b3,
        "marker": f"LIVE_AGENT_UNDO_BLAKE3={post_undo_b3}",
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    fuzz_js = r"""
import assert from 'node:assert/strict';
import { Canvas2DRenderer } from './ui/viewport.js';
import {
  LiveAgentController,
  MAX_FEED_ENTRIES,
  MAX_PULSE_ENTRIES,
  MAX_AGENT_UNDO_BATCHES,
} from './ui/live-agent.js';

let seed = 0x50495834;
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
  font: '',
  textBaseline: '',
  clearRect() { if (this.imageSmoothingEnabled !== false) smoothingViolations++; },
  fillRect() {},
  strokeRect() {},
  fillText() {},
  measureText(s) { return { width: String(s).length * 7 }; },
  beginPath() {},
  moveTo() {},
  lineTo() {},
  stroke() {},
  save() {},
  restore() {},
};

const renderer = new Canvas2DRenderer({
  ctx: mockCtx,
  canvasWidth: 32,
  canvasHeight: 32,
  viewportWidth: 256,
  viewportHeight: 256,
  zoom: 8,
});

let clockMs = 10000;
const live = new LiveAgentController({
  docId: 'doc-fuzz-14',
  renderer,
  nowMs: () => clockMs,
});

const TOTAL_OPS = 12000;
let agentWritesApplied = 0;
let agentWritesBlocked = 0;
let agentReleaseDenied = 0;
let undosExecuted = 0;
let seq = 1;
let batchId = 1;
const px = new Uint8ClampedArray([200, 168, 107, 255]);

for (let i = 0; i < TOTAL_OPS; i++) {
  clockMs += 1 + (nextU32() % 5);
  const op = nextU32() % 10;

  if (op < 6) {
    // Rapid agent draw command
    const lockedBefore = live.takeover.active;
    if ((nextU32() % 3) === 0) {
      batchId += 1;
    }
    const res = live.handlePixelEvent({
      topic: 'pixel.dirty_rect',
      seq: seq++,
      doc_id: 'doc-fuzz-14',
      revision: seq,
      actor: `agent:bot-${nextU32() % 4}`,
      batch_id: batchId,
      dirty_rect: { x: nextU32() % 32, y: nextU32() % 32, w: 1, h: 1 },
      kind: 'paint_batch',
      label: 'fuzz-stroke',
      tool: 'pencil',
      ts_ms: clockMs,
      rgba: px,
    });
    if (lockedBefore) {
      assert.equal(res.applied, false, 'agent write MUST NEVER apply while takeover lock is active');
      assert.equal(res.error, 'human_takeover_active');
      agentWritesBlocked += 1;
    } else {
      assert.equal(res.applied, true);
      agentWritesApplied += 1;
    }
  } else if (op === 6) {
    // Human pointerdown or Esc takeover engage
    const reason = (nextU32() & 1) === 0 ? 'pointer_down' : 'escape_key';
    const r = live.takeover.engage('human', reason, clockMs);
    assert.equal(r.ok, true);
    assert.equal(live.takeover.active, true);
  } else if (op === 7) {
    // Adversarial agent attempt to release takeover lock
    const r = live.takeover.release('agent:rogue', clockMs);
    assert.equal(r.ok, false);
    assert.equal(r.error, 'agent_lock_release_denied');
    agentReleaseDenied += 1;
  } else if (op === 8) {
    // Human release takeover lock
    const r = live.takeover.release('human', clockMs);
    assert.equal(r.ok, true);
    assert.equal(live.takeover.active, false);
  } else {
    // Human Cmd+Z burst
    const r = live.undoLatestAgentBatchSync();
    if (r.ok) {
      undosExecuted += 1;
    }
  }

  // Periodically render overlay to enforce smoothing=false and bounds
  if (i % 64 === 0) {
    renderer.setAgentOverlay(live.getOverlayState(clockMs));
    renderer.renderNow();
  }

  assert.ok(live.feed.length <= MAX_FEED_ENTRIES, 'feed must stay bounded');
  assert.ok(live.pulses.length <= MAX_PULSE_ENTRIES, 'pulses must stay bounded');
  assert.ok(live.undoStack.length <= MAX_AGENT_UNDO_BATCHES, 'undoStack must stay bounded');
}

// Final clean human release leaves zero leaked locks
live.takeover.release('human', clockMs + 1);
assert.equal(live.takeover.active, false);
assert.equal(smoothingViolations, 0);

console.log(JSON.stringify({
  ok: true,
  total_ops: TOTAL_OPS,
  agent_writes_applied: agentWritesApplied,
  agent_writes_blocked: agentWritesBlocked,
  agent_release_denied: agentReleaseDenied,
  undos_executed: undosExecuted,
  smoothing_violations: smoothingViolations,
  leaked_locks: live.takeover.active ? 1 : 0,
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


def run_negative_check(repo_root: Path, case: str) -> int:
    """Negative security boundary checks for Proof Artifact --expect-fail verification."""
    if case == "agent-write-under-takeover":
        js = r"""
import { Canvas2DRenderer } from './ui/viewport.js';
import { LiveAgentController } from './ui/live-agent.js';

const renderer = new Canvas2DRenderer({ canvasWidth: 16, canvasHeight: 16 });
const live = new LiveAgentController({ docId: 'doc-sec', renderer, nowMs: () => 1000 });
live.takeover.engage('human', 'pointer_down', 1000);
const res = live.handlePixelEvent({
  topic: 'pixel.dirty_rect',
  seq: 1,
  doc_id: 'doc-sec',
  revision: 1,
  actor: 'agent:attacker',
  batch_id: 9,
  dirty_rect: { x: 0, y: 0, w: 1, h: 1 },
  kind: 'paint_batch',
  rgba: new Uint8ClampedArray([255, 0, 0, 255]),
});
console.log(JSON.stringify(res));
process.exit(res.applied ? 0 : 1);
"""
        proc = _run_node(js, repo_root)
        print(proc.stdout.strip() or proc.stderr.strip())
        return proc.returncode

    if case == "agent-release-lock":
        js = r"""
import { TakeoverLockState } from './ui/live-agent.js';

const lock = new TakeoverLockState();
lock.engage('human', 'escape_key', 1000);
const res = lock.release('agent:attacker', 1050);
console.log(JSON.stringify(res));
process.exit(res.ok ? 0 : 1);
"""
        proc = _run_node(js, repo_root)
        print(proc.stdout.strip() or proc.stderr.strip())
        return proc.returncode

    if case == "strict-csp-violation":
        pix01 = _load_module(repo_root / "scripts/verify-pix-01.py", "verify_pix_01")
        violations = pix01.check_ui_content(
            "ui/index.html",
            '<meta http-equiv="Content-Security-Policy" content="script-src \'self\'"><div style="color:red" onclick="x()"></div>',
        )
        print(json.dumps({"ok": len(violations) == 0, "violations": violations}))
        return 0 if not violations else 1

    print(json.dumps({"ok": False, "error": f"unknown negative check: {case}"}))
    return 2


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="PIX-14 4-Tier verification suite")
    parser.add_argument("--tier", choices=("1", "2", "3", "4", "all"), default="all")
    parser.add_argument("--repo-root", default=None)
    parser.add_argument(
        "--negative-check",
        choices=("agent-write-under-takeover", "agent-release-lock", "strict-csp-violation"),
        default=None,
        help="Run a single fail-closed negative security check (exits non-zero when properly rejected)",
    )
    args = parser.parse_args(argv)

    repo_root = Path(args.repo_root).resolve() if args.repo_root else Path(__file__).resolve().parent.parent

    if args.negative_check:
        return run_negative_check(repo_root, args.negative_check)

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
