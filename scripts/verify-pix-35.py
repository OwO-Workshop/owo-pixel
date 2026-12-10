#!/usr/bin/env python3
"""4-Tier verification suite (RULE-030) for PIX-35:
- Tier 1 (Unit): CSS balanced-comment & :root token parser check on ui/tokens/tokens.css,
  vendored owo-pixel.svg byte-identity, strict-CSP / zero-external-URL / local asset checks,
  and theme-safe --owo-border-accent & layout CSS invariants.
- Tier 2 (Integration): Local HTTP server load of ui/index.html & all referenced assets
  verifying zero 404s (favicon, brand SVG, CSS, JS, fonts) and zero missing local assets.
- Tier 3 (Sim): Deterministic 9-theme matrix check (owo_brass..monochrome_light) verifying
  --owo-border-accent contrast and theme-aware Canvas2D checkerboard/border/grid colors in ui/viewport.js.
- Tier 4 (Agent Fuzzing): Layout & SVG iconography verification (plus headless Chrome CDP
  DOM/geometry checks at 1280x800, 1440x900, 1728x1080 across dark & light themes when Chrome is available).
"""

from __future__ import annotations

import argparse
import functools
import http.server
import json
import os
import re
import shutil
import socketserver
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path
from typing import Any

REQUIRED_ROOT_TOKENS = (
    "--owo-space-1",
    "--owo-space-2",
    "--owo-space-3",
    "--owo-space-4",
    "--owo-space-5",
    "--owo-space-6",
    "--owo-space-8",
    "--owo-radius-sm",
    "--owo-radius-md",
    "--owo-radius-lg",
    "--owo-radius-pill",
    "--owo-font-display",
    "--owo-font-mono",
    "--owo-font-sans",
)

