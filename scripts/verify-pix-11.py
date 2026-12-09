#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-11 (CLI/MCP 1:1 parity & Pillar 5 Micro-Approval Cards):
- Tier 1 (Unit, < 1 s): CLI arg parser and MCP JSON schema 1:1 parity table verification,
  fail-closed services.pixel policy evaluation, and Pillar 5 Micro-Approval Card lifecycle.
- Tier 2 (Integration, 1-5 s): Every Read-Only, Workspace Write, and prompt-user Micro-Approval
  gate tested end-to-end against live owo-pixeld over 0600 AF_UNIX control.sock.
- Tier 3 (Sim, 2-10 s): Headless scripted CLI and MCP workflows produce bit-identical output
  artifact blake3 hashes.
- Tier 4 (Agent Fuzzing): 10k+ malformed MCP payloads, unauthorized external paths, symlink
  escapes, and approval-bypass attempts rejected fail-closed.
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

CLI_HASH_RE = re.compile(r"CLI_ARTIFACT_BLAKE3=([0-9a-f]{64})")
MCP_HASH_RE = re.compile(r"MCP_ARTIFACT_BLAKE3=([0-9a-f]{64})")
FUZZ_OPS_RE = re.compile(r"FUZZ_OPS=(\d+)")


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
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "owo-pixeld",
            "--test",
            "tier1_unit_cli_mcp",
        ],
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
            "owo-pixeld",
            "--test",
            "tier2_integration_cli_mcp",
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
    proc = _run(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "owo-pixeld",
            "--test",
            "tier3_sim_cli_mcp",
            "--",
            "--nocapture",
        ],
        repo_root,
    )
    cli_m = CLI_HASH_RE.search(proc.stdout)
    mcp_m = MCP_HASH_RE.search(proc.stdout)
    cli_hash = cli_m.group(1) if cli_m else None
    mcp_hash = mcp_m.group(1) if mcp_m else None
    hashes_match = cli_hash is not None and cli_hash == mcp_hash
    return {
        "tier": 3,
        "ok": proc.returncode == 0 and hashes_match,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "cli_artifact_blake3": cli_hash,
        "mcp_artifact_blake3": mcp_hash,
        "hashes_match": hashes_match,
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
            "owo-pixeld",
            "--test",
            "tier4_fuzz_cli_mcp",
            "--",
            "--nocapture",
        ],
        repo_root,
    )
    match = FUZZ_OPS_RE.search(proc.stdout)
    ops = int(match.group(1)) if match else 0
    return {
        "tier": 4,
        "ok": proc.returncode == 0 and ops >= 10_000,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "ops": ops,
        "rc": proc.returncode,
        "stdout_tail": proc.stdout.strip().splitlines()[-10:],
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="PIX-11 4-Tier Verification Suite")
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
