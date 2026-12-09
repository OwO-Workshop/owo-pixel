#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-12 (owo ui pixel WebView editor shell):
- Tier 1 (Unit, < 1 s): Viewport integer coordinate mapping, zoom clamp (1x..64x),
  pixel-grid threshold (>=8x), 3x3 tile-wrap ghost origins, and DirtyRect patch blitting.
- Tier 2 (Integration, 1-5 s): Strict CSP check (script-src 'self', zero WASM/CDN/binary/symlink)
  + OwO UI Kit & theme switching across all 9 OwO themes.
- Tier 3 (Sim, 2-10 s): Recorded DirtyRect stream renders pixel-exact Canvas2D framebuffer
  matching authoritative BLAKE3 digest.
- Tier 4 (Agent Fuzzing): 20,000+ rapid zoom/pan/resize & high-frequency pointer draw /
  dirty-rect burst soak with zero dropped frames, zero NaN/OOB writes, and strict smoothing off.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import struct
import subprocess
import time
from pathlib import Path
from typing import Any


EXPECTED_THEMES = (
    "owo_brass",
    "midnight",
    "nord",
    "gruvbox",
    "catppuccin",
    "tokyo_night",
    "monochrome_dark",
    "slate_light",
    "monochrome_light",
)

# --- Pure-Python stdlib BLAKE3 (RFC / official reference, zero external deps) ---

_B3_IV = (
    0x6A09E667,
    0xBB67AE85,
    0x3C6EF372,
    0xA54FF53A,
    0x510E527F,
    0x9B05688C,
    0x1F83D9AB,
    0x5BE0CD19,
)
_B3_MSG_PERM = (2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8)
_B3_CHUNK_START = 1 << 0
_B3_CHUNK_END = 1 << 1
_B3_PARENT = 1 << 2
_B3_ROOT = 1 << 3


def _rotr32(x: int, n: int) -> int:
    return ((x >> n) | ((x << (32 - n)) & 0xFFFFFFFF)) & 0xFFFFFFFF


def _b3_g(s: list[int], a: int, b: int, c: int, d: int, mx: int, my: int) -> None:
    s[a] = (s[a] + s[b] + mx) & 0xFFFFFFFF
    s[d] = _rotr32(s[d] ^ s[a], 16)
    s[c] = (s[c] + s[d]) & 0xFFFFFFFF
    s[b] = _rotr32(s[b] ^ s[c], 12)
    s[a] = (s[a] + s[b] + my) & 0xFFFFFFFF
    s[d] = _rotr32(s[d] ^ s[a], 8)
    s[c] = (s[c] + s[d]) & 0xFFFFFFFF
    s[b] = _rotr32(s[b] ^ s[c], 7)


def _b3_compress(
    cv: tuple[int, ...],
    block: bytes,
    counter: int,
    block_len: int,
    flags: int,
) -> list[int]:
    m = list(struct.unpack("<16I", block.ljust(64, b"\x00")))
    s = [
        cv[0], cv[1], cv[2], cv[3], cv[4], cv[5], cv[6], cv[7],
        _B3_IV[0], _B3_IV[1], _B3_IV[2], _B3_IV[3],
        counter & 0xFFFFFFFF, (counter >> 32) & 0xFFFFFFFF,
        block_len, flags,
    ]
    for _ in range(7):
        _b3_g(s, 0, 4, 8, 12, m[0], m[1])
        _b3_g(s, 1, 5, 9, 13, m[2], m[3])
        _b3_g(s, 2, 6, 10, 14, m[4], m[5])
        _b3_g(s, 3, 7, 11, 15, m[6], m[7])
        _b3_g(s, 0, 5, 10, 15, m[8], m[9])
        _b3_g(s, 1, 6, 11, 12, m[10], m[11])
        _b3_g(s, 2, 7, 8, 13, m[12], m[13])
        _b3_g(s, 3, 4, 9, 14, m[14], m[15])
        m = [m[i] for i in _B3_MSG_PERM]
    for i in range(8):
        s[i] ^= s[i + 8]
        s[i + 8] ^= cv[i]
    return s


