#!/usr/bin/env python3
"""Live daemon + CLI + MCP 100% agent-user parity verification for Issue #45.

Modes:
  --mode positive            Full live round-trip across daemon, CLI, and MCP (exit 0 on pass).
  --mode negative-lock       Attempts forbidden MCP `owo_pixel_lock_release` (exits non-zero for proof.py --expect-fail).
  --mode negative-approval   Attempts forbidden MCP `owo_pixel_approval_confirm` (exits non-zero for proof.py --expect-fail).
  --mode negative-spoof      Attempts MCP `actor="human"` spoofing (exits non-zero for proof.py --expect-fail).
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def resolve_binary() -> Path:
    candidates = [
        ROOT / "target" / "debug" / "owo-pixeld",
        ROOT / "target" / "release" / "owo-pixeld",
    ]
    for c in candidates:
        if c.is_file() and os.access(c, os.X_OK):
            return c
    subprocess.run(
        ["cargo", "build", "--locked", "-p", "owo-pixeld", "--bin", "owo-pixeld"],
        cwd=ROOT,
        check=True,
    )
    return ROOT / "target" / "debug" / "owo-pixeld"


def mcp_request(bin_path: Path, sock: Path, policy: Path, req: dict) -> dict:
    proc = subprocess.run(
        [str(bin_path), "mcp", "--socket", str(sock), "--policy", str(policy)],
        input=json.dumps(req) + "\n",
        text=True,
        capture_output=True,
        check=True,
        timeout=15,
    )
    line = proc.stdout.strip().splitlines()[-1]
    return json.loads(line)


def cli_request(bin_path: Path, sock: Path, *args: str) -> dict:
    proc = subprocess.run(
        [str(bin_path), "cli", "--socket", str(sock), *args],
        text=True,
        capture_output=True,
        check=True,
        timeout=15,
    )
    return json.loads(proc.stdout)


def make_tmp_root() -> Path:
    base = Path("/Volumes/Tabletop/.tmp") if Path("/Volumes/Tabletop/.tmp").is_dir() else None
    return Path(tempfile.mkdtemp(prefix="verify-pix45-", dir=base))


def run_with_daemon(mode: str) -> int:
    bin_path = resolve_binary()
    tmp = make_tmp_root()
    try:
        state_dir = tmp / "state"
        workspace = tmp / "workspace"
        workspace.mkdir(parents=True, exist_ok=True)
        sock = tmp / "control.sock"
        cfg = tmp / "pixel.toml"
        cfg.write_text(
            f'schema_version = 1\nlocal_only = true\n\n[export]\nallowed_roots = ["{workspace}"]\n',
            encoding="utf-8",
        )
        policy = tmp / "mcp-policy.toml"
        policy.write_text(
            'schema_version = 1\ndefault_action = "allow"\nfail_closed_on_invalid = true\nimmutable_via_mcp = true\n\n[services.pixel]\nmode = "allow"\n',
            encoding="utf-8",
        )
        os.chmod(policy, 0o600)
        daemon = subprocess.Popen(
            [
                str(bin_path),
                "--standalone",
                "--config",
                str(cfg),
                "--policy",
                str(policy),
                "--state-dir",
                str(state_dir),
                "--socket",
                str(sock),
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
        )
        try:
            deadline = time.monotonic() + 10.0
            while not sock.exists() and time.monotonic() < deadline:
                time.sleep(0.05)
            if not sock.exists():
                raise RuntimeError("owo-pixeld did not create control.sock in time")

            if mode == "negative-lock":
                resp = mcp_request(
                    bin_path,
                    sock,
                    policy,
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": {"name": "owo_pixel_lock_release", "arguments": {}},
                    },
                )
                print(json.dumps(resp))
                if resp["result"]["isError"] and resp["result"]["structuredContent"]["code"] == "UNKNOWN_TOOL":
                    return 2
                return 0

            if mode == "negative-approval":
                resp = mcp_request(
                    bin_path,
                    sock,
                    policy,
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": {
                            "name": "owo_pixel_approval_confirm",
                            "arguments": {"approval_id": "apr_0000"},
                        },
                    },
                )
                print(json.dumps(resp))
                if resp["result"]["isError"] and resp["result"]["structuredContent"]["code"] == "UNKNOWN_TOOL":
                    return 2
                return 0

            if mode == "negative-spoof":
                resp = mcp_request(
                    bin_path,
                    sock,
                    policy,
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": {
                            "name": "owo_pixel_new",
                            "arguments": {"doc_id": "spoof", "width": 8, "height": 8, "actor": "human"},
                        },
                    },
                )
                print(json.dumps(resp))
                if resp["result"]["isError"] and resp["result"]["structuredContent"]["code"] == "POLICY_DENIED":
                    return 2
                return 0

            # Positive live round-trip
            created = mcp_request(
                bin_path,
                sock,
                policy,
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "owo_pixel_new",
                        "arguments": {"doc_id": "live_hero", "width": 8, "height": 8},
                    },
                },
            )
            assert not created["result"]["isError"], created

            drawn = cli_request(
                bin_path,
                sock,
                "draw-tool",
                "--doc-id",
                "live_hero",
                "--op",
                "rect",
                "--x0",
                "1",
                "--y0",
                "1",
                "--x1",
                "6",
                "--y1",
                "6",
                "--shape-mode",
                "filled",
                "--rgba",
                "200,168,107,255",
            )
            assert drawn["op"] == "rect", drawn

            preview = mcp_request(
                bin_path,
                sock,
                policy,
                {
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "owo_pixel_render_preview",
                        "arguments": {"doc_id": "live_hero", "frame_index": 0},
                    },
                },
            )
            assert not preview["result"]["isError"], preview
            sc = preview["result"]["structuredContent"]
            png_bytes = base64.b64decode(sc["png_base64"])
            assert png_bytes[:8] == b"\x89PNG\r\n\x1a\n"
            assert any(c.get("type") == "image" for c in preview["result"]["content"])

            opix_path = workspace / "live_hero.opix"
            saved = cli_request(bin_path, sock, "save", "--doc-id", "live_hero", "--path", str(opix_path))
            assert opix_path.is_file(), saved
            closed = cli_request(bin_path, sock, "close", "--doc-id", "live_hero")
            assert closed["closed"] is True and closed["open_documents"] == 0, closed
            reopened = cli_request(bin_path, sock, "open", "--path", str(opix_path), "--doc-id", "reopened")
            assert reopened["doc_id"] == "reopened", reopened
            docs = cli_request(bin_path, sock, "doc-list")
            assert docs["count"] == 1, docs

            print(
                json.dumps(
                    {
                        "status": "ok",
                        "doc_count": docs["count"],
                        "preview_png_bytes": len(png_bytes),
                        "preview_png_blake3": sc["png_blake3"],
                        "mcp_image_block": True,
                    }
                )
            )
            return 0
        finally:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--mode",
        choices=["positive", "negative-lock", "negative-approval", "negative-spoof"],
        default="positive",
    )
    args = parser.parse_args()
    return run_with_daemon(args.mode)


if __name__ == "__main__":
    sys.exit(main())
