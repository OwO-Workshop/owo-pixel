#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-02 (owo-pixel-core):
- Tier 1 (Unit, < 1 s): Indexed4/Indexed8/Rgba32 buffers, integer blend math, sparse & linked cels, fail-closed bounds.
- Tier 2 (Integration, 1-5 s): Composite stack rendering vs reference RGBA across nested groups, wrap_x/wrap_y, and tags.
- Tier 3 (Sim, 2-10 s): Native == wasm32-unknown-unknown BLAKE3 hash parity across owo-pixel-core (compositor, command bus, toolset, timeline) and owo-pixel-procgen.
- Tier 4 (Agent Fuzzing): 105k+ deterministic ops across layer/frame insert, reorder, link, and delete sequences with zero panics.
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


WASM_PARITY_GROUPS: tuple[tuple[str, tuple[tuple[str, str, str], ...]], ...] = (
    (
        "owo-pixel-core",
        (
            ("tier3_sim", "NATIVE_PARITY_BLAKE3", "parity_hash_word"),
            ("tier3_pix03_sim", "NATIVE_PIX03_REPLAY_BLAKE3", "pix03_replay_hash_word"),
            ("tier3_pix05_sim", "NATIVE_PIX05_TOOLSET_BLAKE3", "pix05_toolset_hash_word"),
            ("tier3_pix07_sim", "NATIVE_PIX07_TIMELINE_BLAKE3", "pix07_timeline_hash_word"),
        ),
    ),
    (
        "owo-pixel-procgen",
        (
            ("tier3_sim", "NATIVE_PARITY_BLAKE3", "parity_hash_word"),
        ),
    ),
)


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
        ["cargo", "test", "--locked", "-p", "owo-pixel-core", "--lib", "--test", "tier1_unit"],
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
        ["cargo", "test", "--locked", "-p", "owo-pixel-core", "--test", "tier2_integration"],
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


def _read_wasm_hashes(
    repo_root: Path, wasm_path: Path, export_names: list[str]
) -> tuple[int, str, dict[str, str | None]]:
    js = (
        "const fs=require('fs');"
        "const exportsList=JSON.parse(process.argv[2]);"
        "WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({instance})=>{"
        "const out={};"
        "for(const name of exportsList){"
        "const b=Buffer.alloc(32);"
        "for(let i=0;i<8;i++) b.writeUInt32LE(instance.exports[name](i)>>>0,i*4);"
        "out[name]=b.toString('hex');"
        "}"
        "console.log(JSON.stringify(out));"
        "});"
    )
    try:
        node = _run(["node", "-e", js, str(wasm_path), json.dumps(export_names)], repo_root)
    except FileNotFoundError:
        return 127, "node not found on PATH", {}
    if node.returncode != 0:
        return node.returncode, node.stderr.strip(), {}
    try:
        parsed = json.loads(node.stdout.strip())
    except json.JSONDecodeError as err:
        return 1, f"invalid wasm hash JSON: {err}", {}
    hashes = {
        name: val if isinstance(val, str) and re.fullmatch(r"[0-9a-f]{64}", val) else None
        for name, val in parsed.items()
    }
    return 0, node.stderr.strip(), hashes


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(repo_root / "target")))
    wasm_path = (
        target_dir
        / "wasm32-unknown-unknown"
        / "debug"
        / "examples"
        / "wasm_parity.wasm"
    )
    checks: list[dict[str, Any]] = []

    for pkg, suites in WASM_PARITY_GROUPS:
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
                pkg,
            ],
            repo_root,
        )
        export_names = [export_fn for _, _, export_fn in suites]
        if wasm_build.returncode != 0:
            node_rc, node_stderr, wasm_hashes = (-1, "", {})
        elif not wasm_path.is_file():
            node_rc, node_stderr, wasm_hashes = (-1, f"missing wasm artifact: {wasm_path}", {})
        else:
            node_rc, node_stderr, wasm_hashes = _read_wasm_hashes(repo_root, wasm_path, export_names)

        for test_name, hash_label, export_fn in suites:
            native = _run(
                [
                    "cargo",
                    "test",
                    "--locked",
                    "-p",
                    pkg,
                    "--features",
                    "sim",
                    "--test",
                    test_name,
                    "--",
                    "--nocapture",
                ],
                repo_root,
            )
            m = re.search(rf"{re.escape(hash_label)}=([0-9a-f]{{64}})", native.stdout)
            native_hash = m.group(1) if m else None
            wasm_hash = wasm_hashes.get(export_fn)
            pair_ok = (
                native.returncode == 0
                and wasm_build.returncode == 0
                and node_rc == 0
                and native_hash is not None
                and native_hash == wasm_hash
            )
            check: dict[str, Any] = {
                "pkg": pkg,
                "test": test_name,
                "ok": pair_ok,
                "native_blake3": native_hash,
                "wasm32_blake3": wasm_hash,
                "parity_match": native_hash is not None and native_hash == wasm_hash,
                "native_rc": native.returncode,
                "wasm_build_rc": wasm_build.returncode,
                "node_rc": node_rc,
                "node_stderr": node_stderr,
            }
            if wasm_build.returncode != 0:
                check["wasm_build_stderr_tail"] = wasm_build.stderr.strip().splitlines()[-5:]
            if native.returncode != 0:
                check["native_stderr_tail"] = native.stderr.strip().splitlines()[-5:]
            checks.append(check)

    primary = checks[0]
    ok = all(c["ok"] for c in checks)
    return {
        "tier": 3,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "native_blake3": primary["native_blake3"],
        "wasm32_blake3": primary["wasm32_blake3"],
        "parity_match": ok,
        "checks": checks,
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    proc = _run(
        ["cargo", "test", "--locked", "--release", "-p", "owo-pixel-core", "--test", "tier4_fuzz"],
        repo_root,
    )
    return {
        "tier": 4,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "ops": 105_000,
        "rc": proc.returncode,
        "stdout_tail": proc.stdout.strip().splitlines()[-10:],
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="PIX-02 4-Tier Verification Suite")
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