def blake3_hex(data: bytes) -> str:
    """Compute standard 32-byte BLAKE3 digest as lowercase hex (stdlib only)."""
    cv_stack: list[tuple[int, ...]] = []
    chunk_counter = 0
    pos = 0
    total = len(data)

    def _chunk_cv(chunk: bytes, idx: int, is_root: bool) -> tuple[int, ...]:
        cv = _B3_IV
        if not chunk:
            flags = _B3_CHUNK_START | _B3_CHUNK_END | (_B3_ROOT if is_root else 0)
            return tuple(_b3_compress(cv, b"", idx, 0, flags)[:8])
        n_blocks = (len(chunk) + 63) // 64
        for bi in range(n_blocks):
            blk = chunk[bi * 64 : (bi + 1) * 64]
            flags = 0
            if bi == 0:
                flags |= _B3_CHUNK_START
            if bi == n_blocks - 1:
                flags |= _B3_CHUNK_END
                if is_root:
                    flags |= _B3_ROOT
            cv = tuple(_b3_compress(cv, blk, idx, len(blk), flags)[:8])
        return cv

    if total <= 1024:
        return struct.pack("<8I", *_chunk_cv(data, 0, True)).hex()

    while pos < total:
        end = min(pos + 1024, total)
        chunk = data[pos:end]
        pos = end
        is_last = pos == total
        cv = _chunk_cv(chunk, chunk_counter, False)
        chunk_counter += 1
        if not is_last:
            c = chunk_counter
            while c % 2 == 0:
                left = cv_stack.pop()
                parent_blk = struct.pack("<8I8I", *left, *cv)
                cv = tuple(_b3_compress(_B3_IV, parent_blk, 0, 64, _B3_PARENT)[:8])
                c //= 2
            cv_stack.append(cv)
        else:
            while len(cv_stack) > 1:
                left = cv_stack.pop()
                parent_blk = struct.pack("<8I8I", *left, *cv)
                cv = tuple(_b3_compress(_B3_IV, parent_blk, 0, 64, _B3_PARENT)[:8])
            left = cv_stack.pop()
            parent_blk = struct.pack("<8I8I", *left, *cv)
            root_cv = tuple(_b3_compress(_B3_IV, parent_blk, 0, 64, _B3_PARENT | _B3_ROOT)[:8])
            return struct.pack("<8I", *root_cv).hex()
    raise AssertionError("unreachable")


def _find_node() -> str:
    for candidate in (
        os.environ.get("NODE_BIN"),
        "node",
        str(Path.home() / ".local/bin/node"),
        "/opt/homebrew/bin/node",
        "/usr/local/bin/node",
    ):
        if not candidate:
            continue
        try:
            proc = subprocess.run([candidate, "--version"], capture_output=True, text=True, check=False)
        except OSError:
            continue
        if proc.returncode == 0:
            return candidate
    raise RuntimeError("node runtime not found; required for PIX-12 JS/Canvas2D verification")


def _run_node(script: str, cwd: Path) -> subprocess.CompletedProcess[str]:
    node_bin = _find_node()
    return subprocess.run(
        [node_bin, "--input-type=module", "-e", script],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )


def _load_pix01(repo_root: Path) -> Any:
    path = repo_root / "scripts/verify-pix-01.py"
    spec = importlib.util.spec_from_file_location("verify_pix_01", str(path))
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot load {path}")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def run_tier1_unit(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    js = r"""
import assert from 'node:assert/strict';
import {
  MIN_ZOOM,
  MAX_ZOOM,
  GRID_MIN_ZOOM,
  clampZoom,
  stepZoom,
  shouldDrawPixelGrid,
  screenToCanvas,
  canvasToScreen,
  tileGhostOrigins,
  clampDirtyRect,
  applyDirtyPatch,
  Canvas2DRenderer,
} from './ui/viewport.js';
import { DirtyRectStreamClient } from './ui/stream.js';

