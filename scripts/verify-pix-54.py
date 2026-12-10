#!/usr/bin/env python3
"""PIX-54 4-Tier verification suite for OwO Pixel UI standardization (#54).

Tiers:
- Tier 1 (Unit): .owo-spec parity, HTML/CSS invariants, Node unit tests for
  resolveStagePalette symmetryGuide, color-scheme sync, 6-state pill transitions,
  layer row lock+eye-only controls, and Pan cursor dataset attributes.
- Tier 2 (Integration): Headless Chrome CDP assertions at 1440x900, 1024x768,
  and 860x768 across owo_brass, slate_light, and monochrome_light (topbar
  overflow, top-right product badge, self-hosted fonts under strict CSP, fold
  visibility, >=65% canvas width, >=24px hit targets, WCAG AA contrast).
- Tier 3 (Simulation): End-to-end scripted session across all 9 OwO themes,
  symmetry guides, Noise & CLUT collapse/expand, Pan tool, layer hide/unhide,
  12+ frames, and cel linking via #timeline-link-source-select.
- Tier 4 (Agent Fuzzing): Fresh 1440x900 and 1024x768 dark/light screenshots +
  adversarial Tab focus-ring audit, narrow split-pane resize stress, and long
  layer/tag name stress tests.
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
from pathlib import Path
from typing import Any

STRICT_CSP = (
    "default-src 'self'; script-src 'self'; style-src 'self'; "
    "img-src 'self' data:; font-src 'self'; connect-src 'self'; "
    "object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
)


class _QuietCspHandler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self) -> None:
        if self.path.startswith("/api/pixel/events"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            try:
                self.wfile.write(b": connected\n\n")
                self.wfile.flush()
            except OSError:
                pass
            return
        super().do_GET()

    def end_headers(self) -> None:
        self.send_header("Content-Security-Policy", STRICT_CSP)
        self.send_header("Cache-Control", "no-store")
        super().end_headers()

    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
        return


def _start_static_server(ui_root: Path) -> tuple[socketserver.TCPServer, int]:
    handler = functools.partial(_QuietCspHandler, directory=str(ui_root))
    socketserver.TCPServer.allow_reuse_address = True
    server = socketserver.TCPServer(("127.0.0.1", 0), handler)
    port = int(server.server_address[1])
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, port


def _find_chrome() -> str | None:
    candidates = [
        os.environ.get("OWO_CHROME_BIN", ""),
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        shutil.which("google-chrome") or "",
        shutil.which("chromium") or "",
        shutil.which("chromium-browser") or "",
    ]
    for cand in candidates:
        if cand and os.path.isfile(cand) and os.access(cand, os.X_OK):
            return cand
    return None


def _run_node(script: str, cwd: Path, args: list[str] | None = None, timeout: int = 90) -> dict[str, Any]:
    node = shutil.which("node")
    if not node:
        return {"ok": False, "error": "node not found on PATH"}
    cmd = [node, "--input-type=module", "-e", script, "--"] + (args or [])
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        capture_output=True,
        text=True,
        timeout=timeout,
        check=False,
    )
    if proc.returncode != 0:
        return {
            "ok": False,
            "returncode": proc.returncode,
            "stdout": proc.stdout[-1200:],
            "stderr": proc.stderr[-1200:],
        }
    try:
        return json.loads(proc.stdout.strip().splitlines()[-1])
    except Exception as exc:  # noqa: BLE001
        return {
            "ok": False,
            "error": f"failed to parse node JSON output: {exc}",
            "stdout": proc.stdout[-1200:],
            "stderr": proc.stderr[-1200:],
        }


def run_tier1_unit(repo_root: Path) -> dict[str, Any]:
    t0 = time.monotonic()
    errors: list[dict[str, str]] = []

    ui_root = repo_root / "ui"

    # 1. Parity against .owo-spec/
    parity_pairs = [
        ("ui/ui-kit/owo-ui.css", ".owo-spec/ui-kit/owo-ui.css"),
        ("ui/ui-kit/owo-ui.js", ".owo-spec/ui-kit/owo-ui.js"),
        ("ui/tokens/tokens.css", ".owo-spec/tokens/tokens.css"),
        ("ui/themes/themes.css", ".owo-spec/themes/themes.css"),
        ("ui/ui-kit/fonts/sub-SpaceGrotesk-700.woff2", ".owo-spec/ui-kit/fonts/sub-SpaceGrotesk-700.woff2"),
        ("ui/ui-kit/fonts/sub-JetBrainsMono-400.woff2", ".owo-spec/ui-kit/fonts/sub-JetBrainsMono-400.woff2"),
        ("ui/ui-kit/fonts/OFL-SpaceGrotesk.txt", ".owo-spec/ui-kit/fonts/OFL-SpaceGrotesk.txt"),
        ("ui/ui-kit/fonts/OFL-JetBrainsMono.txt", ".owo-spec/ui-kit/fonts/OFL-JetBrainsMono.txt"),
    ]
    for ui_rel, spec_rel in parity_pairs:
        ui_p = repo_root / ui_rel
        spec_p = repo_root / spec_rel
        if not spec_p.is_file():
            errors.append({"code": "missing_spec_file", "field": spec_rel, "message": f"missing {spec_rel}"})
        elif not ui_p.is_file():
            errors.append({"code": "missing_ui_file", "field": ui_rel, "message": f"missing {ui_rel}"})
        elif ui_p.read_bytes() != spec_p.read_bytes():
            errors.append({"code": "spec_parity_mismatch", "field": ui_rel, "message": f"{ui_rel} differs from {spec_rel}"})

    # 2. Static HTML & CSS invariants
    html = (ui_root / "index.html").read_text(encoding="utf-8")
    css = (ui_root / "styles.css").read_text(encoding="utf-8")

    html_checks = [
        ("surface_attr", 'data-owo-surface="pixel"' in html and 'data-owo-theme="owo_brass"' in html,
         '<html> must declare data-owo-surface="pixel" and data-owo-theme="owo_brass"'),
        ("no_status_badge", 'id="status-badge"' not in html,
         '#status-badge ("Canvas2D · Strict CSP") must be removed'),
        ("product_badge_in_actions", "owo-product-badge" in html,
         "canonical .owo-product-badge must be present in ui/index.html"),
        ("grid_badge_in_hud", bool(re.search(r'<footer class="pixel-hud[^>]*>.*?id="grid-badge".*?</footer>', html, re.DOTALL)),
         "#grid-badge must be relocated inside footer.pixel-hud"),
        ("procgen_collapsible", 'id="procgen-toggle"' in html and 'aria-expanded="false"' in html,
         "Noise & CLUT dock must have #procgen-toggle collapsed by default (aria-expanded='false')"),
        ("link_source_label", bool(re.search(r'<label[^>]*for="timeline-link-source-select"[^>]*>\s*Src\s*</label>', html)),
         "#timeline-link-source-select must have a visible Src <label>"),
    ]
    for code, ok_flag, msg in html_checks:
        if not ok_flag:
            errors.append({"code": code, "field": "ui/index.html", "message": msg})

    css_checks = [
        ("no_hardcoded_white_inset", "rgba(255, 255, 255, 0.04)" not in css,
         "replace hardcoded rgba(255, 255, 255, 0.04) with var(--owo-hairline)"),
        ("satin_brass_active", "var(--owo-accent-primary" in css,
         "active states must use var(--owo-accent-primary)"),
        ("dual_swatch_ring", '.pixel-swatch[aria-selected="true"][data-secondary="true"]' in css,
         "missing dual FG+BG swatch selector .pixel-swatch[aria-selected='true'][data-secondary='true']"),
        ("pan_cursor_css", 'data-tool="pan"' in css and 'data-panning="true"' in css,
         "missing Pan tool grab/grabbing cursor CSS rules"),
        ("responsive_1120", "@media (max-width: 1120px)" in css,
         "missing @media (max-width: 1120px) responsive breakpoint"),
        ("no_outline_none", "outline: none" not in css,
         "ui/styles.css must never suppress :focus-visible with outline: none (BRAND-KIT.md)"),
        ("responsive_860", "@media (max-width: 860px)" in css,
         "missing @media (max-width: 860px) responsive breakpoint"),
    ]
    for code, ok_flag, msg in css_checks:
        if not ok_flag:
            errors.append({"code": code, "field": "ui/styles.css", "message": msg})

    # 3. Node unit tests for viewport.js symmetryGuide, pill state mapping, color-scheme sync, layer row buttons
    node_test = r"""
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { resolveStagePalette } from './ui/viewport.js';

