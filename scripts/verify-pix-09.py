#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-09 (owo-pixel-io .aseprite codec):
- Tier 1 (Unit, < 1 s): Chunk parser/serializer unit tests for 0x2004, 0x2005 (raw/zlib/linked), 0x2018, 0x2019, graceful post-MVP warnings, and pre-allocation/cycle bounds.
- Tier 2 (Integration, 1-5 s): Round-trip .aseprite -> .opix -> .aseprite preserving layers, linked cels, tags, and CLUT palette; confined atomic disk persistence and traversal/symlink rejection.
- Tier 3 (Sim, 2-10 s): Cross-target deterministic .aseprite export blake3 hashes across RGBA32, Indexed8, and Indexed4 fixtures.
- Tier 4 (Agent Fuzzing): 100k+ deterministic corpus fuzzing ops with corrupted zlib streams, invalid chunk sizes, and cyclic linked cel refs (strictly rejected).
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


DIGEST_KEYS = (
    "ASEPRITE_RGBA_BLAKE3",
    "ASEPRITE_INDEXED8_BLAKE3",
    "ASEPRITE_INDEXED4_BLAKE3",
)
DIGEST_RES = {k: re.compile(rf"{k}=([0-9a-f]{{64}})") for k in DIGEST_KEYS}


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
        ["cargo", "test", "--locked", "-p", "owo-pixel-io", "--lib", "--test", "tier1_unit_aseprite"],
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
        ["cargo", "test", "--locked", "-p", "owo-pixel-io", "--test", "tier2_integration_aseprite"],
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
            "tier3_sim_aseprite",
            "--",
            "--nocapture",
        ],
        repo_root,
    )
    digests: dict[str, str | None] = {}
    for key, regex in DIGEST_RES.items():
        match = regex.search(proc.stdout)
        digests[key] = match.group(1) if match else None
    ok = proc.returncode == 0 and all(v is not None for v in digests.values())
    return {
        "tier": 3,
        "ok": ok,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "digests": digests,
        "rc": proc.returncode,
        "stdout_tail": proc.stdout.strip().splitlines()[-10:],
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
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
            "owo-pixel-io",
            "--test",
            "tier4_fuzz_aseprite",
        ],
        repo_root,
    )
    return {
        "tier": 4,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "ops": 100_000,
        "rc": proc.returncode,
        "stdout_tail": proc.stdout.strip().splitlines()[-10:],
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="PIX-09 4-Tier Verification Suite")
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