// 1. Zoom clamping & stepping
assert.equal(MIN_ZOOM, 1);
assert.equal(MAX_ZOOM, 64);
assert.equal(GRID_MIN_ZOOM, 8);
assert.equal(clampZoom(0), 1);
assert.equal(clampZoom(-10), 1);
assert.equal(clampZoom(1), 1);
assert.equal(clampZoom(7.9), 7);
assert.equal(clampZoom(64), 64);
assert.equal(clampZoom(128), 64);
assert.equal(clampZoom(NaN), 1);
assert.equal(clampZoom(Infinity), 1);
assert.equal(stepZoom(1, 1), 2);
assert.equal(stepZoom(1, -1), 1);
assert.equal(stepZoom(64, 1), 64);

// 2. Pixel grid visibility threshold (>= 8x)
for (let z = 1; z < 8; z++) assert.equal(shouldDrawPixelGrid(z), false);
for (let z = 8; z <= 64; z++) assert.equal(shouldDrawPixelGrid(z), true);

// 3. Integer coordinate mapping (screen <-> canvas)
const vp = { zoom: 8, panX: 16, panY: -8, canvasWidth: 32, canvasHeight: 32 };
assert.deepEqual(screenToCanvas(16, -8, vp), { x: 0, y: 0, inBounds: true });
assert.deepEqual(screenToCanvas(23, -1, vp), { x: 0, y: 0, inBounds: true });
assert.deepEqual(screenToCanvas(24, 0, vp), { x: 1, y: 1, inBounds: true });
assert.deepEqual(screenToCanvas(15, -9, vp), { x: -1, y: -1, inBounds: false });
assert.deepEqual(canvasToScreen(1, 1, vp), { x: 24, y: 0 });
assert.deepEqual(canvasToScreen(0, 0, vp), { x: 16, y: -8 });

// 4. 3x3 toroidal tile-wrap ghost origins
const tiles = tileGhostOrigins(16, 16, 4, 10, 20);
assert.equal(tiles.length, 9);
const center = tiles.find((t) => t.isCenter);
assert.deepEqual(center, { tx: 0, ty: 0, x: 10, y: 20, isCenter: true });
const topLeft = tiles.find((t) => t.tx === -1 && t.ty === -1);
assert.deepEqual(topLeft, { tx: -1, ty: -1, x: 10 - 64, y: 20 - 64, isCenter: false });
const botRight = tiles.find((t) => t.tx === 1 && t.ty === 1);
assert.deepEqual(botRight, { tx: 1, ty: 1, x: 10 + 64, y: 20 + 64, isCenter: false });

// 5. DirtyRect clamping & RGBA patch blitting
assert.equal(clampDirtyRect({ x: 0, y: 0, w: 0, h: 4 }, 8, 8), null);
assert.equal(clampDirtyRect({ x: 10, y: 0, w: 2, h: 2 }, 8, 8), null);
assert.deepEqual(clampDirtyRect({ x: -2, y: 6, w: 4, h: 5 }, 8, 8), { x: 0, y: 6, w: 2, h: 2 });

const fb = new Uint8ClampedArray(4 * 4 * 4);
const patch = new Uint8ClampedArray([
  255, 0, 0, 255,   0, 255, 0, 255,
  0, 0, 255, 255,   255, 255, 0, 255,
]);
const patched = applyDirtyPatch(fb, 4, 4, { x: 1, y: 1, w: 2, h: 2 }, patch);
assert.equal(patched, 4);
const off = (1 * 4 + 1) * 4;
assert.deepEqual(Array.from(fb.slice(off, off + 4)), [255, 0, 0, 255]);
const off2 = (2 * 4 + 2) * 4;
assert.deepEqual(Array.from(fb.slice(off2, off2 + 4)), [255, 255, 0, 255]);