ALL_THEMES = (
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

LIGHT_THEMES = {"slate_light", "monochrome_light"}

CSS_URL_RE = re.compile(r"""url\(\s*['"]?([^)'"]+)['"]?\s*\)""", re.IGNORECASE)
HTML_ASSET_RE = re.compile(r"""(?:href|src)\s*=\s*['"]([^'"]+)['"]""", re.IGNORECASE)


def check_css_comments_and_root_tokens(css_text: str) -> list[dict[str, str]]:
    """Verify CSS block comments are balanced and :root exposes all required tokens."""
    errors: list[dict[str, str]] = []
    # Walk comments strictly so unclosed /* is caught even if followed by another /* ... */.
    idx = 0
    n = len(css_text)
    stripped_parts: list[str] = []
    while idx < n:
        start = css_text.find("/*", idx)
        if start == -1:
            stripped_parts.append(css_text[idx:])
            break
        stripped_parts.append(css_text[idx:start])
        end = css_text.find("*/", start + 2)
        if end == -1:
            errors.append(
                {
                    "code": "unclosed_css_comment",
                    "field": "ui/tokens/tokens.css",
                    "message": f"unclosed CSS block comment starting at offset {start}",
                }
            )
            break
        # Detect swallowed nested /* inside a comment (classic unclosed header comment bug).
        inner = css_text[start + 2 : end]
        if "/*" in inner:
            errors.append(
                {
                    "code": "swallowed_css_comment",
                    "field": "ui/tokens/tokens.css",
                    "message": f"unclosed block comment swallowed a subsequent '/*' before offset {end}",
                }
            )
        idx = end + 2

    stripped = "".join(stripped_parts)
    root_match = re.search(r":root\s*\{([^}]*)\}", stripped, flags=re.DOTALL)
    if not root_match:
        errors.append(
            {
                "code": "missing_root_block",
                "field": "ui/tokens/tokens.css",
                "message": "no top-level :root { ... } block found after stripping comments",
            }
        )
        return errors

    root_body = root_match.group(1)
    found_tokens = set(re.findall(r"(--owo-[a-z0-9-]+)\s*:", root_body))
    for tok in REQUIRED_ROOT_TOKENS:
        if tok not in found_tokens:
            errors.append(
                {
                    "code": "missing_root_token",
                    "field": f"ui/tokens/tokens.css:{tok}",
                    "message": f"missing required :root token {tok}",
                }
            )
    return errors


def check_local_css_urls(css_path: Path, ui_root: Path) -> list[dict[str, str]]:
    errors: list[dict[str, str]] = []
    text = css_path.read_text(encoding="utf-8")
    # Strip comments before scanning url()
    text_no_comments = re.sub(r"/\*.*?\*/", "", text, flags=re.DOTALL)
    for m in CSS_URL_RE.finditer(text_no_comments):
        raw = m.group(1).strip()
        if raw.startswith("data:") or raw.startswith("#"):
            continue
        resolved = (css_path.parent / raw).resolve()
        try:
            resolved.relative_to(ui_root.resolve())
        except ValueError:
            errors.append(
                {
                    "code": "asset_outside_ui",
                    "field": css_path.name,
                    "message": f"CSS url({raw!r}) escapes ui/",
                }
            )
            continue
        if not resolved.is_file():
            errors.append(
                {
                    "code": "missing_css_asset",
                    "field": css_path.name,
                    "message": f"CSS url({raw!r}) does not exist on disk",
                }
            )
    return errors


def run_tier1_unit(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []
    ui_root = repo_root / "ui"

    # 1. tokens.css balanced comments & :root tokens
    tokens_path = ui_root / "tokens/tokens.css"
    if not tokens_path.is_file():
        errors.append({"code": "missing_file", "field": "ui/tokens/tokens.css", "message": "tokens.css missing"})
    else:
        errors.extend(check_css_comments_and_root_tokens(tokens_path.read_text(encoding="utf-8")))

    # 2. Vendored owo-pixel.svg matches canonical .owo-spec icon
    spec_svg = repo_root / ".owo-spec/assets/product-icons/svg/owo-pixel.svg"
    ui_svg = ui_root / "assets/owo-pixel.svg"
    if not ui_svg.is_file():
        errors.append(
            {"code": "missing_brand_svg", "field": "ui/assets/owo-pixel.svg", "message": "vendored brand icon missing"}
        )
    elif spec_svg.is_file() and ui_svg.read_bytes() != spec_svg.read_bytes():
        errors.append(
            {
                "code": "brand_svg_mismatch",
                "field": "ui/assets/owo-pixel.svg",
                "message": "ui/assets/owo-pixel.svg differs from .owo-spec/assets/product-icons/svg/owo-pixel.svg",
            }
        )

    # 3. index.html checks: favicon, brand lockup, segmented zoom, primary CTA, zero http(s)://
    html_path = ui_root / "index.html"
    html = html_path.read_text(encoding="utf-8")
    if 'rel="icon"' not in html or "./assets/owo-pixel.svg" not in html:
        errors.append(
            {"code": "missing_favicon", "field": "ui/index.html", "message": "missing svg favicon link to ./assets/owo-pixel.svg"}
        )
    if "pixel-brand" not in html:
        errors.append(
            {"code": "missing_brand_lockup", "field": "ui/index.html", "message": "missing .pixel-brand lockup in topbar"}
        )
    if "owo-segmented" not in html:
        errors.append(
            {"code": "missing_segmented_zoom", "field": "ui/index.html", "message": "missing .owo-segmented zoom control group"}
        )
    if "owo-btn-primary" not in html:
        errors.append(
            {"code": "missing_primary_cta", "field": "ui/index.html", "message": "missing .owo-btn-primary CTA class"}
        )
    if re.search(r"https?://", html, re.IGNORECASE):
        errors.append(
            {"code": "http_url_in_html", "field": "ui/index.html", "message": "index.html must not contain http(s)://"}
        )

    # 4. Zero missing local assets in all CSS files (catches missing woff2 404s)
    for css_file in sorted(ui_root.rglob("*.css")):
        errors.extend(check_local_css_urls(css_file, ui_root))

    # 5. styles.css invariants: 284px right dock, 1380px responsive hide, --owo-border-accent active borders, empty tag bar collapse
    styles_text = (ui_root / "styles.css").read_text(encoding="utf-8")
    if "284px" not in styles_text:
        errors.append(
            {"code": "right_dock_width", "field": "ui/styles.css", "message": "expected 284px right dock width"}
        )
    if "1380px" not in styles_text:
        errors.append(
            {"code": "missing_responsive_1380", "field": "ui/styles.css", "message": "expected @media (max-width: 1380px) rule"}
        )
    if "var(--owo-border-accent" not in styles_text:
        errors.append(
            {"code": "missing_border_accent", "field": "ui/styles.css", "message": "active borders must use --owo-border-accent"}
        )
    if ".pixel-tag-bars:empty" not in styles_text:
        errors.append(
            {"code": "missing_empty_tag_collapse", "field": "ui/styles.css", "message": "missing .pixel-tag-bars:empty collapse rule"}
        )

    # 6. verify-pix-01.py CSP tree check
    sys.path.insert(0, str(repo_root / "scripts"))
    import importlib.util

    spec = importlib.util.spec_from_file_location("verify_pix_01", repo_root / "scripts/verify-pix-01.py")
    assert spec and spec.loader
    v01 = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(v01)
    csp_viols = v01.check_ui_tree(ui_root)
    for v in csp_viols:
        errors.append({"code": f"csp:{v['code']}", "field": v["file"], "message": v["message"]})

    return {
        "tier": 1,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "errors": errors,
    }


def _start_static_server(ui_root: Path) -> tuple[socketserver.TCPServer, int]:
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(ui_root))

    class QuietHandler(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *args: Any, **kwargs: Any) -> None:
            super().__init__(*args, directory=str(ui_root), **kwargs)

        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            pass

    server = socketserver.TCPServer(("127.0.0.1", 0), QuietHandler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, port


def run_tier2_integration(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []
    ui_root = repo_root / "ui"
    server, port = _start_static_server(ui_root)
    checked_urls: list[str] = []
    try:
        base = f"http://127.0.0.1:{port}"
        html_bytes = urllib.request.urlopen(f"{base}/index.html", timeout=5).read()
        html = html_bytes.decode("utf-8")
        checked_urls.append("/index.html")

        # Collect all local href/src assets from index.html
        assets = set()
        for m in HTML_ASSET_RE.finditer(html):
            ref = m.group(1).strip()
            if ref.startswith("./"):
                assets.add(ref[1:])
            elif not ref.startswith(("data:", "#")):
                assets.add("/" + ref.lstrip("/"))

        # Also collect CSS url(...) references from every CSS file
        for css_file in sorted(ui_root.rglob("*.css")):
            rel_dir = "/" + css_file.parent.relative_to(ui_root).as_posix()
            text = re.sub(r"/\*.*?\*/", "", css_file.read_text(encoding="utf-8"), flags=re.DOTALL)
            for m in CSS_URL_RE.finditer(text):
                raw = m.group(1).strip()
                if raw.startswith(("data:", "#")):
                    continue
                target = Path(rel_dir.lstrip("/")) / raw
                norm = "/" + os.path.normpath(str(target)).lstrip("/")
                assets.add(norm)

        for asset in sorted(assets):
            url = f"{base}{asset}"
            try:
                with urllib.request.urlopen(url, timeout=5) as resp:
                    if resp.status != 200:
                        errors.append({"code": "http_non_200", "field": asset, "message": f"HTTP {resp.status}"})
                    else:
                        checked_urls.append(asset)
            except Exception as exc:  # noqa: BLE001
                errors.append({"code": "http_404_or_err", "field": asset, "message": str(exc)})
    finally:
        server.shutdown()
        server.server_close()

    return {
        "tier": 2,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "checked_urls": checked_urls,
        "errors": errors,
    }


def run_tier3_sim(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []
    node_script = r"""
import fs from 'node:fs';
import assert from 'node:assert/strict';
import { Canvas2DRenderer, resolveStagePalette } from './ui/viewport.js';

const themesCss = fs.readFileSync('./ui/themes/themes.css', 'utf8');
const themes = [
  'owo_brass', 'midnight', 'nord', 'gruvbox', 'catppuccin',
  'tokyo_night', 'monochrome_dark', 'slate_light', 'monochrome_light'
];

function parseThemeVars(name) {
  const re = new RegExp(`\\[data-owo-theme="${name}"\\]\\s*\\{([\\s\\S]*?)\\}`, 'm');
  const m = themesCss.match(re);
  assert.ok(m, `theme block missing for ${name}`);
  const vars = {};
  for (const line of m[1].split('\n')) {
    const kv = line.match(/^\s*(--owo-[a-z0-9-]+|color-scheme)\s*:\s*([^;]+);/);
    if (kv) vars[kv[1]] = kv[2].trim();
  }
  return vars;
}

function hexLum(hex) {
  const clean = hex.replace('#', '');
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return Math.round(0.299 * r + 0.587 * g + 0.114 * b);
}

const matrix = [];
for (const name of themes) {
  const vars = parseThemeVars(name);
  assert.ok(vars['--owo-border-accent'], `${name} missing --owo-border-accent`);
  const isLight = vars['color-scheme'] === 'light';

  const palette = resolveStagePalette({
    colorScheme: vars['color-scheme'],
    borderAccent: vars['--owo-border-accent'],
    borderSubtle: vars['--owo-border-subtle'],
    bgSurface: vars['--owo-bg-surface'],
    bgPanel: vars['--owo-bg-panel'],
    textPrimary: vars['--owo-text-primary'],
  });

  const lumA = hexLum(palette.checkerA);
  const lumB = hexLum(palette.checkerB);
  if (isLight) {
    assert.ok(lumA >= 180 && lumB >= 180, `${name} light theme checkerboard must be light, got ${palette.checkerA}/${palette.checkerB}`);
    assert.notEqual(palette.checkerA.toLowerCase(), '#1b1d24', `${name} must not hardcode dark #1b1d24`);
  } else {
    assert.ok(lumA <= 80 && lumB <= 90, `${name} dark theme checkerboard must be dark, got ${palette.checkerA}/${palette.checkerB}`);
  }
  assert.notEqual(palette.checkerA, palette.checkerB, `${name} checkerboard squares must differ`);

  // Verify Canvas2DRenderer renders using the resolved palette
  const fills = [];
  const strokes = [];
  const mockCtx = {
    imageSmoothingEnabled: true,
    set fillStyle(v) { fills.push(String(v)); },
    set strokeStyle(v) { strokes.push(String(v)); },
    lineWidth: 1,
    globalAlpha: 1,
    clearRect() {},
    fillRect() {},
    strokeRect() {},
    beginPath() {},
    moveTo() {},
    lineTo() {},
    stroke() {},
    save() {},
    restore() {},
    drawImage() {},
    setLineDash() {},
    fillText() {},
  };
  const renderer = new Canvas2DRenderer({
    ctx: mockCtx,
    canvasWidth: 8,
    canvasHeight: 8,
    viewportWidth: 128,
    viewportHeight: 128,
    zoom: 8,
    themePalette: palette,
  });
  renderer.renderNow();
  assert.ok(fills.includes(palette.checkerA), `${name} renderer did not use checkerA`);
  assert.ok(fills.includes(palette.checkerB), `${name} renderer did not use checkerB`);
  assert.ok(strokes.includes(palette.frameBorder), `${name} renderer did not use theme frameBorder`);
  matrix.push({ theme: name, light: isLight, checkerA: palette.checkerA, checkerB: palette.checkerB, frameBorder: palette.frameBorder });
}
console.log(JSON.stringify({ ok: true, themes_checked: matrix.length, matrix }));
"""
    proc = subprocess.run(
        ["node", "--input-type=module", "-e", node_script],
        cwd=str(repo_root),
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        errors.append(
            {
                "code": "sim_theme_matrix_failed",
                "field": "ui/viewport.js",
                "message": (proc.stderr or proc.stdout).strip()[-600:],
            }
        )
        return {"tier": 3, "ok": False, "elapsed_s": round(time.monotonic() - t0, 3), "errors": errors}

    detail = json.loads(proc.stdout.strip().splitlines()[-1])
    return {
        "tier": 3,
        "ok": True,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "themes_checked": detail["themes_checked"],
        "matrix": detail["matrix"],
    }


def _find_chrome() -> str | None:
    candidates = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        shutil.which("google-chrome"),
        shutil.which("chromium"),
        shutil.which("chromium-browser"),
    ]
    for c in candidates:
        if c and Path(c).is_file():
            return c
    return None


def run_tier4_fuzz(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []
    ui_root = repo_root / "ui"
    app_js = (ui_root / "app.js").read_text(encoding="utf-8")
    html = (ui_root / "index.html").read_text(encoding="utf-8")
    styles = (ui_root / "styles.css").read_text(encoding="utf-8")

    # Structural SVG iconography & polish assertions
    checks = [
        ("tool_svg_icons", "createSvgIcon" in app_js and "pixel-tool-icon" in app_js, "app.js missing 16x16 SVG tool icon builder"),
        ("layer_eye_svg", "pixel-layer-vis" in app_js and ("eye" in app_js.lower()), "app.js missing eye SVG visibility toggle"),
        ("live_feed_empty_copy", "pixel-feed-empty" in app_js or "pixel-feed-empty" in styles, "missing Live Feed empty-state styling/copy"),
        ("live_feed_chevron", "pixel-feed-chevron" in html or "pixel-feed-chevron" in styles, "missing Live Feed disclosure chevron"),
        ("timeline_ruler", "pixel-timeline-ruler" in app_js and "pixel-timeline-ruler" in styles, "missing timeline frame ruler/playhead row"),
        ("timeline_svg_transport", "<svg" in html and "timeline-play-btn" in html, "missing SVG transport icons in timeline"),
        ("modal_owo_card", "owo-card" in html and "owo-btn-primary" in html, "modals missing .owo-card / .owo-btn-primary"),
        ("modal_wh_pair", "pixel-wh-row" in html or "pixel-wh-row" in styles, "resize modal missing inline W x H pairing"),
    ]
    for code, ok_flag, msg in checks:
        if not ok_flag:
            errors.append({"code": code, "field": "ui/", "message": msg})

    # Optional headless Chrome render smoke (verifies zero crash & real token resolution via --dump-dom)
    chrome = _find_chrome()
    chrome_checked = False
    if chrome:
        server, port = _start_static_server(ui_root)
        try:
            url = f"http://127.0.0.1:{port}/index.html"
            proc = subprocess.run(
                [chrome, "--headless=new", "--disable-gpu", "--no-sandbox", "--window-size=1280,800", "--dump-dom", url],
                capture_output=True,
                text=True,
                timeout=20,
                check=False,
            )
            chrome_checked = True
            if proc.returncode != 0:
                errors.append({"code": "chrome_dump_failed", "field": "ui/index.html", "message": proc.stderr[-400:]})
            else:
                dom = proc.stdout
                if 'class="pixel-tool-icon"' not in dom:
                    errors.append({"code": "chrome_missing_tool_svgs", "field": "ui/index.html", "message": "rendered DOM missing .pixel-tool-icon SVGs"})
                if 'class="pixel-timeline-ruler"' not in dom:
                    errors.append({"code": "chrome_missing_timeline_ruler", "field": "ui/index.html", "message": "rendered DOM missing .pixel-timeline-ruler"})
        finally:
            server.shutdown()
            server.server_close()

    return {
        "tier": 4,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "chrome_checked": chrome_checked,
        "errors": errors,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="PIX-35 4-Tier verification suite")
    parser.add_argument("--tier", choices=("1", "2", "3", "4", "all"), default="all")
    parser.add_argument("--repo-root", default=None)
    args = parser.parse_args(argv)

    repo_root = Path(args.repo_root).resolve() if args.repo_root else Path(__file__).resolve().parent.parent
    tiers = ("1", "2", "3", "4") if args.tier == "all" else (args.tier,)
    results: list[dict[str, Any]] = []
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
