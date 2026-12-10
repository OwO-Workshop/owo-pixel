#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for #43:
Migrate owo-pixeld to canonical owo-ctl SemVer 2.0.0 and advertise/negotiate
across hello, register, health.get, abilities.get, and share/owo/components/pixel.json.

Supports:
  --tier 1|2|3|4|all      Run 4-tier verification and emit JSON transcript.
  --probe-bad-hello CASE  Send an invalid/incompatible hello to a live ephemeral
                          owo-pixeld and exit non-zero on server rejection
                          (for proof.py --expect-fail negative security proofs).
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parent.parent


def _run(cmd: list[str], cwd: Path = REPO_ROOT) -> dict[str, Any]:
    started = time.monotonic()
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )
    return {
        "cmd": " ".join(cmd),
        "returncode": proc.returncode,
        "duration_ms": int((time.monotonic() - started) * 1000),
        "stdout_tail": proc.stdout.strip().splitlines()[-8:],
        "stderr_tail": proc.stderr.strip().splitlines()[-8:],
    }


def _check_manifest() -> dict[str, Any]:
    manifest_path = REPO_ROOT / "share" / "owo" / "components" / "pixel.json"
    data = json.loads(manifest_path.read_text(encoding="utf-8"))
    expected = {
        "protocol_version": "2.0.0",
        "min_protocol_version": "2.0.0",
        "csp_opt_in": [],
        "supports_mux_metal_stage": False,
    }
    mismatches = {
        k: {"expected": v, "actual": data.get(k)}
        for k, v in expected.items()
        if data.get(k) != v
    }
    return {
        "name": "pixel_manifest_semver_2_0_0",
        "ok": not mismatches,
        "mismatches": mismatches,
    }


def _check_cargo_wiring() -> dict[str, Any]:
    root_toml = (REPO_ROOT / "Cargo.toml").read_text(encoding="utf-8")
    daemon_toml = (REPO_ROOT / "crates" / "owo-pixeld" / "Cargo.toml").read_text(encoding="utf-8")
    no_exclude = ".owo-spec/crates/owo-ctl" not in root_toml
    has_dep = 'owo-ctl = { version = "2.0.0", path = "../../.owo-spec/crates/owo-ctl" }' in daemon_toml
    return {
        "name": "cargo_canonical_owo_ctl_wiring",
        "ok": no_exclude and has_dep,
        "no_workspace_exclude": no_exclude,
        "has_owo_ctl_v2_dep": has_dep,
    }