// Fail closed on truncated patch & non-finite rect coordinates
assert.throws(() => applyDirtyPatch(fb, 4, 4, { x: 0, y: 0, w: 2, h: 2 }, new Uint8ClampedArray(4)));
assert.equal(clampDirtyRect({ x: NaN, y: 0, w: 2, h: 2 }, 4, 4), null);
assert.equal(applyDirtyPatch(fb, 4, 4, { x: NaN, y: 0, w: 2, h: 2 }, new Uint8ClampedArray(16)), 0);

// 6. Canvas2DRenderer smoothing=false, grid, getPixel guard, and 3x3 tile wrap
const calls = [];
const mockCtx = {
  imageSmoothingEnabled: true,
  fillStyle: '',
  strokeStyle: '',
  lineWidth: 1,
  globalAlpha: 1,
  clearRect(...a) { calls.push(['clearRect', ...a]); },
  fillRect(...a) { calls.push(['fillRect', ...a]); },
  beginPath() {},
  moveTo() {},
  lineTo() {},
  stroke() { calls.push(['stroke']); },
  save() {},
  restore() {},
};
const renderer = new Canvas2DRenderer({
  ctx: mockCtx,
  canvasWidth: 4,
  canvasHeight: 4,
  viewportWidth: 64,
  viewportHeight: 64,
  zoom: 8,
  tileWrap: true,
});
renderer.applyPatch({ x: 0, y: 0, w: 1, h: 1 }, new Uint8ClampedArray([200, 168, 107, 255]));
renderer.renderNow();
assert.equal(mockCtx.imageSmoothingEnabled, false);
assert.equal(renderer.getPixel(NaN, 0), null);
assert.equal(renderer.getPixel(1.5, 0), null);
assert.ok(calls.some((c) => c[0] === 'stroke'), 'pixel grid must draw at zoom >= 8');

// 7. DirtyRectStreamClient monotonicity, daemon topic parity, and truncated-patch rejection
const received = [];
const locks = [];
const docs = [];
const stream = new DirtyRectStreamClient({
  onDirtyRect: (ev) => received.push(ev),
  onLockChanged: (ev) => locks.push(ev),
  onDocChanged: (ev) => docs.push(ev),
});
assert.equal(stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: 2, revision: 2, dirty_rect: { x: 0, y: 0, w: 1, h: 1 } }), true);
assert.equal(stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: 2, revision: 2, dirty_rect: { x: 0, y: 0, w: 1, h: 1 } }), false);
assert.equal(stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: 1, revision: 1, dirty_rect: { x: 0, y: 0, w: 1, h: 1 } }), false);
// Truncated rgba payload must fail closed without advancing lastSeq
assert.equal(stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: 3, revision: 3, dirty_rect: { x: 0, y: 0, w: 2, h: 2 }, rgba: [1, 2, 3, 4] }), false);
assert.equal(stream.lastSeq, 2);
assert.equal(stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: 3, revision: 3, dirty_rect: { x: 1, y: 1, w: 2, h: 2 } }), true);
assert.equal(stream.ingestEvent({ topic: 'pixel.lock.changed', seq: 4, revision: 3, takeover_active: true }), true);
assert.equal(stream.ingestEvent({ topic: 'pixel.doc.changed', seq: 5, revision: 4 }), true);
assert.equal(received.length, 2);
assert.equal(locks.length, 1);
assert.equal(docs.length, 1);

