import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  MAX_READ_REGION_DIM,
  tileDirtyRect,
  isAgentActor,
  extractAgentSessionId,
  interpolateCursor,
  computePulseAlpha,
  selectLatestAgentBatch,
  TakeoverLockState,
  LiveAgentController,
} from "../ui/live-agent.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_DIR = path.resolve(__dirname, "../ui");

test("live-agent actor parsing, dirty rect tiling, cursor interpolation, and pulse alpha", () => {
  assert.equal(isAgentActor("agent:coder-1"), true);
  assert.equal(isAgentActor("human"), false);
  assert.equal(extractAgentSessionId("agent:coder-1"), "coder-1");
  assert.equal(extractAgentSessionId("human"), "");

  const tiles = tileDirtyRect({ x: 0, y: 0, w: 130, h: 70 }, MAX_READ_REGION_DIM);
  assert.equal(tiles.length, 6);
  for (const t of tiles) {
    assert.ok(t.w <= MAX_READ_REGION_DIM && t.h <= MAX_READ_REGION_DIM);
  }

  const mid = interpolateCursor({ x: 0, y: 10 }, { x: 10, y: 20 }, 0.5);
  assert.deepEqual(mid, { x: 5, y: 15 });

  assert.equal(computePulseAlpha({ startedAtMs: 1000, durationMs: 500 }, 1000), 0.72);
  assert.equal(computePulseAlpha({ startedAtMs: 1000, durationMs: 500 }, 1600), 0);

  const latest = selectLatestAgentBatch([
    { actor: "human", batchId: "h1" },
    { actor: "agent:a1", batchId: "a1" },
  ]);
  assert.equal(latest.batchId, "a1");
});

test("TakeoverLockState enforces fail-closed human takeover lock against agents", () => {
  const lock = new TakeoverLockState();
  assert.equal(lock.checkWriteAllowed("agent:bot").ok, true);
  assert.equal(lock.checkWriteAllowed("human").ok, true);

  lock.engage("human", "pointer_down");
  assert.equal(lock.snapshot().active, true);
  assert.equal(lock.checkWriteAllowed("agent:bot").ok, false);
  assert.equal(lock.checkWriteAllowed("human").ok, true);

  // Agents can never release an active human takeover lock
  const agentRelease = lock.release("agent:bot");
  assert.equal(agentRelease.ok, false);
  assert.equal(lock.snapshot().active, true);

  const humanRelease = lock.release("human");
  assert.equal(humanRelease.ok, true);
  assert.equal(lock.snapshot().active, false);
});

test("LiveAgentController tracks agent feed entries and enforces takeover lock", async () => {
  const ctrl = new LiveAgentController({
    docId: "doc_1",
    width: 16,
    height: 16,
  });

  ctrl.handlePixelEvent({
    topic: "pixel.dirty_rect",
    seq: 1,
    doc_id: "doc_1",
    actor: "agent:painter",
    kind: "draw",
    dirty_rect: { x: 1, y: 1, w: 2, h: 2 },
  });
  assert.ok(ctrl.feed.length >= 1);
  assert.equal(ctrl.feed[0].actor, "agent:painter");

  await ctrl.engageTakeover("manual_lock");
  assert.equal(ctrl.takeover.snapshot().active, true);

  const badRelease = await ctrl.releaseTakeover("agent:painter");
  assert.equal(badRelease.ok, false);
  assert.equal(ctrl.takeover.snapshot().active, true);

  const okRelease = await ctrl.releaseTakeover("human");
  assert.equal(okRelease.ok, true);
  assert.equal(ctrl.takeover.snapshot().active, false);
});

test("UI shell HTML/CSS preserves strict CSP, zero remote URLs, and balanced CSS comments", () => {
  const html = readFileSync(path.join(UI_DIR, "index.html"), "utf8");
  assert.ok(html.includes("Content-Security-Policy"), "index.html must declare CSP meta tag");
  assert.ok(html.includes("script-src 'self'"), "index.html must enforce script-src 'self'");
  assert.equal(/wasm-unsafe-eval|unsafe-eval|unsafe-inline/i.test(html), false);
  assert.equal(/<script(?![^>]*\bsrc=)[^>]*>/i.test(html), false, "no inline <script> tags");

  const cssFiles = [
    "styles.css",
    "tokens/tokens.css",
    "themes/themes.css",
  ];
  for (const rel of cssFiles) {
    const css = readFileSync(path.join(UI_DIR, rel), "utf8");
    assert.equal(/url\(\s*['"]?https?:/i.test(css), false, `${rel} must not reference remote http(s) URLs`);
    // Balanced /* ... */ comments
    let idx = 0;
    while (idx < css.length) {
      const start = css.indexOf("/*", idx);
      if (start === -1) break;
      const end = css.indexOf("*/", start + 2);
      assert.notEqual(end, -1, `${rel} has unclosed CSS comment at offset ${start}`);
      assert.equal(css.slice(start + 2, end).includes("/*"), false, `${rel} has nested/swallowed CSS comment`);
      idx = end + 2;
    }
  }
});