const dark = resolveStagePalette({ colorScheme: 'dark' });
const light = resolveStagePalette({ colorScheme: 'light' });
assert.equal(dark.symmetryGuide, 'rgba(141, 180, 255, 0.78)', 'dark symmetryGuide mismatch');
assert.equal(light.symmetryGuide, 'rgba(37, 99, 235, 0.72)', 'light symmetryGuide mismatch');
assert.notEqual(dark.symmetryGuide, light.symmetryGuide, 'symmetryGuide must differ by theme');

const viewportSrc = fs.readFileSync('./ui/viewport.js', 'utf8');
assert.ok(viewportSrc.includes('pal.symmetryGuide'), '_drawSymmetryGuides must use pal.symmetryGuide from themePalette');

const appSrc = fs.readFileSync('./ui/app.js', 'utf8');
assert.ok(appSrc.includes('owo-pill--working') && appSrc.includes('owo-pill--idle') && appSrc.includes('owo-pill--happy') && appSrc.includes('owo-pill--alert'), 'missing 6-state pill class transitions in ui/app.js');
assert.ok(!appSrc.includes('upBtn.dataset.action = "up"') && !appSrc.includes('downBtn.dataset.action = "down"') && !appSrc.includes('delBtn.dataset.action = "delete"'), 'duplicate per-row layer up/down/delete buttons must be removed');
assert.ok(appSrc.includes('canvas.dataset.tool') && appSrc.includes('canvas.dataset.panning'), 'Pan tool must toggle canvas.dataset.tool and canvas.dataset.panning');