console.log(JSON.stringify({ ok: true, unit_assertions: 37 }));
"""
    proc = _run_node(js, repo_root)
    return {
        "tier": 1,
        "ok": proc.returncode == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "rc": proc.returncode,
        "stdout": proc.stdout.strip(),
        "stderr_tail": proc.stderr.strip().splitlines()[-10:],
    }


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []

    # 1. Strict CSP check across entire ui/ tree via PIX-01 checker
    pix01 = _load_pix01(repo_root)
    csp_violations = pix01.check_ui_tree(repo_root / "ui")
    for v in csp_violations:
        errors.append(v)

    # 2. Check required UI kit assets and HTML structure
    required_files = (
        "ui/index.html",
        "ui/styles.css",
        "ui/app.js",
        "ui/viewport.js",
        "ui/stream.js",
        "ui/tokens/tokens.css",
        "ui/themes/themes.css",
        "ui/ui-kit/owo-ui.css",
        "ui/ui-kit/owo-ui.js",
    )
    for rel in required_files:
        if not (repo_root / rel).is_file():
            errors.append({"code": "missing_ui_asset", "file": rel, "message": f"missing {rel}"})

    index_path = repo_root / "ui/index.html"
    if index_path.is_file():
        html = index_path.read_text(encoding="utf-8")
        for needle in (
            "./tokens/tokens.css",
            "./themes/themes.css",
            "./ui-kit/owo-ui.css",
            "./styles.css",
            "./ui-kit/owo-ui.js",
            "./app.js",
            'id="pixel-canvas"',
            'id="theme-select"',
            'id="tool-dock"',
            'id="layer-dock"',
            'id="palette-dock"',
            'id="tile-wrap-toggle"',
        ):
            if needle not in html:
                errors.append({"code": "missing_shell_element", "file": "ui/index.html", "message": f"missing {needle}"})

    # 3. Verify all 9 themes exist in ui/themes/themes.css
    themes_css_path = repo_root / "ui/themes/themes.css"
    if themes_css_path.is_file():
        themes_css = themes_css_path.read_text(encoding="utf-8")
        for preset in EXPECTED_THEMES:
            if f'[data-owo-theme="{preset}"]' not in themes_css:
                errors.append(
                    {"code": "missing_theme_css", "file": "ui/themes/themes.css", "message": f"missing theme selector {preset}"}
                )

    # 3b. Cross-check JS stream topic constants against crates/owo-pixeld/src/abilities.rs
    abilities_path = repo_root / "crates/owo-pixeld/src/abilities.rs"
    stream_js_path = repo_root / "ui/stream.js"
    if abilities_path.is_file() and stream_js_path.is_file():
        abilities_src = abilities_path.read_text(encoding="utf-8")
        stream_src = stream_js_path.read_text(encoding="utf-8")
        for topic_const in ("TOPIC_DIRTY_RECT", "TOPIC_DOC_CHANGED", "TOPIC_LOCK_CHANGED"):
            rust_line = next((ln for ln in abilities_src.splitlines() if f"const {topic_const}" in ln), "")
            js_line = next((ln for ln in stream_src.splitlines() if f"const {topic_const}" in ln), "")
            rust_val = rust_line.split('"')[1] if '"' in rust_line else ""
            js_val = js_line.split('"')[1] if '"' in js_line else ""
            if not rust_val or rust_val != js_val:
                errors.append(
                    {
                        "code": "topic_drift",
                        "file": "ui/stream.js",
                        "message": f"{topic_const} mismatch: Rust={rust_val!r} vs JS={js_val!r}",
                    }
                )

    # 4. Run ui/ui-kit/owo-ui.js in Node with DOM mock to test switching all 9 themes
    theme_js = r"""
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const events = [];
const metaScheme = {
  content: 'dark',
  setAttribute(k, v) { if (k === 'content') this.content = v; },
  getAttribute(k) { return k === 'content' ? this.content : null; },
};
const docEl = {
  dataset: {},
  dispatchEvent(ev) { events.push(ev.detail); },
};
const sandbox = {
  globalThis: {},
  CustomEvent: class CustomEvent { constructor(type, init) { this.type = type; this.detail = init?.detail; } },
  document: {
    documentElement: docEl,
    querySelector(sel) { return sel === 'meta[name="color-scheme"]' ? metaScheme : null; },
  },
};
sandbox.globalThis = sandbox;
sandbox.window = sandbox;

const code = fs.readFileSync('./ui/ui-kit/owo-ui.js', 'utf8');
vm.runInNewContext(code, sandbox);

