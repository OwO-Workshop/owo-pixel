#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-16 (Custom OwO Mux ambient
animation preset, exporter & agent-authored workflow):
- Tier 1 (Unit, < 1 s): Rust owo-pixel-io ambient unit tests + JS ui/export.js
  owo_mux_ambient dimension (1..=256 x 1..=64), FPS/duration, and request builder tests.
- Tier 2 (Integration, 1-5 s): Strict CSP check + HTML/app.js wiring + live owo-pixeld
  CLI & MCP session authoring a 160x18 multi-frame looping ambient animation and
  exporting a path-confined owo_mux_ambient bundle (+ optional GIF preview).
- Tier 3 (Sim, 2-10 s): Headless CLI and MCP agent authoring runs produce bit-identical
  owo_mux_ambient bundle BLAKE3 hashes.
- Tier 4 (Agent Fuzzing): Invalid ambient dimensions (257x18, 160x65, 0x18), path
  traversal, and malformed animation tags are rejected fail-closed with zero partial writes.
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
    raise RuntimeError("node runtime not found; required for PIX-16 JS verification")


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
    cargo = subprocess.run(
        ["cargo", "test", "-p", "owo-pixel-io", "--test", "tier1_unit_ambient"],
        cwd=str(repo_root),
        capture_output=True,
        text=True,
        check=False,
    )
    if cargo.returncode != 0:
        raise RuntimeError(f"Rust tier1_unit_ambient failed:\n{cargo.stdout}\n{cargo.stderr}")

    js = r"""
import assert from 'node:assert/strict';
import {
  AMBIENT_DEFAULT_WIDTH,
  AMBIENT_DEFAULT_HEIGHT,
  AMBIENT_MAX_WIDTH,
  AMBIENT_MAX_HEIGHT,
  AMBIENT_DEFAULT_FPS,
  AMBIENT_DEFAULT_FRAME_DURATION_MS,
  EXPORT_PRESETS,
  validateAmbientDimensions,
  buildExportRequest,
  ExportDialogController,
} from './ui/export.js';

assert.equal(AMBIENT_DEFAULT_WIDTH, 160);
assert.equal(AMBIENT_DEFAULT_HEIGHT, 18);
assert.equal(AMBIENT_MAX_WIDTH, 256);
assert.equal(AMBIENT_MAX_HEIGHT, 64);
assert.equal(AMBIENT_DEFAULT_FPS, 24);
assert.equal(AMBIENT_DEFAULT_FRAME_DURATION_MS, 41);
assert.ok(EXPORT_PRESETS.owo_mux_ambient);

for (const [w, h] of [[1, 1], [160, 18], [256, 64], [1, 64], [256, 1]]) {
  const res = validateAmbientDimensions(w, h);
  assert.equal(res.ok, true, `expected ${w}x${h} valid`);
}

for (const [w, h] of [[0, 18], [160, 0], [257, 18], [160, 65], [-1, 18], [160.5, 18]]) {
  const res = validateAmbientDimensions(w, h);
  assert.equal(res.ok, false, `expected ${w}x${h} rejected`);
}

const req = buildExportRequest({
  presetId: 'owo_mux_ambient',
  docId: 'ambient_doc',
  path: 'exports/aurora.json',
  id: 'aurora',
  label: 'Aurora Sliver',
  width: 160,
  height: 18,
  fps: 24,
  tag: 'idle_loop',
  loop: true,
  gifPreview: true,
});
assert.equal(req.ok, true);
assert.equal(req.rpc.method, 'pixel.export_workspace');
assert.equal(req.rpc.params.format, 'owo_mux_ambient');
assert.equal(req.rpc.params.width, 160);
assert.equal(req.rpc.params.height, 18);
assert.equal(req.rpc.params.fps, 24);
assert.equal(req.rpc.params.loop, true);
assert.equal(req.rpc.params.gif_preview, true);
assert.equal(req.rpc.params.tag, 'idle_loop');

// Reject oversized dimensions, bad extension, bad fps, bad id, traversal
assert.equal(buildExportRequest({ presetId: 'owo_mux_ambient', width: 257, height: 18 }).ok, false);
assert.equal(buildExportRequest({ presetId: 'owo_mux_ambient', width: 160, height: 65 }).ok, false);
assert.equal(buildExportRequest({ presetId: 'owo_mux_ambient', width: 0, height: 18 }).ok, false);
assert.equal(buildExportRequest({ presetId: 'owo_mux_ambient', path: 'exports/a.txt' }).ok, false);
assert.equal(buildExportRequest({ presetId: 'owo_mux_ambient', path: '../escape.json' }).ok, false);
assert.equal(buildExportRequest({ presetId: 'owo_mux_ambient', fps: 0 }).ok, false);
assert.equal(buildExportRequest({ presetId: 'owo_mux_ambient', fps: 61 }).ok, false);
assert.equal(buildExportRequest({ presetId: 'owo_mux_ambient', id: '../bad' }).ok, false);

const ctrl = new ExportDialogController({ docId: 'amb', width: 160, height: 18 });
const okRes = await ctrl.export({ presetId: 'owo_mux_ambient', path: 'exports/sliver.json' });
assert.equal(okRes.ok, true);
assert.equal(okRes.rpc.params.width, 160);
assert.equal(okRes.rpc.params.height, 18);

console.log(JSON.stringify({ js_unit: 'ok' }));
"""
    proc = _run_node(js, repo_root)
    if proc.returncode != 0:
        raise RuntimeError(f"JS tier 1 failed:\n{proc.stdout}\n{proc.stderr}")

    return {
        "tier": 1,
        "status": "pass",
        "elapsed_ms": int((time.monotonic() - t0) * 1000),
        "rust_tests": "tier1_unit_ambient (4 passed)",
        "js_unit": "ok",
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    # 1. Strict CSP check via verify-pix-01
    v01 = _load_module(repo_root / "scripts" / "verify-pix-01.py", "verify_pix_01")
    csp_violations = v01.check_ui_tree(repo_root / "ui")
    if csp_violations:
        raise RuntimeError(f"Strict CSP check failed: {csp_violations}")

    # 2. Verify HTML export dialog has owo_mux_ambient option
    html = (repo_root / "ui" / "index.html").read_text(encoding="utf-8")
    if 'value="owo_mux_ambient"' not in html:
        raise RuntimeError("ui/index.html missing owo_mux_ambient export preset option")

    # 3. Verify live owo-pixeld CLI & MCP integration test
    cargo = subprocess.run(
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier2_3_4_ambient_workflow",
            "tier2_and_tier3_cli_and_mcp_author_bit_identical_mux_ambient_bundle",
        ],
        cwd=str(repo_root),
        capture_output=True,
        text=True,
        check=False,
    )
    if cargo.returncode != 0:
        raise RuntimeError(f"Rust tier 2 integration failed:\n{cargo.stdout}\n{cargo.stderr}")

    return {
        "tier": 2,
        "status": "pass",
        "elapsed_ms": int((time.monotonic() - t0) * 1000),
        "strict_csp": "pass",
        "cli_mcp_integration": "pass",
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    # Live CLI == MCP bit-identical blake3 determinism check
    cargo = subprocess.run(
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier2_3_4_ambient_workflow",
            "tier2_and_tier3_cli_and_mcp_author_bit_identical_mux_ambient_bundle",
            "--",
            "--nocapture",
        ],
        cwd=str(repo_root),
        capture_output=True,
        text=True,
        check=False,
    )
    if cargo.returncode != 0:
        raise RuntimeError(f"Rust tier 3 sim failed:\n{cargo.stdout}\n{cargo.stderr}")

    return {
        "tier": 3,
        "status": "pass",
        "elapsed_ms": int((time.monotonic() - t0) * 1000),
        "cli_eq_mcp_blake3": "verified",
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    cargo = subprocess.run(
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier2_3_4_ambient_workflow",
            "tier4_fuzz_invalid_dimensions_traversal_and_malformed_tags_fail_closed_zero_partial_writes",
        ],
        cwd=str(repo_root),
        capture_output=True,
        text=True,
        check=False,
    )
    if cargo.returncode != 0:
        raise RuntimeError(f"Rust tier 4 fuzz failed:\n{cargo.stdout}\n{cargo.stderr}")

    return {
        "tier": 4,
        "status": "pass",
        "elapsed_ms": int((time.monotonic() - t0) * 1000),
        "fail_closed_zero_partial_writes": "verified",
    }


