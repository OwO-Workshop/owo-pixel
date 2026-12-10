#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for Issue #39:
- Tier 1 (Unit): Core palette cap, masked flip/rotate, OOB fast-exit, Procgen transparent index & 160x18 brick wrap, Daemon CLI --actor, config_write lock/roots, noise_generate dither/clut_bits.
- Tier 2 (Integration): Live owo-pixeld + MCP services.pixel.mode = "prompt-user" Micro-Approval Card flow & --config override.
- Tier 3 (Sim): Full workspace tests + wasm32-unknown-unknown build for owo-pixel-core & owo-pixel-procgen.
- Tier 4 (Agent Fuzzing): Live CLI/MCP fuzz replay of all owned security & edge-case scenarios against a real owo-pixeld binary.
- Negative Security Probes (--negative-security-check <case>): Exits nonzero when fail-closed boundary rejects the attack (for proof.py --expect-fail).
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


def _run(cmd: list[str], cwd: Path, input_text: str | None = None, timeout: int = 120) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=str(cwd),
        input=input_text,
        text=True,
        capture_output=True,
        timeout=timeout,
        check=False,
    )


def _bin_path(repo_root: Path) -> Path:
    return repo_root / "target" / "debug" / "owo-pixeld"


def _ensure_daemon_built(repo_root: Path) -> Path:
    res = _run(["cargo", "build", "-p", "owo-pixeld", "--bin", "owo-pixeld"], repo_root)
    if res.returncode != 0:
        raise RuntimeError(f"failed to build owo-pixeld:\n{res.stderr}")
    return _bin_path(repo_root)


def _mcp_exchange(bin_path: Path, sock: Path, policy: Path, reqs: list[dict[str, Any]], repo_root: Path) -> list[dict[str, Any]]:
    payload = "\n".join(json.dumps(r) for r in reqs) + "\n"
    res = _run(
        [str(bin_path), "mcp", "--socket", str(sock), "--policy", str(policy)],
        repo_root,
        input_text=payload,
        timeout=30,
    )
    if res.returncode != 0:
        raise RuntimeError(f"owo-pixeld mcp failed (rc={res.returncode}): {res.stderr}")
    return [json.loads(line) for line in res.stdout.splitlines() if line.strip()]