const OwOUI = sandbox.OwOUI;
assert.ok(OwOUI, 'OwOUI must attach to globalThis');
assert.equal(OwOUI.PRESETS.length, 9);

const lightSet = new Set(['slate_light', 'monochrome_light']);
for (const preset of OwOUI.PRESETS) {
  const applied = OwOUI.applyTheme(preset);
  assert.equal(applied, preset);
  assert.equal(docEl.dataset.owoTheme, preset);
  assert.equal(metaScheme.content, lightSet.has(preset) ? 'light' : 'dark');
}
assert.equal(events.length, 9);
// Alias normalization check
assert.equal(OwOUI.applyTheme('owo-brass'), 'owo_brass');
assert.equal(OwOUI.applyTheme('mono-light'), 'monochrome_light');

console.log(JSON.stringify({ ok: true, themes_verified: OwOUI.PRESETS.length }));
"""
    proc = _run_node(theme_js, repo_root)
    if proc.returncode != 0:
        errors.append(
            {
                "code": "theme_switch_failed",
                "file": "ui/ui-kit/owo-ui.js",
                "message": proc.stderr.strip() or proc.stdout.strip() or "node theme test failed",
            }
        )

    return {
        "tier": 2,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "themes_checked": len(EXPECTED_THEMES),
        "errors": errors,
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()

    # Verify pure-Python BLAKE3 against official test vectors first
    assert blake3_hex(b"") == "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    assert blake3_hex(b"abc") == "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"

    # Build a deterministic recorded DirtyRect stream matching owo-pixeld PixelEventNotification schema
    width, height = 32, 32
    expected_rgba = bytearray(width * height * 4)
    stream_events: list[dict[str, Any]] = []

    palette = [
        (200, 168, 107, 255),  # OwO Brass
        (141, 180, 255, 255),  # Starlight
        (86, 211, 100, 255),   # Running Green
        (255, 106, 92, 255),   # Alert Coral
        (124, 92, 255, 255),   # Idle Violet
        (57, 197, 207, 255),   # Thinking Cyan
    ]

    seq = 1
    for step in range(40):
        rx = (step * 7) % (width - 4)
        ry = (step * 5) % (height - 4)
        rw = 2 + (step % 4)
        rh = 2 + ((step * 3) % 4)
        patch = bytearray()
        for dy in range(rh):
            for dx in range(rw):
                c = palette[(step + dx + dy) % len(palette)]
                patch.extend(c)
                idx = ((ry + dy) * width + (rx + dx)) * 4
                expected_rgba[idx : idx + 4] = bytes(c)
        stream_events.append(
            {
                "topic": "pixel.dirty_rect",
                "seq": seq,
                "doc_id": "doc-sim-1",
                "revision": seq,
                "actor": "agent:sim" if step % 2 == 0 else "human",
                "batch_id": step + 1,
                "dirty_rect": {"x": rx, "y": ry, "w": rw, "h": rh},
                "layer_id": 1,
                "frame_id": 1,
                "kind": "paint_batch",
                "label": f"sim-batch-{step}",
                "rgba": list(patch),
            }
        )
        seq += 1

    expected_blake3 = blake3_hex(bytes(expected_rgba))

    payload_json = json.dumps({"width": width, "height": height, "events": stream_events})
    sim_js = f"""
import assert from 'node:assert/strict';
import {{ Canvas2DRenderer }} from './ui/viewport.js';
import {{ DirtyRectStreamClient }} from './ui/stream.js';

const input = {payload_json};
let renderCount = 0;
const mockCtx = {{
  imageSmoothingEnabled: true,
  fillStyle: '',
  strokeStyle: '',
  lineWidth: 1,
  globalAlpha: 1,
  clearRect() {{}},
  fillRect() {{}},
  beginPath() {{}},
  moveTo() {{}},
  lineTo() {{}},
  stroke() {{}},
  save() {{}},
  restore() {{}},
}};