// Verify owo-ui.js applyTheme updates <meta name="color-scheme">
let metaContent = 'dark';
const fakeMeta = { setAttribute(k, v) { if (k === 'content') metaContent = v; } };
const fakeDoc = {
  documentElement: {
    dataset: { owoTheme: 'owo_brass' },
    dispatchEvent() {},
  },
  querySelector(sel) { return sel === 'meta[name="color-scheme"]' ? fakeMeta : null; },
};
globalThis.document = fakeDoc;
const owoUiSrc = fs.readFileSync('./ui/ui-kit/owo-ui.js', 'utf8');
new Function('window', owoUiSrc)(globalThis);
globalThis.OwOUI.applyTheme('slate_light');
assert.equal(metaContent, 'light', 'slate_light must set color-scheme=light');
globalThis.OwOUI.applyTheme('monochrome_light');
assert.equal(metaContent, 'light', 'monochrome_light must set color-scheme=light');
globalThis.OwOUI.applyTheme('owo_brass');
assert.equal(metaContent, 'dark', 'owo_brass must set color-scheme=dark');

console.log(JSON.stringify({ ok: true, checks: 7 }));
"""
    res = _run_node(node_test, repo_root)
    if not res.get("ok"):
        errors.append({"code": "node_unit_failed", "field": "ui/", "message": json.dumps(res)[:600]})

    return {
        "tier": 1,
        "ok": len(errors) == 0,
        "elapsed_s": round(time.monotonic() - t0, 3),
        "errors": errors,
    }


CDP_DRIVER_JS = r"""
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const mode = process.argv[1];
const chromeBin = process.argv[2];
const baseUrl = process.argv[3];
const shotsDir = process.argv[4] || '';

const userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'owo-pix54-chrome-'));
const chrome = spawn(
  chromeBin,
  [
    '--headless=new',
    '--disable-gpu',
    '--no-sandbox',
    '--remote-debugging-port=0',
    `--user-data-dir=${userDataDir}`,
    '--window-size=1440,900',
    'about:blank',
  ],
  { stdio: ['ignore', 'pipe', 'pipe'] }
);

let stderrBuf = '';
const wsUrl = await new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error(`Chrome CDP timeout: ${stderrBuf.slice(-400)}`)), 20000);
  chrome.stderr.on('data', (chunk) => {
    stderrBuf += chunk.toString();
    const m = stderrBuf.match(/DevTools listening on (ws:\/\/[^\s]+)/);
    if (m) {
      clearTimeout(timer);
      resolve(m[1]);
    }
  });
  chrome.on('exit', (code) => {
    clearTimeout(timer);
    reject(new Error(`Chrome exited early (${code}): ${stderrBuf.slice(-400)}`));
  });
});

// Connect to first page target
const portMatch = wsUrl.match(/127\.0\.0\.1:(\d+)/);
const dbgPort = portMatch[1];
const targets = await (await fetch(`http://127.0.0.1:${dbgPort}/json/list`)).json();
const pageTarget = targets.find((t) => t.type === 'page') || targets[0];
const ws = new WebSocket(pageTarget.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
  ws.addEventListener('open', resolve, { once: true });
  ws.addEventListener('error', reject, { once: true });
});

let nextId = 1;
const pending = new Map();
const consoleErrors = [];
const failedRequests = [];
const externalRequests = [];
const originHost = new URL(baseUrl).origin;

ws.addEventListener('message', (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && pending.has(msg.id)) {
    const { resolve, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
    else resolve(msg.result);
    return;
  }
  if (msg.method === 'Runtime.exceptionThrown') {
    consoleErrors.push(msg.params?.exceptionDetails?.text || 'exceptionThrown');
  } else if (msg.method === 'Log.entryAdded' && msg.params?.entry?.level === 'error') {
    consoleErrors.push(msg.params.entry.text || 'log error');
  } else if (msg.method === 'Network.responseReceived' && msg.params?.response?.status >= 400) {
    failedRequests.push(`${msg.params.response.status} ${msg.params.response.url}`);
  } else if (msg.method === 'Network.loadingFailed') {
    failedRequests.push(msg.params?.errorText || 'loadingFailed');
  } else if (msg.method === 'Network.requestWillBeSent') {
    const reqUrl = msg.params?.request?.url || '';
    if (reqUrl.startsWith('http://') || reqUrl.startsWith('https://')) {
      if (!reqUrl.startsWith(originHost)) {
        externalRequests.push(reqUrl);
      }
    }
  }
});

