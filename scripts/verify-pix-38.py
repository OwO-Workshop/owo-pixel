#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for Issue #38 (PIX-FIX Export Formats, .opix & Standalone Download):
- Tier 1 (Unit): owo-pixel-io confined subdir creation + ui/export.js unit tests (.opix, fail-closed
  size/clutBits, structured daemon error extraction, standalone browser download vs daemon-required error,
  and filename/extension sync).
- Tier 2 (Integration): Strict CSP check, ui/index.html .opix preset check, and owo-pixeld
  pixel.export_workspace + CLI/MCP parity integration tests on fresh workspaces without exports/.
- Tier 3 (Sim): Deterministic byte-identical BLAKE3 export verification across multi-frame, multi-layer,
  tagged documents.
- Tier 4 (Agent Fuzzing): Adversarial path/symlink/parameter fuzzing in Rust + JS malformed RPC error
  payload fuzzing.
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


def _load_module(path: Path, name: str) -> Any:
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"failed to load module {path}")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _run_cmd(cmd: list[str], cwd: Path) -> subprocess.CompletedProcess[str]:
    env = os.environ.copy()
    return subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, check=False)


def _run_node(script: str, cwd: Path) -> subprocess.CompletedProcess[str]:
    return _run_cmd(["node", "--input-type=module", "-e", script], cwd)