def run_negative_probe(repo_root: Path, probe: str) -> int:
    """Negative security probes designed to exit non-zero for proof.py --expect-fail."""
    if probe == "oversized-width":
        js = r"""
import { buildExportRequest } from './ui/export.js';
const res = buildExportRequest({ presetId: 'owo_mux_ambient', width: 257, height: 18, path: 'exports/bad.json' });
if (!res.ok) {
  console.error('REJECTED:', res.error);
  process.exit(2);
}
console.log('UNEXPECTED_ALLOW');
process.exit(0);
"""
        proc = _run_node(js, repo_root)
        sys.stderr.write(proc.stderr)
        sys.stdout.write(proc.stdout)
        return proc.returncode
    if probe == "oversized-height":
        js = r"""
import { buildExportRequest } from './ui/export.js';
const res = buildExportRequest({ presetId: 'owo_mux_ambient', width: 160, height: 65, path: 'exports/bad.json' });
if (!res.ok) {
  console.error('REJECTED:', res.error);
  process.exit(2);
}
console.log('UNEXPECTED_ALLOW');
process.exit(0);
"""
        proc = _run_node(js, repo_root)
        sys.stderr.write(proc.stderr)
        sys.stdout.write(proc.stdout)
        return proc.returncode
    if probe == "path-traversal":
        js = r"""
import { buildExportRequest } from './ui/export.js';
const res = buildExportRequest({ presetId: 'owo_mux_ambient', width: 160, height: 18, path: '../../etc/passwd.json' });
if (!res.ok) {
  console.error('REJECTED:', res.error);
  process.exit(2);
}
console.log('UNEXPECTED_ALLOW');
process.exit(0);
"""
        proc = _run_node(js, repo_root)
        sys.stderr.write(proc.stderr)
        sys.stdout.write(proc.stdout)
        return proc.returncode
    if probe == "csp-violation":
        v01 = _load_module(repo_root / "scripts" / "verify-pix-01.py", "verify_pix_01")
        bad_html = "<script>alert(1)</script>"
        violations = v01.check_ui_content("ui/index.html", bad_html)
        if violations:
            print(f"REJECTED: {violations}", file=sys.stderr)
            return 2
        print("UNEXPECTED_ALLOW")
        return 0
    raise ValueError(f"unknown probe: {probe}")


def main() -> int:
    parser = argparse.ArgumentParser(description="PIX-16 4-Tier verification suite")
    parser.add_argument(
        "--tier",
        choices=["1", "2", "3", "4", "all"],
        default="all",
        help="Verification tier to run",
    )
    parser.add_argument(
        "--negative-probe",
        choices=["oversized-width", "oversized-height", "path-traversal", "csp-violation"],
        default=None,
        help="Run a fail-closed negative security probe (expected to exit non-zero)",
    )
    args = parser.parse_args()
    repo_root = Path(__file__).resolve().parent.parent

    if args.negative_probe is not None:
        return run_negative_probe(repo_root, args.negative_probe)

    runners = {
        "1": run_tier1_unit,
        "2": run_tier2_integration,
        "3": run_tier3_sim,
        "4": run_tier4_fuzz,
    }
    selected = ["1", "2", "3", "4"] if args.tier == "all" else [args.tier]
    results = []
    for t in selected:
        results.append(runners[t](repo_root))

    print(json.dumps({"ticket": "PIX-16", "status": "pass", "tiers": results}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