function cdp(method, params = {}) {
  const id = nextId++;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
}

async function evalJs(expression) {
  const res = await cdp('Runtime.evaluate', {
    expression,
    awaitPromise: true,
    returnByValue: true,
  });
  if (res.exceptionDetails) {
    throw new Error(res.exceptionDetails.exception?.description || res.exceptionDetails.text || JSON.stringify(res.exceptionDetails));
  }
  return res.result?.value;
}

async function setViewport(width, height) {
  await cdp('Emulation.setDeviceMetricsOverride', {
    width,
    height,
    deviceScaleFactor: 1,
    mobile: false,
  });
  await evalJs('new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))');
}

async function loadPage() {
  await cdp('Page.enable');
  await cdp('Runtime.enable');
  await cdp('Log.enable');
  await cdp('Network.enable');
  const loaded = new Promise((resolve) => {
    const onMsg = (ev) => {
      const m = JSON.parse(ev.data);
      if (m.method === 'Page.loadEventFired') {
        ws.removeEventListener('message', onMsg);
        resolve();
      }
    };
    ws.addEventListener('message', onMsg);
  });
  await cdp('Page.navigate', { url: baseUrl });
  await loaded;
  await evalJs('document.fonts.ready.then(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))');
}

async function setTheme(preset) {
  await evalJs(`(() => {
    const sel = document.getElementById('theme-select');
    sel.value = ${JSON.stringify(preset)};
    sel.dispatchEvent(new Event('change', { bubbles: true }));
    return new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  })()`);
}

async function screenshot(fileName) {
  if (!shotsDir) return null;
  const { data } = await cdp('Page.captureScreenshot', { format: 'png' });
  const outPath = path.join(shotsDir, fileName);
  fs.writeFileSync(outPath, Buffer.from(data, 'base64'));
  return outPath;
}

const errors = [];
const report = {};

