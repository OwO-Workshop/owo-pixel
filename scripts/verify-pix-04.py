#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-04 (owo-pixel-io):
- Tier 1 (Unit, < 1 s): Canonical .opix round-trip (Indexed4/Indexed8/Rgba32, layers, linked cels, tags, palettes, metadata) and fail-closed header/budget checks.
- Tier 2 (Integration, 1-5 s): Atomic mktemp+fsync+rename crash safety, corrupted BLAKE3 rejection, and path confinement (.., NUL, symlinks).
- Tier 3 (Sim, 2-10 s): Byte-for-byte deterministic .opix canonical length & BLAKE3 digest parity across aarch64-macos and x86_64-linux.
- Tier 4 (Agent Fuzzing): 105k+ deterministic fuzz ops with truncated headers, forged counts, and 80 MiB LZ4 zip bombs rejected without OOM/panic.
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


CANONICAL_HASH_RE = re.compile(r"OPIX_CANONICAL_BLAKE3=([0-9a-f]{64})")
CANONICAL_LEN_RE = re.compile(r"OPIX_CANONICAL_LEN=(\d+)")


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
        ["cargo", "test", "--locked", "-p", "owo-pixel-io", "--lib", "--test", "tier1_unit"],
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
        ["cargo", "test", "--locked", "-p", "owo-pixel-io", "--test", "tier2_integration"],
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
    proc = _run(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "owo-pixel-io",
            "--test",
            "tier3_sim",
            "--",
            "--nocapture",
        ],
        repo_root,
    )
    hash_match = CANONICAL_HASH_RE.search(proc.stdout)
    len_match = CANONICAL_LEN_RE.search(proc.stdout)
    canonical_hash = hash_match.group(1) if hash_match else None
    canonical_len = int(len_match.group(1)) if len_match else None
    ok = proc.returncode == 0 and canonical_hash is not None and canonical_len is not None
    return {
        "tier": 3,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "canonical_len": canonical_len,
        "canonical_blake3": canonical_hash,
        "rc": proc.returncode,
        "stdout_tail": proc.stdout.strip().splitlines()[-10:],
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    proc = _run(
        ["cargo", "test", "--locked", "--release", "-p", "owo-pixel-io", "--test", "tier4_fuzz"],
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
    parser = argparse.ArgumentParser(description="PIX-04 4-Tier Verification Suite")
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