def _start_live_daemon(bin_path: Path, base: Path, cfg_path: Path) -> tuple[subprocess.Popen[str], Path]:
    state_dir = base / "s"
    sock = base / "c.sock"
    proc = subprocess.Popen(
        [
            str(bin_path),
            "--serve",
            "--standalone",
            "--config",
            str(cfg_path),
            "--state-dir",
            str(state_dir),
            "--socket",
            str(sock),
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    deadline = time.monotonic() + 5.0
    while time.monotonic() < deadline:
        if sock.exists():
            time.sleep(0.05)
            return proc, sock
        if proc.poll() is not None:
            raise RuntimeError(f"owo-pixeld exited early: {proc.stderr.read() if proc.stderr else ''}")
        time.sleep(0.02)
    proc.terminate()
    raise RuntimeError("timed out waiting for owo-pixeld control.sock")


def _write_0600(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8")
    os.chmod(path, 0o600)


def run_tier1(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    cmds = [
        ["cargo", "test", "-p", "owo-pixel-core", "--test", "tier1_unit"],
        ["cargo", "test", "-p", "owo-pixel-procgen", "--test", "tier1_unit"],
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier1_2_pix39_regressions",
            "cli_global_actor_accepted_on_all_four_read_only_subcommands",
        ],
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier1_2_pix39_regressions",
            "config_write_preserves_active_takeover_lock_and_clears_removed_allowed_roots",
        ],
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier1_2_pix39_regressions",
            "noise_generate_honors_dither_and_clut_bits_and_preset_list_scopes",
        ],
    ]
    for cmd in cmds:
        r = _run(cmd, repo_root)
        if r.returncode != 0:
            return {"tier": 1, "ok": False, "cmd": cmd, "stderr": r.stderr[-800:]}
    return {"tier": 1, "ok": True, "elapsed_s": round(time.monotonic() - t0, 3), "checks": len(cmds)}


def run_tier2(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    cmds = [
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier1_2_pix39_regressions",
            "mcp_prompt_user_stages_and_executes_workspace_write_with_approval_token",
        ],
        [
            "cargo",
            "test",
            "-p",
            "owo-pixeld",
            "--test",
            "tier1_2_pix39_regressions",
            "daemon_honors_config_path_override_in_config_write",
        ],
    ]
    for cmd in cmds:
        r = _run(cmd, repo_root)
        if r.returncode != 0:
            return {"tier": 2, "ok": False, "cmd": cmd, "stderr": r.stderr[-800:]}
    return {"tier": 2, "ok": True, "elapsed_s": round(time.monotonic() - t0, 3), "checks": len(cmds)}


def run_tier3(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    cmds = [
        ["cargo", "check", "-p", "owo-pixel-core", "-p", "owo-pixel-procgen", "--target", "wasm32-unknown-unknown"],
        ["cargo", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings"],
        ["cargo", "test", "--workspace"],
    ]
    for cmd in cmds:
        r = _run(cmd, repo_root, timeout=180)
        if r.returncode != 0:
            return {"tier": 3, "ok": False, "cmd": cmd, "stderr": r.stderr[-800:]}
    return {"tier": 3, "ok": True, "elapsed_s": round(time.monotonic() - t0, 3), "checks": len(cmds)}


def run_tier4(repo_root: Path) -> dict[str, Any]:
    """Live binary replay of all owned fuzz scenarios end-to-end."""
    t0 = time.monotonic()
    bin_path = _ensure_daemon_built(repo_root)
    base = Path(tempfile.mkdtemp(prefix="p39-t4-"))
    proc: subprocess.Popen[str] | None = None
    try:
        ws = base / "ws"
        ws.mkdir()
        cfg_path = base / "pixel.toml"
        _write_0600(
            cfg_path,
            f'schema_version = 1\nlocal_only = true\n[export]\nallowed_roots = ["{ws}"]\n',
        )
        policy_path = base / "mcp-policy.toml"
        _write_0600(
            policy_path,
            'schema_version = 1\ndefault_action = "off"\n[services.pixel]\nmode = "prompt-user"\n',
        )
        proc, sock = _start_live_daemon(bin_path, base, cfg_path)

        # 1. ReadOnly CLI with global --actor succeeds on list-presets.
        r = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "list-presets"], repo_root)
        assert r.returncode == 0, f"ReadOnly --actor failed: {r.stderr}"
        presets = json.loads(r.stdout)
        assert presets["preset_scopes"]["biomes"] == "procgen"

        # 2. MCP prompt-user stages approval card on owo_pixel_new, human confirms, replay succeeds.
        res1 = _mcp_exchange(
            bin_path,
            sock,
            policy_path,
            [{"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "owo_pixel_new", "arguments": {"doc_id": "f1", "width": 16, "height": 16, "color_mode": "indexed4"}}}],
            repo_root,
        )[0]
        assert res1["result"]["isError"] is True
        assert res1["result"]["structuredContent"]["code"] == "APPROVAL_REQUIRED"
        apr_id = res1["result"]["structuredContent"]["details"]["approval_id"]

        conf = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "approval-confirm", "--approval-id", apr_id], repo_root)
        assert conf.returncode == 0, conf.stderr
        tok = json.loads(conf.stdout)["approval_token"]

        res2 = _mcp_exchange(
            bin_path,
            sock,
            policy_path,
            [{"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "owo_pixel_new", "arguments": {"doc_id": "f1", "width": 16, "height": 16, "color_mode": "indexed4", "approval_token": tok}}}],
            repo_root,
        )[0]
        assert res2["result"]["isError"] is False, f"expected approved new to succeed: {res2}"

        # 3. Procgen with --dither and --clut-bits on Indexed4 doc, followed by layer add + paint.
        r = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "procgen", "--doc-id", "f1", "--preset", "rock", "--seed", "99", "--dither", "bayer8x8", "--clut-bits", "4"], repo_root)
        assert r.returncode == 0, f"procgen failed: {r.stderr}"
        r = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "layer-op", "--doc-id", "f1", "--op", "add", "--name", "top"], repo_root)
        assert r.returncode == 0, f"layer add failed: {r.stderr}"
        r = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "draw", "--doc-id", "f1", "--layer-id", "2", "--edits-json", '[{"x":1,"y":1,"index":1}]'], repo_root)
        assert r.returncode == 0, f"paint on new cel after biome preset failed: {r.stderr}"

        # 4. Engage human lock, run config_write removing allowed_roots via --config default target, verify lock preserved & old root blocked.
        r = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "lock-engage", "--reason", "fuzz-lock"], repo_root)
        assert r.returncode == 0, r.stderr
        new_toml = "schema_version = 1\nlocal_only = true\n[takeover_lock]\nidle_release_secs = 90\n"
        r = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "config-write", "--config-toml", new_toml], repo_root)
        assert r.returncode != 0
        err_obj = json.loads(r.stderr)
        apr_cfg = err_obj["approval_id"]
        conf_cfg = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "approval-confirm", "--approval-id", apr_cfg], repo_root)
        assert conf_cfg.returncode == 0
        tok_cfg = json.loads(conf_cfg.stdout)["approval_token"]
        r = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "config-write", "--config-toml", new_toml, "--approval-token", tok_cfg], repo_root)
        assert r.returncode == 0, r.stderr
        written = json.loads(r.stdout)
        assert Path(written["path"]).resolve() == cfg_path.resolve()

        lock_st = json.loads(_run([str(bin_path), "cli", "--socket", str(sock), "lock-status"], repo_root).stdout)
        assert lock_st["active"] is True and lock_st["idle_release_secs"] == 90

        exp_old = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "export", "--doc-id", "f1", "--path", str(ws / "stale.png"), "--format", "png"], repo_root)
        assert exp_old.returncode != 0, "export to removed allowed_root must fail closed"

        return {"tier": 4, "ok": True, "elapsed_s": round(time.monotonic() - t0, 3), "scenarios": 4}
    finally:
        if proc is not None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
        shutil.rmtree(base, ignore_errors=True)


