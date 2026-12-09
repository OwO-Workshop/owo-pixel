#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-05 (owo-pixel-core drawing & selection toolset):
- Tier 1 (Unit, < 1 s): Golden pixel-grid assertions for L-corner removal, primitives,
  flood fill, Bayer patterns/ramps, mirror symmetry, 1-bit selections, lossless transforms,
  and palette swap/remap/quantize.
- Tier 2 (Integration, 1-5 s): Tile-wrap strokes, primitives, and fills crossing canvas
  boundaries wrap seamlessly with zero seam artifacts + CommandBus atomic batch undo/replay.
- Tier 3 (Sim, 2-10 s): Scripted tool-chain replay yields bit-identical BLAKE3 canvas hashes
  on native and wasm32-unknown-unknown.
- Tier 4 (Agent Fuzzing): 21k+ randomized out-of-bounds coordinates, zero-area marquees,
  degenerate lassos, and extreme cyclic tile-offsets never panic and preserve invariants.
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


NATIVE_HASH_RE = re.compile(r"NATIVE_PIX05_TOOLSET_BLAKE3=([0-9a-f]{64})")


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


def run_tier1_unit(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    proc = _run(
        ["cargo", "test", "--locked", "-p", "owo-pixel-core", "--test", "tier1_pix05_unit"],
        repo_root,
    )
    return {
        "tier": 1,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "rc": proc.returncode,
        "stdout_tail": proc.stdout.strip().splitlines()[-10:],
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    proc = _run(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "owo-pixel-core",
            "--test",
            "tier2_pix05_integration",
        ],
        repo_root,
    )
    return {
        "tier": 2,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "rc": proc.returncode,
        "stdout_tail": proc.stdout.strip().splitlines()[-10:],
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    native = _run(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "owo-pixel-core",
            "--features",
            "sim",
            "--test",
            "tier3_pix05_sim",
            "--",
            "--nocapture",
        ],
        repo_root,
    )
    native_match = NATIVE_HASH_RE.search(native.stdout)
    native_hash = native_match.group(1) if native_match else None

    wasm_build = _run(
        [
            "cargo",
            "build",
            "--locked",
            "--target",
            "wasm32-unknown-unknown",
            "--features",
            "sim",
            "--example",
            "wasm_parity",
            "-p",
            "owo-pixel-core",
        ],
        repo_root,
    )

    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(repo_root / "target")))
    wasm_path = (
        target_dir
        / "wasm32-unknown-unknown"
        / "debug"
        / "examples"
        / "wasm_parity.wasm"
    )
    wasm_hash = None
    node_rc = -1
    node_stderr = ""
    if wasm_build.returncode == 0 and wasm_path.is_file():
        js = (
            "const fs=require('fs');"
            "WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({instance})=>{"
            "const b=Buffer.alloc(32);"
            "for(let i=0;i<8;i++) b.writeUInt32LE(instance.exports.pix05_toolset_hash_word(i)>>>0,i*4);"
            "console.log(b.toString('hex'));"
            "});"
        )
        try:
            node = _run(["node", "-e", js, str(wasm_path)], repo_root)
            node_rc = node.returncode
            node_stderr = node.stderr.strip()
            if node.returncode == 0:
                candidate = node.stdout.strip()
                if re.fullmatch(r"[0-9a-f]{64}", candidate):
                    wasm_hash = candidate
        except FileNotFoundError:
            node_rc = 127
            node_stderr = "node not found on PATH"

    ok = (
        native.returncode == 0
        and wasm_build.returncode == 0
        and node_rc == 0
        and native_hash is not None
        and native_hash == wasm_hash
    )
    return {
        "tier": 3,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "native_blake3": native_hash,
        "wasm32_blake3": wasm_hash,
        "parity_match": native_hash is not None and native_hash == wasm_hash,
        "native_rc": native.returncode,
        "wasm_build_rc": wasm_build.returncode,
        "wasm_build_stderr_tail": wasm_build.stderr.strip().splitlines()[-5:],
        "node_rc": node_rc,
        "node_stderr": node_stderr,
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    proc = _run(
        [
            "cargo",
            "test",
            "--locked",
            "--release",
            "-p",
            "owo-pixel-core",
            "--test",
            "tier4_pix05_fuzz",
        ],
        repo_root,
    )
    return {
        "tier": 4,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "ops": 21_000,
        "rc": proc.returncode,
        "stdout_tail": proc.stdout.strip().splitlines()[-10:],
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="PIX-05 4-Tier Verification Suite")
    parser.add_argument(
        "--tier",
        choices=["1", "2", "3", "4", "all"],
        default="all",
        help="Verification tier to run",
    )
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

    print(json.dumps({"ok": overall_ok, "results": results}, indent=2))
    return 0 if overall_ok else 1


if __name__ == "__main__":
    sys.exit(main())