const renderer = new Canvas2DRenderer({{
  ctx: mockCtx,
  canvasWidth: input.width,
  canvasHeight: input.height,
  viewportWidth: 256,
  viewportHeight: 256,
  zoom: 8,
  tileWrap: true,
}});

const stream = new DirtyRectStreamClient({{
  onDirtyRect: (ev) => {{
    if (ev.dirty_rect && ev.rgba) {{
      renderer.applyPatch(ev.dirty_rect, new Uint8ClampedArray(ev.rgba));
      renderer.renderNow();
      renderCount += 1;
      assert.equal(mockCtx.imageSmoothingEnabled, false);
    }}
  }},
}});

const applied = stream.replayStream(input.events);
assert.equal(applied, input.events.length);
assert.equal(renderCount, input.events.length);
const hex = Buffer.from(renderer.framebuffer).toString('hex');
console.log(JSON.stringify({{ ok: true, applied, renderCount, rgba_hex: hex }}));
"""
    proc = _run_node(sim_js, repo_root)
    if proc.returncode != 0:
        return {
            "tier": 3,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 3),
            "error": proc.stderr.strip() or proc.stdout.strip(),
        }

    out = json.loads(proc.stdout.strip())
    actual_rgba = bytes.fromhex(out["rgba_hex"])
    actual_blake3 = blake3_hex(actual_rgba)
    matched = actual_blake3 == expected_blake3

    return {
        "tier": 3,
        "ok": matched,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "events_replayed": out["applied"],
        "expected_blake3": expected_blake3,
        "actual_blake3": actual_blake3,
        "marker": f"PIXEL_STREAM_BLAKE3={actual_blake3}",
    }


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    fuzz_js = r"""
import assert from 'node:assert/strict';
import {
  MIN_ZOOM,
  MAX_ZOOM,
  screenToCanvas,
  Canvas2DRenderer,
} from './ui/viewport.js';
import { DirtyRectStreamClient } from './ui/stream.js';

// Deterministic xorshift32 PRNG
let seed = 0x50495831;
function nextU32() {
  seed ^= (seed << 13) >>> 0;
  seed ^= (seed >>> 17) >>> 0;
  seed ^= (seed << 5) >>> 0;
  return seed >>> 0;
}

let smoothingViolations = 0;
const mockCtx = {
  imageSmoothingEnabled: true,
  fillStyle: '',
  strokeStyle: '',
  lineWidth: 1,
  globalAlpha: 1,
  clearRect() { if (this.imageSmoothingEnabled !== false) smoothingViolations++; },
  fillRect() {},
  beginPath() {},
  moveTo() {},
  lineTo() {},
  stroke() {},
  save() {},
  restore() {},
};

const renderer = new Canvas2DRenderer({
  ctx: mockCtx,
  canvasWidth: 64,
  canvasHeight: 64,
  viewportWidth: 512,
  viewportHeight: 512,
  zoom: 4,
  tileWrap: false,
});

// Phase 1: 10,000 rapid zoom / pan / resize ops
const VIEWPORT_OPS = 10000;
for (let i = 0; i < VIEWPORT_OPS; i++) {
  const op = nextU32() % 4;
  if (op === 0) {
    const delta = (nextU32() % 11) - 5;
    renderer.setZoom(renderer.zoom + delta);
  } else if (op === 1) {
    const dx = ((nextU32() % 201) - 100);
    const dy = ((nextU32() % 201) - 100);
    renderer.panBy(dx, dy);
  } else if (op === 2) {
    const vw = nextU32() % 2048;
    const vh = nextU32() % 2048;
    renderer.resizeViewport(vw, vh);
  } else {
    renderer.setTileWrap((nextU32() & 1) === 1);
  }
  assert.ok(Number.isInteger(renderer.zoom) && renderer.zoom >= MIN_ZOOM && renderer.zoom <= MAX_ZOOM);
  const pt = screenToCanvas((nextU32() % 1024) - 128, (nextU32() % 1024) - 128, renderer.viewportState());
  assert.ok(Number.isInteger(pt.x) && Number.isInteger(pt.y));
}