def _probe_bad_hello(case: str) -> int:
    """Spawn ephemeral owo-pixeld, send a bad/incompatible hello frame, and exit 1 on rejection."""
    bin_path = REPO_ROOT / "target" / "debug" / "owo-pixeld"
    if not bin_path.exists():
        build = subprocess.run(
            ["cargo", "build", "-p", "owo-pixeld", "--bin", "owo-pixeld"],
            cwd=str(REPO_ROOT),
            check=False,
        )
        if build.returncode != 0:
            print("failed to build owo-pixeld", file=sys.stderr)
            return 2

    tmp_base = Path("/Volumes/Tabletop/.tmp")
    base_dir = tmp_base if tmp_base.is_dir() else Path(tempfile.gettempdir())
    work = Path(tempfile.mkdtemp(prefix="px43-probe-", dir=str(base_dir)))
    state_dir = work / "st"
    sock_path = state_dir / "control.sock"
    proc = subprocess.Popen(
        [
            str(bin_path),
            "--standalone",
            "--state-dir",
            str(state_dir),
            "--socket",
            str(sock_path),
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    try:
        deadline = time.monotonic() + 3.0
        while not sock_path.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        if not sock_path.exists():
            print("control.sock did not appear", file=sys.stderr)
            return 2

        params: dict[str, Any] = {
            "protocol": "owo-ctl",
            "role": "client",
            "client": {
                "service_id": "pixel",
                "version": "0.1.0",
                "pid": os.getpid(),
                "instance_id": f"probe-{case}",
            },
            "max_frame_bytes": 262144,
            "capabilities": ["commands"],
        }
        if case == "major-mismatch-3":
            params["protocol_version"] = "3.0.0"
            params["min_protocol_version"] = "3.0.0"
        elif case == "legacy-v1":
            params["protocol_version"] = 1
            params["min_version"] = 1
        elif case == "malformed-semver":
            params["protocol_version"] = "02.0.0"
            params["min_protocol_version"] = "2.0.0"
        else:
            print(f"unknown probe case: {case}", file=sys.stderr)
            return 2

        payload = json.dumps({"type": "req", "id": 1, "method": "hello", "params": params}).encode("utf-8")
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(2.0)
            s.connect(str(sock_path))
            s.sendall(struct.pack(">I", len(payload)) + payload)
            hdr = s.recv(4)
            if len(hdr) != 4:
                print("server closed without response frame", file=sys.stderr)
                return 1
            resp_len = struct.unpack(">I", hdr)[0]
            body = b""
            while len(body) < resp_len:
                chunk = s.recv(resp_len - len(body))
                if not chunk:
                    break
                body += chunk
            resp = json.loads(body.decode("utf-8"))
            print(json.dumps({"case": case, "response": resp}))
            if resp.get("ok") is False:
                return 1
            return 0
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=2.0)
        except subprocess.TimeoutExpired:
            proc.kill()
        shutil.rmtree(work, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="4-Tier verification for #43 (owo-ctl SemVer 2.0.0)")
    parser.add_argument("--tier", choices=["1", "2", "3", "4", "all"], default="all")
    parser.add_argument(
        "--probe-bad-hello",
        choices=["major-mismatch-3", "legacy-v1", "malformed-semver"],
        default=None,
    )
    args = parser.parse_args()

    if args.probe_bad_hello is not None:
        return _probe_bad_hello(args.probe_bad_hello)

    tiers: dict[str, Any] = {}
    all_ok = True

    if args.tier in ("1", "all"):
        t1_cargo = _run(
            ["cargo", "test", "-p", "owo-pixeld", "--test", "tier1_2_3_4_pix43_ctl_v2", "tier1_"]
        )
        t1_unit = _run(["cargo", "test", "-p", "owo-pixeld", "--test", "tier1_unit_daemon"])
        t1_manifest = _check_manifest()
        t1_wiring = _check_cargo_wiring()
        ok = (
            t1_cargo["returncode"] == 0
            and t1_unit["returncode"] == 0
            and t1_manifest["ok"]
            and t1_wiring["ok"]
        )
        tiers["tier1"] = {
            "ok": ok,
            "checks": [t1_manifest, t1_wiring, t1_cargo, t1_unit],
        }
        all_ok = all_ok and ok

    if args.tier in ("2", "all"):
        t2_pix43 = _run(
            ["cargo", "test", "-p", "owo-pixeld", "--test", "tier1_2_3_4_pix43_ctl_v2", "tier2_"]
        )
        t2_daemon = _run(["cargo", "test", "-p", "owo-pixeld", "--test", "tier2_integration_daemon"])
        ok = t2_pix43["returncode"] == 0 and t2_daemon["returncode"] == 0
        tiers["tier2"] = {"ok": ok, "checks": [t2_pix43, t2_daemon]}
        all_ok = all_ok and ok

    if args.tier in ("3", "all"):
        t3_sim = _run(
            ["cargo", "test", "-p", "owo-pixeld", "--test", "tier1_2_3_4_pix43_ctl_v2", "tier3_"]
        )
        ok = t3_sim["returncode"] == 0
        tiers["tier3"] = {"ok": ok, "checks": [t3_sim]}
        all_ok = all_ok and ok

    if args.tier in ("4", "all"):
        t4_pix43 = _run(
            ["cargo", "test", "-p", "owo-pixeld", "--test", "tier1_2_3_4_pix43_ctl_v2", "tier4_"]
        )
        t4_daemon = _run(["cargo", "test", "-p", "owo-pixeld", "--test", "tier4_fuzz_daemon"])
        ok = t4_pix43["returncode"] == 0 and t4_daemon["returncode"] == 0
        tiers["tier4"] = {"ok": ok, "checks": [t4_pix43, t4_daemon]}
        all_ok = all_ok and ok

    report = {
        "ticket": 43,
        "protocol_version": "2.0.0",
        "ok": all_ok,
        "tiers": tiers,
    }
    print(json.dumps(report, indent=2))
    return 0 if all_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