try {
  await setViewport(1440, 900);
  await loadPage();

  if (mode === 'tier2') {
    const viewports = [
      [1440, 900],
      [1024, 768],
      [860, 768],
    ];
    const themes = ['owo_brass', 'slate_light', 'monochrome_light'];

    // Check fonts loaded under strict CSP
    const fontInfo = await evalJs(`(async () => {
      await document.fonts.ready;
      const loaded = [];
      for (const f of document.fonts) {
        if (f.status === 'loaded') loaded.push({ family: f.family.replace(/["']/g, ''), weight: String(f.weight) });
      }
      return loaded;
    })()`);
    report.fonts = fontInfo;
    if (!fontInfo.some((f) => f.family === 'Space Grotesk' && f.weight === '700')) {
      errors.push({ code: 'font_space_grotesk_not_loaded', message: `Space Grotesk 700 not loaded: ${JSON.stringify(fontInfo)}` });
    }
    if (!fontInfo.some((f) => f.family === 'JetBrains Mono' && f.weight === '400')) {
      errors.push({ code: 'font_jetbrains_mono_not_loaded', message: `JetBrains Mono 400 not loaded: ${JSON.stringify(fontInfo)}` });
    }

    for (const theme of themes) {
      await setTheme(theme);
      for (const [w, h] of viewports) {
        await setViewport(w, h);
        const metrics = await evalJs(`(() => {
          function parseRgb(str) {
            const m = String(str || '').match(/rgba?\\(\\s*([\\d.]+)[,\\s]+([\\d.]+)[,\\s]+([\\d.]+)(?:[,/\\s]+([\\d.]+))?\\s*\\)/);
            if (!m) return null;
            return { r: Number(m[1]), g: Number(m[2]), b: Number(m[3]), a: m[4] === undefined ? 1 : Number(m[4]) };
          }
          function blend(fg, bg) {
            const a = fg.a;
            return { r: fg.r * a + bg.r * (1 - a), g: fg.g * a + bg.g * (1 - a), b: fg.b * a + bg.b * (1 - a), a: 1 };
          }
          function effectiveBg(el) {
            const chain = [];
            let cur = el;
            while (cur && cur.nodeType === 1) {
              const bg = parseRgb(getComputedStyle(cur).backgroundColor);
              if (bg && bg.a > 0) chain.push(bg);
              cur = cur.parentElement;
            }
            let acc = { r: 16, g: 17, b: 19, a: 1 };
            for (let i = chain.length - 1; i >= 0; i--) acc = blend(chain[i], acc);
            return acc;
          }
          function relLum(c) {
            const ch = [c.r, c.g, c.b].map((v) => {
              const s = v / 255;
              return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
            });
            return 0.2126 * ch[0] + 0.7152 * ch[1] + 0.0722 * ch[2];
          }
          function contrast(el) {
            if (!el) return null;
            const fg = parseRgb(getComputedStyle(el).color);
            if (!fg) return null;
            const bg = effectiveBg(el);
            const c = blend(fg, bg);
            const l1 = relLum(c), l2 = relLum(bg);
            return Number(((Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05)).toFixed(2));
          }

          const topbar = document.querySelector('header.owo-topbar');
          const actions = document.querySelector('.owo-topbar-actions');
          const badge = document.querySelector('.owo-product-badge');
          const badgeRect = badge ? badge.getBoundingClientRect() : null;
          const actionsRect = actions ? actions.getBoundingClientRect() : null;
          const stage = document.querySelector('.pixel-stage');
          const stageRect = stage ? stage.getBoundingClientRect() : null;
          const feedDock = document.getElementById('agent-feed-dock');
          const feedRect = feedDock ? feedDock.getBoundingClientRect() : null;
          const procgenToggle = document.getElementById('procgen-toggle');

          // Topbar control heights
          const ctrlHeights = Array.from(document.querySelectorAll('.pixel-history-group, .pixel-zoom-group, .pixel-topbar-btn, .pixel-topbar .pixel-select, .pixel-topbar .owo-product-badge'))
            .filter((el) => getComputedStyle(el).display !== 'none')
            .map((el) => ({ id: el.id || el.className, h: Math.round(el.getBoundingClientRect().height) }));
          const pillHeights = Array.from(document.querySelectorAll('.pixel-topbar .owo-pill'))
            .filter((el) => getComputedStyle(el).display !== 'none')
            .map((el) => ({ id: el.id || el.className, h: Math.round(el.getBoundingClientRect().height) }));

          // Hit targets on layer buttons
          const layerBtns = Array.from(document.querySelectorAll('.pixel-layer-vis, .pixel-layer-action-btn')).map((el) => {
            const r = el.getBoundingClientRect();
            return { action: el.dataset.action, w: Math.round(r.width), h: Math.round(r.height) };
          });
          const rulerCell = document.querySelector('.pixel-ruler-cell');
          const rulerH = rulerCell ? Math.round(rulerCell.getBoundingClientRect().height) : 0;

          // Contrast checks
          const statusEl = document.getElementById('export-status');
          const prevTone = statusEl ? statusEl.dataset.tone : null;
          if (statusEl) statusEl.dataset.tone = 'ok';
          const okContrast = contrast(statusEl);
          if (statusEl && prevTone !== null) statusEl.dataset.tone = prevTone;

          const fieldLabelContrast = contrast(document.querySelector('.pixel-field-label'));
          const rulerContrast = contrast(rulerCell);
          const hudContrast = contrast(document.querySelector('.pixel-hud'));

          return {
            topbarScrollW: topbar.scrollWidth,
            topbarClientW: topbar.clientWidth,
            badgeRight: badgeRect ? Math.round(badgeRect.right) : 0,
            badgeIsRightmost: Boolean(badge && actions && actions.lastElementChild === badge),
            stageWidthPct: stageRect ? Number(((stageRect.width / window.innerWidth) * 100).toFixed(1)) : 0,
            feedTop: feedRect ? Math.round(feedRect.top) : 9999,
            procgenExpanded: procgenToggle ? procgenToggle.getAttribute('aria-expanded') : null,
            ctrlHeights,
            pillHeights,
            layerBtns,
            rulerH,
            metaColorScheme: document.querySelector('meta[name="color-scheme"]')?.getAttribute('content'),
            contrast: { fieldLabelContrast, rulerContrast, okContrast, hudContrast },
          };
        })()`);

        report[`${theme}_${w}x${h}`] = metrics;

        if (metrics.topbarScrollW > metrics.topbarClientW) {
          errors.push({ code: 'topbar_overflow', message: `${theme} ${w}x${h}: scrollWidth ${metrics.topbarScrollW} > clientWidth ${metrics.topbarClientW}` });
        }
        if (!metrics.badgeIsRightmost || metrics.badgeRight > w + 1) {
          errors.push({ code: 'product_badge_position', message: `${theme} ${w}x${h}: badge not rightmost or clipped (${JSON.stringify(metrics)})` });
        }
        if (w <= 1024 && metrics.stageWidthPct < 65) {
          errors.push({ code: 'canvas_width_under_65pct', message: `${theme} ${w}x${h}: stageWidthPct=${metrics.stageWidthPct}% < 65%` });
        }
        if (h === 900 && metrics.feedTop >= 860) {
          errors.push({ code: 'live_feed_below_fold', message: `${theme} ${w}x${h}: #agent-feed-dock top=${metrics.feedTop}px >= 860px` });
        }
        if (metrics.procgenExpanded !== 'false') {
          errors.push({ code: 'procgen_not_collapsed_default', message: `Noise & CLUT aria-expanded=${metrics.procgenExpanded}` });
        }
        for (const c of metrics.ctrlHeights) {
          if (Math.abs(c.h - 28) > 1) {
            errors.push({ code: 'topbar_ctrl_height', message: `${theme} ${w}x${h}: ${c.id} height=${c.h}px (expected 28px)` });
          }
        }
        for (const p of metrics.pillHeights) {
          if (Math.abs(p.h - 24) > 1) {
            errors.push({ code: 'topbar_pill_height', message: `${theme} ${w}x${h}: ${p.id} height=${p.h}px (expected 24px)` });
          }
        }
        for (const b of metrics.layerBtns) {
          if (b.w < 24 || b.h < 24) {
            errors.push({ code: 'hit_target_too_small', message: `${theme} ${w}x${h}: layer btn ${b.action} is ${b.w}x${b.h} (<24px)` });
          }
        }
        if (metrics.rulerH < 22) {
          errors.push({ code: 'ruler_height_small', message: `${theme} ${w}x${h}: ruler cell height=${metrics.rulerH}px (<22px)` });
        }
        const expectedScheme = (theme === 'slate_light' || theme === 'monochrome_light') ? 'light' : 'dark';
        if (metrics.metaColorScheme !== expectedScheme) {
          errors.push({ code: 'meta_color_scheme_mismatch', message: `${theme}: expected ${expectedScheme}, got ${metrics.metaColorScheme}` });
        }
        for (const [k, val] of Object.entries(metrics.contrast)) {
          if (val !== null && val < 4.5) {
            errors.push({ code: 'wcag_aa_contrast_fail', message: `${theme} ${w}x${h}: ${k}=${val} < 4.5` });
          }
        }
      }
    }
  } else if (mode === 'tier3') {
    const allThemes = [
      'owo_brass', 'midnight', 'nord', 'gruvbox', 'catppuccin',
      'tokyo_night', 'monochrome_dark', 'slate_light', 'monochrome_light',
    ];
    for (const theme of allThemes) {
      await setTheme(theme);
      const check = await evalJs(`(() => ({
        theme: document.documentElement.dataset.owoTheme,
        scheme: document.querySelector('meta[name="color-scheme"]')?.getAttribute('content'),
        guide: globalThis.__owoPixelShell.renderer.themePalette.symmetryGuide,
      }))()`);
      const isLight = theme === 'slate_light' || theme === 'monochrome_light';
      if (check.scheme !== (isLight ? 'light' : 'dark')) {
        errors.push({ code: 'sim_theme_scheme', message: `${theme}: scheme=${check.scheme}` });
      }
      if (isLight && check.guide !== 'rgba(37, 99, 235, 0.72)') {
        errors.push({ code: 'sim_light_guide', message: `${theme}: guide=${check.guide}` });
      }
      if (!isLight && check.guide !== 'rgba(141, 180, 255, 0.78)') {
        errors.push({ code: 'sim_dark_guide', message: `${theme}: guide=${check.guide}` });
      }
    }

    await setTheme('owo_brass');
    const simResult = await evalJs(`(async () => {
      const out = {};
      // 1. Toggle symmetry guides
      const sym = document.getElementById('symmetry-select');
      sym.value = 'quad';
      sym.dispatchEvent(new Event('change', { bubbles: true }));
      out.mirrorMode = globalThis.__owoPixelShell.renderer.mirrorMode;

      // 2. Expand & collapse Noise & CLUT
      const pt = document.getElementById('procgen-toggle');
      const pb = document.getElementById('procgen-body');
      pt.click();
      out.procgenExpandedAfterClick = pt.getAttribute('aria-expanded');
      out.procgenHiddenAfterClick = pb.hidden;
      pt.click();
      out.procgenCollapsedAgain = pb.hidden;

      // 3. Pan tool ('H')
      const panBtn = document.querySelector('.pixel-tool-btn[data-tool="pan"]');
      panBtn.click();
      const canvas = document.getElementById('pixel-canvas');
      const rect = canvas.getBoundingClientRect();
      out.panToolAttr = canvas.dataset.tool;
      out.panCursor = getComputedStyle(canvas).cursor;
      out.canvasCenter = { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };

      // 4. Hide/unhide layer — eye toggle stays full opacity while layer name dims
      const visBtn = document.querySelector('.pixel-layer-vis');
      visBtn.click();
      const layerItem = document.querySelector('.pixel-layer-item');
      const layerName = layerItem.querySelector('.pixel-layer-name');
      const eyeAfter = layerItem.querySelector('.pixel-layer-vis');
      out.hiddenItemOpacity = Number(getComputedStyle(layerItem).opacity);
      out.hiddenNameOpacity = Number(getComputedStyle(layerName).opacity);
      out.hiddenEyeOpacity = Number(getComputedStyle(eyeAfter).opacity);
      eyeAfter.click();

      // 5. Add 12 frames & link cel via #timeline-link-source-select
      const addFrameBtn = document.getElementById('timeline-add-frame-btn');
      for (let i = 0; i < 12; i++) addFrameBtn.click();
      out.frameCount = globalThis.__owoPixelShell.timeline.frames.length;
      const linkSel = document.getElementById('timeline-link-source-select');
      const linkBtn = document.getElementById('timeline-link-cel-btn');
      linkSel.value = '0';
      linkSel.dispatchEvent(new Event('change', { bubbles: true }));
      linkBtn.click();
      out.linkPressed = linkBtn.getAttribute('aria-pressed');

      const timelineDock = document.getElementById('timeline-dock');
      const timelineGrid = document.getElementById('timeline-grid');
      out.timelineDockH = Math.round(timelineDock.getBoundingClientRect().height);
      out.timelineGridH = Math.round(timelineGrid.getBoundingClientRect().height);
      return out;
    })()`);
    report.simulation = simResult;

    // Perform real CDP mouse drag for Pan tool
    const cx = simResult.canvasCenter.x;
    const cy = simResult.canvasCenter.y;
    await cdp('Input.dispatchMouseEvent', { type: 'mousePressed', x: cx, y: cy, button: 'left', clickCount: 1 });
    await cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x: cx + 20, y: cy + 15, button: 'left', buttons: 1 });
    const duringPan = await evalJs(`(() => {
      const c = document.getElementById('pixel-canvas');
      return { panning: c.dataset.panning, cursor: getComputedStyle(c).cursor };
    })()`);
    await cdp('Input.dispatchMouseEvent', { type: 'mouseReleased', x: cx + 20, y: cy + 15, button: 'left', clickCount: 1 });
    const afterPan = await evalJs(`document.getElementById('pixel-canvas').dataset.panning || ''`);
    simResult.panningDuringDrag = duringPan.panning;
    simResult.panCursorGrabbing = duringPan.cursor;
    simResult.panningAfterUp = afterPan;

    if (simResult.mirrorMode !== 'quad') errors.push({ code: 'sim_symmetry', message: 'symmetry mode failed' });
    if (simResult.procgenExpandedAfterClick !== 'true' || simResult.procgenHiddenAfterClick !== false || !simResult.procgenCollapsedAgain) {
      errors.push({ code: 'sim_procgen_toggle', message: `procgen toggle mismatch: ${JSON.stringify(simResult)}` });
    }
    if (simResult.panToolAttr !== 'pan' || simResult.panCursor !== 'grab' || simResult.panningDuringDrag !== 'true' || simResult.panCursorGrabbing !== 'grabbing' || simResult.panningAfterUp === 'true') {
      errors.push({ code: 'sim_pan_cursor', message: `pan cursor mismatch: ${JSON.stringify(simResult)}` });
    }
    if (simResult.hiddenEyeOpacity < 0.99 || simResult.hiddenNameOpacity > 0.6) {
      errors.push({ code: 'sim_hidden_layer_contrast', message: `hidden layer opacity mismatch: eye=${simResult.hiddenEyeOpacity}, name=${simResult.hiddenNameOpacity}` });
    }
    if (simResult.frameCount < 13 || simResult.linkPressed !== 'true' || simResult.timelineGridH < 40) {
      errors.push({ code: 'sim_timeline', message: `timeline sim mismatch: ${JSON.stringify(simResult)}` });
    }
  } else if (mode === 'tier4') {
    const shotList = [];
    for (const [theme, label] of [['owo_brass', 'dark'], ['slate_light', 'light']]) {
      await setTheme(theme);
      for (const [w, h] of [[1440, 900], [1024, 768]]) {
        await setViewport(w, h);
        const p = await screenshot(`pixel-${label}-${w}x${h}.png`);
        if (p) shotList.push(p);
      }
    }
    report.screenshots = shotList;

    // Adversarial keyboard Tab focus-visible audit & long layer/tag names + narrow split-pane stress
    await setTheme('owo_brass');
    await setViewport(860, 768);
    await evalJs(`(() => {
      const shell = globalThis.__owoPixelShell;
      shell.layerOps.addLayer('VeryLongAdversarialLayerNameThatShouldEllipsizeCleanly_0123456789');
      shell.timeline.addFrame();
      shell.timeline.addFrame();
      shell.timeline.addTag({ name: 'super_long_adversarial_animation_tag_name_0123456789', from: 0, to: 1, direction: 'forward' });
      shell.timelineOps.refreshTimelineView();
      document.querySelector('.pixel-swatch')?.focus();
    })()`);
    // Dispatch real Tab keypresses to trigger :focus-visible on scrollable grid buttons
    await cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
    await cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
    const fuzzRes = await evalJs(`(() => {
      const active = document.activeElement;
      const activeStyle = active ? getComputedStyle(active) : null;
      const tagBtn = document.querySelector('.pixel-tag-action-btn');
      const tagBtnRect = tagBtn ? tagBtn.getBoundingClientRect() : null;
      const toolLabel = document.querySelector('.pixel-tool-label');

      return {
        pageScrollW: document.documentElement.scrollWidth,
        pageClientW: document.documentElement.clientWidth,
        toolLabelHiddenAt860: toolLabel ? getComputedStyle(toolLabel).display === 'none' : false,
        tagBtnSize: tagBtnRect ? { w: Math.round(tagBtnRect.width), h: Math.round(tagBtnRect.height) } : null,
        tabFocusedClass: active?.className || '',
        tabOutlineStyle: activeStyle?.outlineStyle || 'none',
        tabOutlineOffset: activeStyle?.outlineOffset || '',
      };
    })()`);
    report.fuzz = fuzzRes;

    if (fuzzRes.pageScrollW > fuzzRes.pageClientW) {
      errors.push({ code: 'fuzz_horizontal_overflow', message: `page overflow at 860x768: ${fuzzRes.pageScrollW} > ${fuzzRes.pageClientW}` });
    }
    if (!fuzzRes.toolLabelHiddenAt860) {
      errors.push({ code: 'fuzz_860_icon_rail', message: '.pixel-tool-label should hide at <=860px' });
    }
    if (fuzzRes.tagBtnSize && (fuzzRes.tagBtnSize.w < 24 || fuzzRes.tagBtnSize.h < 24)) {
      errors.push({ code: 'fuzz_tag_btn_target', message: `tag action btn too small: ${JSON.stringify(fuzzRes.tagBtnSize)}` });
    }
    if (fuzzRes.tabOutlineStyle === 'none' || fuzzRes.tabOutlineOffset !== '-2px') {
      errors.push({ code: 'fuzz_tab_focus_ring', message: `Tab focus ring missing or clipped: ${JSON.stringify(fuzzRes)}` });
    }
  }

  if (consoleErrors.length > 0) {
    errors.push({ code: 'console_or_csp_errors', message: consoleErrors.slice(0, 5).join(' | ') });
  }
  if (failedRequests.length > 0) {
    errors.push({ code: 'failed_network_requests', message: failedRequests.slice(0, 5).join(' | ') });
  }
  if (externalRequests.length > 0) {
    errors.push({ code: 'external_network_requests', message: externalRequests.slice(0, 5).join(' | ') });
  }
} catch (err) {
  errors.push({ code: 'cdp_exception', message: String(err?.stack || err) });
} finally {
  try { ws.close(); } catch {}
  try { chrome.kill('SIGKILL'); } catch {}
  try { fs.rmSync(userDataDir, { recursive: true, force: true }); } catch {}
}