// Phase 2: 10,000 high-frequency pointer draws + dirty-rect bursts (verify 0 dropped frames)
const STREAM_OPS = 10000;
let appliedCount = 0;
let framesRendered = 0;
let pendingRaf = null;
const stream = new DirtyRectStreamClient({
  onDirtyRect: (ev) => {
    if (ev.dirty_rect && ev.rgba) {
      renderer.applyPatch(ev.dirty_rect, new Uint8ClampedArray(ev.rgba));
      appliedCount++;
      renderer.scheduleRender((cb) => {
        pendingRaf = cb;
      });
    }
  },
});

const singlePx = [200, 168, 107, 255];
for (let i = 1; i <= STREAM_OPS; i++) {
  const x = nextU32() % 64;
  const y = nextU32() % 64;
  // Inject occasional malformed/out-of-order events to prove fail-closed handling
  if (i % 100 === 0) {
    stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: i - 1, dirty_rect: { x: 0, y: 0, w: 1, h: 1 }, rgba: singlePx });
    stream.ingestEvent({ topic: 'pixel.dirty_rect', seq: i, dirty_rect: { x: 999, y: 999, w: 2, h: 2 }, rgba: new Array(16).fill(0) });
  } else {
    const ok = stream.ingestEvent({
      topic: 'pixel.dirty_rect',
      seq: i,
      revision: i,
      dirty_rect: { x, y, w: 1, h: 1 },
      rgba: singlePx,
    });
    assert.equal(ok, true);
  }
  // Flush rAF every 8 events (simulating 120 Hz coalesced frame drain)
  if (i % 8 === 0 && pendingRaf) {
    const fn = pendingRaf;
    pendingRaf = null;
    fn();
    framesRendered++;
  }
}
if (pendingRaf) {
  const fn = pendingRaf;
  pendingRaf = null;
  fn();
  framesRendered++;
}

assert.equal(smoothingViolations, 0);
assert.equal(renderer.pendingDirtyCount, 0, 'all dirty rects must be flushed with zero dropped frames');
assert.equal(appliedCount, STREAM_OPS);
assert.ok(framesRendered > 0);

console.log(JSON.stringify({
  ok: true,
  viewport_ops: VIEWPORT_OPS,
  stream_ops: STREAM_OPS,
  total_ops: VIEWPORT_OPS + STREAM_OPS,
  frames_rendered: framesRendered,
  dropped_dirty_frames: renderer.pendingDirtyCount,
}));
"""
    proc = _run_node(fuzz_js, repo_root)
    if proc.returncode != 0:
        return {
            "tier": 4,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 3),
            "error": proc.stderr.strip() or proc.stdout.strip(),
        }
    out = json.loads(proc.stdout.strip())
    return {
        "tier": 4,
        "ok": bool(out.get("ok")),
        "elapsed_s": round(time.monotonic() - t0, 3),
        **out,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="PIX-12 4-Tier verification suite")
    parser.add_argument("--tier", choices=("1", "2", "3", "4", "all"), default="all")
    parser.add_argument("--repo-root", default=None)
    args = parser.parse_args(argv)

    repo_root = Path(args.repo_root).resolve() if args.repo_root else Path(__file__).resolve().parent.parent

    results: list[dict[str, Any]] = []
    tiers = ("1", "2", "3", "4") if args.tier == "all" else (args.tier,)
    for t in tiers:
        if t == "1":
            results.append(run_tier1_unit(repo_root))
        elif t == "2":
            results.append(run_tier2_integration(repo_root))
        elif t == "3":
            results.append(run_tier3_sim(repo_root))
        elif t == "4":
            results.append(run_tier4_fuzz(repo_root))

    overall_ok = all(r["ok"] for r in results)
    print(json.dumps({"ok": overall_ok, "results": results}, indent=2))
    return 0 if overall_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
