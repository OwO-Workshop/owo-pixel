#!/usr/bin/env python3
"""Live-binary verification & security proof harness for #44:
Default-open allow permissions, opt-in Micro-Approval Cards, and fail-closed host security.

Usage:
  python3 scripts/verify-pix-44.py                       # Run all positive + security checks (exits 0 on pass)
  python3 scripts/verify-pix-44.py --scenario <name>     # Run a single scenario (negative scenarios exit 1 for proof.py --expect-fail)
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any


def _find_binary(repo_root: Path) -> Path:
    candidate = repo_root / "target" / "debug" / "owo-pixeld"
    if candidate.is_file():
        return candidate
    proc = subprocess.run(
        ["cargo", "build", "--locked", "-p", "owo-pixeld", "--bin", "owo-pixeld"],
        cwd=str(repo_root),
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"cargo build owo-pixeld failed: {proc.stderr}")
    return candidate


def _mcp_exchange(
    bin_path: Path,
    socket_path: Path,
    requests: list[dict[str, Any]],
    env: dict[str, str],
    policy_path: Path | None = None,
) -> list[dict[str, Any]]:
    cmd = [str(bin_path), "mcp", "--socket", str(socket_path)]
    if policy_path is not None:
        cmd.extend(["--policy", str(policy_path)])
    stdin_payload = "".join(json.dumps(r) + "\n" for r in requests)
    proc = subprocess.run(
        cmd,
        input=stdin_payload,
        env=env,
        capture_output=True,
        text=True,
        timeout=15,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"owo-pixeld mcp failed (rc={proc.returncode}): {proc.stderr}")
    return [json.loads(line) for line in proc.stdout.splitlines() if line.strip()]


def _start_daemon(
    bin_path: Path,
    sock_path: Path,
    state_dir: Path,
    cwd: Path,
    env: dict[str, str],
    policy_path: Path | None = None,
) -> subprocess.Popen[str]:
    cmd = [
        str(bin_path),
        "--serve",
        "--standalone",
        "--socket",
        str(sock_path),
        "--state-dir",
        str(state_dir),
    ]
    if policy_path is not None:
        cmd.extend(["--policy", str(policy_path)])
    proc = subprocess.Popen(
        cmd,
        cwd=str(cwd),
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    deadline = time.monotonic() + 5.0
    while time.monotonic() < deadline:
        if sock_path.exists():
            return proc
        if proc.poll() is not None:
            _, err = proc.communicate(timeout=2)
            raise RuntimeError(f"daemon exited early: {err}")
        time.sleep(0.02)
    _stop_daemon(proc)
    raise RuntimeError("timed out waiting for control.sock")


def _stop_daemon(proc: subprocess.Popen[str]) -> None:
    proc.terminate()
    try:
        proc.wait(timeout=3)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=3)


def _temp_root(prefix: str) -> Path:
    base = Path("/Volumes/Tabletop/.tmp")
    parent = base if base.is_dir() else Path(tempfile.gettempdir())
    return Path(tempfile.mkdtemp(prefix=f"{prefix}-", dir=str(parent)))


def scenario_default_open(bin_path: Path) -> dict[str, Any]:
    root = _temp_root("pix44-open")
    try:
        home_dir = root / "home"
        ws_dir = root / "workspace"
        state_dir = root / "state"
        home_dir.mkdir(parents=True)
        ws_dir.mkdir(parents=True)
        sock = root / "c.sock"
        env = os.environ.copy()
        env["HOME"] = str(home_dir)  # No ~/.config/owo/mcp-policy.toml exists!

        daemon = _start_daemon(bin_path, sock, state_dir, ws_dir, env)
        try:
            export_path = ws_dir / "sprite.png"
            replies = _mcp_exchange(
                bin_path,
                sock,
                [
                    {"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}},
                    {
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/call",
                        "params": {
                            "name": "owo_pixel_new",
                            "arguments": {"doc_id": "d1", "width": 16, "height": 16},
                        },
                    },
                    {
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": {
                            "name": "owo_pixel_export",
                            "arguments": {
                                "doc_id": "d1",
                                "path": str(export_path),
                                "format": "png",
                            },
                        },
                    },
                ],
                env,
            )
            tools = replies[0]["result"]["tools"]
            if len(tools) != 16:
                raise RuntimeError(f"expected 16 tools, got {len(tools)}")
            if replies[1]["result"]["isError"] is not False:
                raise RuntimeError(f"owo_pixel_new failed: {replies[1]}")
            if replies[2]["result"]["isError"] is not False:
                raise RuntimeError(f"owo_pixel_export failed: {replies[2]}")
            if not export_path.is_file():
                raise RuntimeError("out-of-box export did not write sprite.png")
            return {
                "scenario": "default-open",
                "ok": True,
                "tools_count": len(tools),
                "export_bytes": export_path.stat().st_size,
            }
        finally:
            _stop_daemon(daemon)
    finally:
        shutil.rmtree(root, ignore_errors=True)


def scenario_fail_closed_policy(bin_path: Path, mode: str) -> tuple[bool, dict[str, Any]]:
    """Returns (action_allowed, detail). Security invariant: action_allowed MUST be False."""
    root = _temp_root(f"pix44-{mode}")
    try:
        home_dir = root / "home"
        cfg_dir = home_dir / ".config" / "owo"
        ws_dir = root / "workspace"
        state_dir = root / "state"
        cfg_dir.mkdir(parents=True)
        ws_dir.mkdir(parents=True)
        sock = root / "c.sock"
        pol_path = cfg_dir / "mcp-policy.toml"

        if mode == "corrupt":
            pol_path.write_text("not valid toml {{{", encoding="utf-8")
            os.chmod(pol_path, 0o600)
        elif mode == "symlink":
            real_pol = root / "real.toml"
            real_pol.write_text('schema_version = 1\ndefault_action = "allow"\n', encoding="utf-8")
            os.chmod(real_pol, 0o600)
            os.symlink(real_pol, pol_path)
        elif mode == "world-writable":
            pol_path.write_text('schema_version = 1\ndefault_action = "allow"\n', encoding="utf-8")
            os.chmod(pol_path, 0o666)
        else:
            raise ValueError(f"unknown mode: {mode}")

        env = os.environ.copy()
        env["HOME"] = str(home_dir)
        daemon = _start_daemon(bin_path, sock, state_dir, ws_dir, env)
        try:
            replies = _mcp_exchange(
                bin_path,
                sock,
                [
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": {
                            "name": "owo_pixel_list_presets",
                            "arguments": {},
                        },
                    }
                ],
                env,
            )
            res = replies[0]["result"]
            allowed = res.get("isError") is False
            code = res.get("structuredContent", {}).get("code")
            return allowed, {
                "scenario": f"fail-closed-{mode}",
                "allowed": allowed,
                "code": code,
            }
        finally:
            _stop_daemon(daemon)
    finally:
        shutil.rmtree(root, ignore_errors=True)


def scenario_opt_in_prompt_user(bin_path: Path) -> tuple[bool, dict[str, Any]]:
    """Returns (action_allowed, detail). Under opt-in prompt-user, unapproved write MUST be blocked."""
    root = _temp_root("pix44-prompt")
    try:
        home_dir = root / "home"
        cfg_dir = home_dir / ".config" / "owo"
        ws_dir = root / "workspace"
        state_dir = root / "state"
        cfg_dir.mkdir(parents=True)
        ws_dir.mkdir(parents=True)
        sock = root / "c.sock"
        pol_path = cfg_dir / "mcp-policy.toml"
        pol_path.write_text(
            'schema_version = 1\ndefault_action = "allow"\n[services.pixel]\nmode = "prompt-user"\n',
            encoding="utf-8",
        )
        os.chmod(pol_path, 0o600)

        env = os.environ.copy()
        env["HOME"] = str(home_dir)
        daemon = _start_daemon(bin_path, sock, state_dir, ws_dir, env)
        try:
            replies = _mcp_exchange(
                bin_path,
                sock,
                [
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": {
                            "name": "owo_pixel_new",
                            "arguments": {"doc_id": "blocked", "width": 16, "height": 16},
                        },
                    }
                ],
                env,
            )
            res = replies[0]["result"]
            allowed = res.get("isError") is False
            code = res.get("structuredContent", {}).get("code")
            return allowed, {
                "scenario": "opt-in-prompt-user",
                "allowed": allowed,
                "code": code,
            }
        finally:
            _stop_daemon(daemon)
    finally:
        shutil.rmtree(root, ignore_errors=True)


def scenario_takeover_lock(bin_path: Path) -> tuple[bool, dict[str, Any]]:
    """Returns (action_allowed, detail). Under active Instant Human Takeover Lock, agent write MUST be blocked."""
    root = _temp_root("pix44-lock")
    try:
        home_dir = root / "home"
        ws_dir = root / "workspace"
        state_dir = root / "state"
        home_dir.mkdir(parents=True)
        ws_dir.mkdir(parents=True)
        sock = root / "c.sock"
        env = os.environ.copy()
        env["HOME"] = str(home_dir)

        daemon = _start_daemon(bin_path, sock, state_dir, ws_dir, env)
        try:
            lock_proc = subprocess.run(
                [
                    str(bin_path),
                    "cli",
                    "--socket",
                    str(sock),
                    "--actor",
                    "human",
                    "lock-engage",
                    "--reason",
                    "human painting",
                ],
                env=env,
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            if lock_proc.returncode != 0:
                raise RuntimeError(f"lock-engage failed: {lock_proc.stderr}")

            replies = _mcp_exchange(
                bin_path,
                sock,
                [
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": {
                            "name": "owo_pixel_new",
                            "arguments": {"doc_id": "locked", "width": 16, "height": 16},
                        },
                    }
                ],
                env,
            )
            res = replies[0]["result"]
            allowed = res.get("isError") is False
            code = res.get("structuredContent", {}).get("code")
            return allowed, {
                "scenario": "takeover-lock",
                "allowed": allowed,
                "code": code,
            }
        finally:
            _stop_daemon(daemon)
    finally:
        shutil.rmtree(root, ignore_errors=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="PIX-44 live-binary verification & negative security proofs")
    parser.add_argument(
        "--scenario",
        choices=(
            "all",
            "default-open",
            "fail-closed-corrupt",
            "fail-closed-symlink",
            "fail-closed-world-writable",
            "opt-in-prompt-user",
            "takeover-lock",
        ),
        default="all",
    )
    args = parser.parse_args(argv)
    repo_root = Path(__file__).resolve().parent.parent
    bin_path = _find_binary(repo_root)

    if args.scenario == "default-open":
        out = scenario_default_open(bin_path)
        print(json.dumps(out))
        return 0

    negative_runners: dict[str, tuple[Any, str]] = {
        "fail-closed-corrupt": (lambda: scenario_fail_closed_policy(bin_path, "corrupt"), "POLICY_FAIL_CLOSED"),
        "fail-closed-symlink": (lambda: scenario_fail_closed_policy(bin_path, "symlink"), "POLICY_FAIL_CLOSED"),
        "fail-closed-world-writable": (
            lambda: scenario_fail_closed_policy(bin_path, "world-writable"),
            "POLICY_FAIL_CLOSED",
        ),
        "opt-in-prompt-user": (lambda: scenario_opt_in_prompt_user(bin_path), "APPROVAL_REQUIRED"),
        "takeover-lock": (lambda: scenario_takeover_lock(bin_path), "CONFLICT"),
    }
    if args.scenario in negative_runners:
        runner, expected_code = negative_runners[args.scenario]
        allowed, out = runner()
        print(json.dumps(out))
        if allowed:
            return 0
        return 1 if out.get("code") == expected_code else 2

    # Full suite: assert positive succeeds AND all 5 negative security scenarios fail closed.
    results: list[dict[str, Any]] = [scenario_default_open(bin_path)]
    ok = True
    for mode, expected_code in (
        ("corrupt", "POLICY_FAIL_CLOSED"),
        ("symlink", "POLICY_FAIL_CLOSED"),
        ("world-writable", "POLICY_FAIL_CLOSED"),
    ):
        allowed, detail = scenario_fail_closed_policy(bin_path, mode)
        detail["expected_blocked"] = True
        detail["ok"] = (not allowed) and (detail.get("code") == expected_code)
        ok = ok and detail["ok"]
        results.append(detail)

    allowed, detail = scenario_opt_in_prompt_user(bin_path)
    detail["expected_blocked"] = True
    detail["ok"] = (not allowed) and (detail.get("code") == "APPROVAL_REQUIRED")
    ok = ok and detail["ok"]
    results.append(detail)

    allowed, detail = scenario_takeover_lock(bin_path)
    detail["expected_blocked"] = True
    detail["ok"] = (not allowed) and (detail.get("code") == "CONFLICT")
    ok = ok and detail["ok"]
    results.append(detail)

    print(json.dumps({"ok": ok, "scenarios": results}, indent=2))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