console.log(JSON.stringify({ ok: errors.length === 0, errors, report }));
"""


def _run_cdp_tier(repo_root: Path, tier: int, mode: str, shots_dir: Path | None = None) -> dict[str, Any]:
    t0 = time.monotonic()
    chrome = _find_chrome()
    if not chrome:
        return {
            "tier": tier,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 3),
            "errors": [{"code": "chrome_missing", "message": "Google Chrome / Chromium binary not found"}],
        }
    server, port = _start_static_server(repo_root / "ui")
    try:
        url = f"http://127.0.0.1:{port}/index.html"
        args = [mode, chrome, url, str(shots_dir) if shots_dir else ""]
        res = _run_node(CDP_DRIVER_JS, repo_root, args=args, timeout=120)
        return {
            "tier": tier,
            "ok": bool(res.get("ok")),
            "elapsed_s": round(time.monotonic() - t0, 3),
            "errors": res.get("errors", [] if res.get("ok") else [{"code": "cdp_run_failed", "message": json.dumps(res)[:600]}]),
            "report": res.get("report", {}),
        }
    finally:
        server.shutdown()
        server.server_close()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="PIX-54 4-Tier UI standardization verification suite")
    parser.add_argument("--tier", choices=("1", "2", "3", "4", "all"), default="all")
    parser.add_argument("--repo-root", default=None)
    parser.add_argument("--screenshots-dir", default=None)
    args = parser.parse_args(argv)

    repo_root = Path(args.repo_root).resolve() if args.repo_root else Path(__file__).resolve().parent.parent
    shots_dir: Path | None = None
    if args.screenshots_dir:
        shots_dir = Path(args.screenshots_dir).resolve()
        shots_dir.mkdir(parents=True, exist_ok=True)

    tiers = ("1", "2", "3", "4") if args.tier == "all" else (args.tier,)
    results: list[dict[str, Any]] = []
    for t in tiers:
        if t == "1":
            results.append(run_tier1_unit(repo_root))
        elif t == "2":
            results.append(_run_cdp_tier(repo_root, 2, "tier2"))
        elif t == "3":
            results.append(_run_cdp_tier(repo_root, 3, "tier3"))
        elif t == "4":
            results.append(_run_cdp_tier(repo_root, 4, "tier4", shots_dir=shots_dir))

    overall_ok = all(r["ok"] for r in results)
    summary = {"suite": "pix-54", "ok": overall_ok, "tiers": results}
    print(json.dumps(summary, indent=2))
    return 0 if overall_ok else 1


if __name__ == "__main__":
    sys.exit(main())