def run_negative_security_check(repo_root: Path, case: str) -> int:
    """Exit nonzero when the fail-closed security boundary blocks the attack (exit 0 only if attack bypassed!)."""
    bin_path = _ensure_daemon_built(repo_root)
    base = Path(tempfile.mkdtemp(prefix="p39-neg-"))
    proc: subprocess.Popen[str] | None = None
    try:
        ws = base / "ws"
        ws.mkdir()
        cfg_path = base / "pixel.toml"
        _write_0600(
            cfg_path,
            f'schema_version = 1\nlocal_only = true\n[export]\nallowed_roots = ["{ws}"]\n',
        )
        policy_path = base / "mcp-policy.toml"
        _write_0600(
            policy_path,
            'schema_version = 1\ndefault_action = "off"\n[services.pixel]\nmode = "prompt-user"\n',
        )
        proc, sock = _start_live_daemon(bin_path, base, cfg_path)

        if case == "unapproved-prompt-user-write":
            resp = _mcp_exchange(
                bin_path,
                sock,
                policy_path,
                [{"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "owo_pixel_new", "arguments": {"doc_id": "x", "width": 16, "height": 16}}}],
                repo_root,
            )[0]
            print(json.dumps(resp))
            return 1 if resp["result"]["isError"] is True and resp["result"]["structuredContent"]["code"] == "APPROVAL_REQUIRED" else 0

        if case == "agent-self-approval-and-arg-swap":
            resp = _mcp_exchange(
                bin_path,
                sock,
                policy_path,
                [{"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "owo_pixel_new", "arguments": {"doc_id": "x", "width": 16, "height": 16}}}],
                repo_root,
            )[0]
            apr_id = resp["result"]["structuredContent"]["details"]["approval_id"]
            self_conf = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "agent:mcp", "approval-confirm", "--approval-id", apr_id], repo_root)
            if self_conf.returncode == 0:
                print("FAIL: agent self-approval unexpectedly succeeded")
                return 0
            # Human confirms, then agent attempts argument-swap attack (width/height 32x32 instead of 16x16).
            hum_conf = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "approval-confirm", "--approval-id", apr_id], repo_root)
            tok = json.loads(hum_conf.stdout)["approval_token"]
            swap = _mcp_exchange(
                bin_path,
                sock,
                policy_path,
                [{"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "owo_pixel_new", "arguments": {"doc_id": "x", "width": 32, "height": 32, "approval_token": tok}}}],
                repo_root,
            )[0]
            print(json.dumps({"self_approval_err": self_conf.stderr.strip(), "arg_swap_resp": swap}))
            return 1 if swap["result"]["isError"] is True else 0

        if case == "agent-config-write-under-human-lock":
            _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "lock-engage", "--reason", "locked"], repo_root)
            res = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "agent:mcp", "config-write", "--config-toml", "schema_version = 1\nlocal_only = true\n"], repo_root)
            print(res.stderr.strip())
            return 1 if res.returncode != 0 else 0

        if case == "removed-allowed-root-export":
            _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "new", "--doc-id", "d1", "--width", "16", "--height", "16"], repo_root)
            new_toml = "schema_version = 1\nlocal_only = true\n"
            r = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "config-write", "--config-toml", new_toml], repo_root)
            apr_id = json.loads(r.stderr)["approval_id"]
            tok = json.loads(_run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "approval-confirm", "--approval-id", apr_id], repo_root).stdout)["approval_token"]
            _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "config-write", "--config-toml", new_toml, "--approval-token", tok], repo_root)
            exp = _run([str(bin_path), "cli", "--socket", str(sock), "--actor", "human", "export", "--doc-id", "d1", "--path", str(ws / "blocked.png"), "--format", "png"], repo_root)
            print(exp.stderr.strip())
            return 1 if exp.returncode != 0 else 0

        raise ValueError(f"unknown negative security check: {case}")
    finally:
        if proc is not None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
        shutil.rmtree(base, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(description="4-Tier verification for Issue #39")
    parser.add_argument("--tier", choices=["1", "2", "3", "4", "all"], default="all")
    parser.add_argument(
        "--negative-security-check",
        choices=[
            "unapproved-prompt-user-write",
            "agent-self-approval-and-arg-swap",
            "agent-config-write-under-human-lock",
            "removed-allowed-root-export",
        ],
    )
    args = parser.parse_args()
    repo_root = Path(__file__).resolve().parent.parent

    if args.negative_security_check:
        return run_negative_security_check(repo_root, args.negative_security_check)

    runners = {"1": run_tier1, "2": run_tier2, "3": run_tier3, "4": run_tier4}
    selected = ["1", "2", "3", "4"] if args.tier == "all" else [args.tier]
    results = [runners[t](repo_root) for t in selected]
    all_ok = all(r.get("ok") for r in results)
    print(json.dumps({"ok": all_ok, "results": results}, indent=2))
    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())