def run_tier1_unit(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    io_proc = _run_cmd(
        ["cargo", "test", "-p", "owo-pixel-io", "--lib", "fs::tests", "--locked"],
        repo_root,
    )
    if io_proc.returncode != 0:
        return {
            "tier": 1,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 3),
            "error": "owo-pixel-io fs::tests failed",
            "stderr_tail": (io_proc.stderr or io_proc.stdout).strip().splitlines()[-15:],
        }

    js = r"""
import assert from 'node:assert/strict';
import {
  EXPORT_PRESETS,
  ExportDialogController,
  buildExportRequest,
  defaultExportPathForPreset,
  exportStandaloneBrowser,
  extractDaemonError,
} from './ui/export.js';

// 1. Native .opix preset registered and builds valid RPC
assert.ok(EXPORT_PRESETS.opix);
assert.equal(EXPORT_PRESETS.opix.defaultPath, 'exports/project.opix');
const opixReq = buildExportRequest({ presetId: 'opix', width: 32, height: 32 });
assert.equal(opixReq.ok, true);
assert.equal(opixReq.rpc.method, 'pixel.export_workspace');
assert.equal(opixReq.rpc.params.preset, 'opix');
assert.equal(opixReq.rpc.params.format, 'opix');
assert.equal(opixReq.rpc.params.path, 'exports/project.opix');

// 2. Fail-closed validation of size and clutBits (no silent coercion)
for (const badSize of [0, 32, 96, 256, -64, 64.5, '64', null, NaN]) {
  const r = buildExportRequest({ presetId: 'owo_engine_clut', size: badSize, clutBits: 4 });
  assert.equal(r.ok, false, `size=${String(badSize)} must fail closed`);
}
for (const badBits of [0, 2, 16, 32, -4, '4', null, NaN]) {
  const r = buildExportRequest({ presetId: 'owo_engine_clut', size: 64, clutBits: badBits });
  assert.equal(r.ok, false, `clutBits=${String(badBits)} must fail closed`);
}
const okClut = buildExportRequest({ presetId: 'owo_engine_clut', size: 128, clutBits: 8 });
assert.equal(okClut.ok, true);
assert.equal(okClut.rpc.params.width, 128);
assert.equal(okClut.rpc.params.clut_bits, 8);

// 3. Filename / extension sync helper
assert.equal(defaultExportPathForPreset('owo_engine_clut', { size: 64 }), 'exports/owo_engine_64.png');
assert.equal(defaultExportPathForPreset('owo_engine_clut', { size: 128 }), 'exports/owo_engine_128.png');
assert.equal(defaultExportPathForPreset('sprite_sheet', { format: 'png' }), 'exports/spritesheet.png');
assert.equal(defaultExportPathForPreset('sprite_sheet', { format: 'gif' }), 'exports/spritesheet.gif');
assert.equal(defaultExportPathForPreset('sprite_sheet', { format: 'json' }), 'exports/spritesheet.json');
assert.equal(defaultExportPathForPreset('opix'), 'exports/project.opix');

// 4. Structured daemon error extraction (with and without ok: false; never [object Object])
assert.equal(
  extractDaemonError({ error: { code: 'INVALID_PARAMS', message: 'bad format' } }),
  'INVALID_PARAMS: bad format'
);
assert.equal(
  extractDaemonError({ ok: false, error: { code: 'PATH_REJECTED', message: 'symlink' } }),
  'PATH_REJECTED: symlink'
);
assert.equal(extractDaemonError({ error: 'plain_err' }), 'plain_err');
assert.equal(extractDaemonError({ ok: false }), 'daemon rejected export_workspace');
assert.equal(extractDaemonError({ ok: true, path: 'exports/a.png' }), null);

const ctrlStructuredErr = new ExportDialogController({
  docId: 'd1',
  transport: async () => ({ error: { code: 'INVALID_PARAMS', message: 'unsupported' } }),
});
const errRes1 = await ctrlStructuredErr.export({ presetId: 'opix' });
assert.equal(errRes1.ok, false);
assert.equal(errRes1.error, 'INVALID_PARAMS: unsupported');
assert.ok(!errRes1.error.includes('[object Object]'));

const ctrlStructuredErrWithFalse = new ExportDialogController({
  docId: 'd1',
  transport: async () => ({ ok: false, error: { code: 'PATH_REJECTED', message: 'outside root' } }),
});
const errRes2 = await ctrlStructuredErrWithFalse.export({ presetId: 'opix' });
assert.equal(errRes2.ok, false);
assert.equal(errRes2.error, 'PATH_REJECTED: outside root');

// 5. Real standalone browser download (PNG & JSON & Ambient) vs honest daemon-required error
const downloads = [];
const revoked = [];
const scheduledRevokes = [];
const mockEnv = {
  document: {
    body: { appendChild() {} },
    createElement(tag) {
      if (tag === 'canvas') {
        return {
          width: 0,
          height: 0,
          getContext() {
            return {
              imageSmoothingEnabled: true,
              createImageData(w, h) { return { data: new Uint8ClampedArray(w * h * 4) }; },
              putImageData() {},
            };
          },
          toBlob(cb, mime) {
            cb({ size: 128, type: mime });
          },
        };
      }
      return {
        href: '',
        download: '',
        parentNode: { removeChild() {} },
        click() { downloads.push({ download: this.download, href: this.href }); },
      };
    },
  },
  URL: {
    createObjectURL(blob) { return `blob:mock-${downloads.length}-${blob.type || 'bin'}`; },
    revokeObjectURL(url) { revoked.push(url); },
  },
  scheduleRevoke(fn) { scheduledRevokes.push(fn); },
  Blob: class MockBlob {
    constructor(parts, opts) { this.parts = parts; this.type = opts?.type || ''; }
  },
  getFrames: () => ({
    width: 16,
    height: 16,
    frames: [
      { rgba: new Uint8ClampedArray(16 * 16 * 4).fill(255), durationMs: 100 },
      { rgba: new Uint8ClampedArray(16 * 16 * 4).fill(128), durationMs: 120 },
    ],
  }),
};

const localCtrl = new ExportDialogController({
  docId: 'standalone-1',
  width: 16,
  height: 16,
  localExporter: (params) => exportStandaloneBrowser(params, mockEnv),
});

// PNG sprite sheet triggers real browser download with deferred revoke
const pngDl = await localCtrl.export({ presetId: 'sprite_sheet', format: 'png', path: 'exports/hero.png' });
assert.equal(pngDl.ok, true);
assert.equal(pngDl.mode, 'browser_download');
assert.deepEqual(pngDl.filenames, ['hero.png']);
assert.equal(downloads.length, 1);
assert.equal(downloads[0].download, 'hero.png');
assert.equal(revoked.length, 0, 'revokeObjectURL must be deferred, not synchronous');
assert.equal(scheduledRevokes.length, 1);
scheduledRevokes.pop()();
assert.equal(revoked.length, 1);

// JSON sprite sheet triggers real JSON + PNG browser downloads
const jsonDl = await localCtrl.export({ presetId: 'sprite_sheet', format: 'json', path: 'exports/hero.json' });
assert.equal(jsonDl.ok, true);
assert.equal(jsonDl.mode, 'browser_download');
assert.deepEqual(jsonDl.filenames, ['hero.json', 'hero.png']);
assert.equal(downloads.length, 3);

// PNG render failure (toBlob -> null) must leave 0 orphaned downloads
const failDownloads = [];
const failEnv = {
  ...mockEnv,
  document: {
    ...mockEnv.document,
    createElement(tag) {
      if (tag === 'canvas') {
        return {
          width: 0,
          height: 0,
          getContext() {
            return {
              imageSmoothingEnabled: true,
              createImageData(w, h) { return { data: new Uint8ClampedArray(w * h * 4) }; },
              putImageData() {},
            };
          },
          toBlob(cb) { cb(null); },
        };
      }
      return { click() { failDownloads.push(1); } };
    },
  },
};
const failJson = await exportStandaloneBrowser(
  { preset: 'sprite_sheet', format: 'json', path: 'exports/fail.json' },
  failEnv
);
assert.equal(failJson.ok, false);
assert.equal(failDownloads.length, 0, 'toBlob failure must not download orphaned JSON');

// Ambient gif_preview in standalone mode must fail closed with daemonRequired
const ambGif = await localCtrl.export({
  presetId: 'owo_mux_ambient',
  path: 'exports/amb.json',
  width: 160,
  height: 18,
  gifPreview: true,
});
assert.equal(ambGif.ok, false);
assert.equal(ambGif.daemonRequired, true);

// Tag sequence helper honors reverse and ping_pong
const { buildRangeSequence } = await import('./ui/timeline.js');
assert.deepEqual(buildRangeSequence(0, 2, 'reverse'), [2, 1, 0]);
assert.deepEqual(buildRangeSequence(0, 2, 'ping_pong'), [0, 1, 2, 1]);

// Daemon-only binary formats fail honestly (never fake local success)
for (const req of [
  { presetId: 'opix', path: 'exports/project.opix' },
  { presetId: 'aseprite', path: 'exports/project.aseprite' },
  { presetId: 'sprite_sheet', format: 'gif', path: 'exports/anim.gif' },
  { presetId: 'owo_engine_clut', size: 64, clutBits: 4, path: 'exports/clut.png' },
  { presetId: 'owo_buddy', path: 'exports/buddy.png' },
]) {
  const res = await localCtrl.export(req);
  assert.equal(res.ok, false, `standalone ${req.presetId}/${req.format || ''} must not fake success`);
  assert.equal(res.daemonRequired, true);
  assert.ok(res.error.includes('owo-pixeld'));
}

console.log(JSON.stringify({ ok: true, tier: 1, downloads: downloads.length }));
"""
    js_proc = _run_node(js, repo_root)
    return {
        "tier": 1,
        "ok": js_proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "io_tests": "pass",
        "js_stdout": js_proc.stdout.strip(),
        "stderr_tail": js_proc.stderr.strip().splitlines()[-15:],
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []

    # 1. Strict CSP audit across ui/
    v01 = _load_module(repo_root / "scripts/verify-pix-01.py", "verify_pix_01")
    for violation in v01.check_ui_tree(repo_root / "ui"):
        errors.append(violation)

    # 2. Verify ui/index.html includes .opix preset option
    html = (repo_root / "ui/index.html").read_text(encoding="utf-8")
    if 'value="opix"' not in html:
        errors.append({"file": "ui/index.html", "rule": "missing-opix-preset", "detail": 'value="opix"'})

    # 3. Run owo-pixeld Tier 1 parity + Tier 2 fresh-workspace export integration tests
    for test_name in (
        "tier1_cli_and_mcp_parity_accepts_all_export_formats_and_preset_flags",
        "tier2_export_workspace_all_formats_and_presets_on_fresh_workspace",
    ):
        proc = _run_cmd(
            ["cargo", "test", "-p", "owo-pixeld", "--test", "tier1_2_3_4_pix38_export", test_name, "--locked"],
            repo_root,
        )
        if proc.returncode != 0:
            errors.append({
                "file": "crates/owo-pixeld/tests/tier1_2_3_4_pix38_export.rs",
                "rule": test_name,
                "detail": (proc.stderr or proc.stdout).strip()[-500:],
            })

    return {
        "tier": 2,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "errors": errors,
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    proc = _run_cmd(
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier1_2_3_4_pix38_export",
            "tier3_sim_deterministic_byte_identical_exports",
            "--locked",
        ],
        repo_root,
    )
    return {
        "tier": 3,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "stderr_tail": (proc.stderr or proc.stdout).strip().splitlines()[-15:],
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []

    rust_proc = _run_cmd(
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier1_2_3_4_pix38_export",
            "tier4_fuzz_adversarial_export_paths_and_symlinks_fail_closed",
            "--locked",
        ],
        repo_root,
    )
    if rust_proc.returncode != 0:
        errors.append({
            "file": "crates/owo-pixeld/tests/tier1_2_3_4_pix38_export.rs",
            "rule": "tier4_fuzz_rust",
            "detail": (rust_proc.stderr or rust_proc.stdout).strip()[-500:],
        })

    js_fuzz = r"""
import assert from 'node:assert/strict';
import {
  buildExportRequest,
  extractDaemonError,
  validateWorkspaceExportPath,
} from './ui/export.js';

const badPaths = [
  '', '   ', '../escape.png', 'exports/../escape.png', './foo.png',
  '/etc/passwd', '\\windows\\sys.png', 'C:\\evil.png', 'exports/',
  'exports/bad\x00.png', 'exports/bad\n.png', 'exports/bad\x7f.png',
  'a'.repeat(257), null, undefined, 123, {},
];
for (const p of badPaths) {
  assert.equal(validateWorkspaceExportPath(p).ok, false, `path ${String(p)} must fail`);
}

// Malformed daemon error payloads (including null/undefined/primitives) must fail closed and never yield "[object Object]"
const payloads = [
  null,
  undefined,
  'raw-string',
  42,
  [],
  { error: {} },
  { error: { code: 'ERR' } },
  { error: { message: 'boom' } },
  { error: { code: 'E', message: 'msg' } },
  { ok: false, error: { code: 123, message: null } },
  { ok: false, error: 42 },
  { ok: false, error: '' },
  { error: ['a', 'b'] },
];
for (const payload of payloads) {
  const msg = extractDaemonError(payload);
  assert.equal(typeof msg, 'string');
  assert.ok(msg.length > 0);
  assert.ok(!msg.includes('[object Object]'), `got [object Object] for ${JSON.stringify(payload)}`);
}

// Oversized / invalid preset params fail closed
for (const size of [-1, 0, 16, 63, 65, 127, 129, 256, 4096, Infinity]) {
  assert.equal(buildExportRequest({ presetId: 'owo_engine_clut', size }).ok, false);
}
for (const clutBits of [-1, 0, 1, 3, 5, 7, 9, 16, 256]) {
  assert.equal(buildExportRequest({ presetId: 'owo_engine_clut', clutBits }).ok, false);
}

console.log(JSON.stringify({ ok: true, tier: 4, badPaths: badPaths.length, payloads: payloads.length }));
"""
    js_proc = _run_node(js_fuzz, repo_root)
    if js_proc.returncode != 0:
        errors.append({
            "file": "ui/export.js",
            "rule": "tier4_fuzz_js",
            "detail": (js_proc.stderr or js_proc.stdout).strip()[-400:],
        })

    return {
        "tier": 4,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "errors": errors,
        "js_stdout": js_proc.stdout.strip(),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="PIX-38 4-Tier Verification Suite")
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
    print(json.dumps({"suite": "verify-pix-38", "ok": all_ok, "results": results}, indent=2))
    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())
