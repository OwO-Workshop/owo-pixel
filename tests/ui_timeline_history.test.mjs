import test from "node:test";
import assert from "node:assert/strict";

import {
  MIN_FRAME_DURATION_MS,
  MAX_FRAME_DURATION_MS,
  DEFAULT_FRAME_DURATION_MS,
  TAG_DIRECTIONS,
  BLEND_MODES,
  div255,
  blendChannel,
  blendPixel,
  clampFrameDurationMs,
  parseStrictFrameDurationMs,
  durationMsToFps,
  fpsToDurationMs,
  validateTagRange,
  buildRangeSequence,
  TimelineController,
} from "../ui/timeline.js";

import {
  LOCAL_OPIX_FORMAT,
  unionDirtyRects,
  applyCelDelta,
  UnifiedHistoryStack,
  encodeStandaloneOpix,
  decodeStandaloneOpix,
} from "../ui/history.js";

test("timeline integer blend math, duration validation, FPS, and tag sequences", () => {
  assert.equal(div255(0), 0);
  assert.equal(div255(255 * 255), 255);
  assert.equal(BLEND_MODES.includes("multiply"), true);
  assert.equal(TAG_DIRECTIONS.includes("ping_pong"), true);

  assert.equal(blendChannel("normal", 100, 200), 200);
  assert.equal(blendChannel("multiply", 255, 128), 128);
  assert.equal(blendChannel("add", 200, 100), 255);
  assert.equal(blendChannel("subtract", 50, 100), 0);

  const px = blendPixel("normal", 0, 0, 0, 0, 255, 128, 64, 255, 255);
  assert.deepEqual(px, [255, 128, 64, 255]);

  assert.equal(clampFrameDurationMs(0), MIN_FRAME_DURATION_MS);
  assert.equal(clampFrameDurationMs(999999), MAX_FRAME_DURATION_MS);
  assert.equal(parseStrictFrameDurationMs("100").ok, true);
  assert.equal(parseStrictFrameDurationMs("abc").ok, false);
  assert.equal(parseStrictFrameDurationMs("0").ok, false);
  assert.equal(parseStrictFrameDurationMs(String(MAX_FRAME_DURATION_MS + 1)).ok, false);

  assert.equal(durationMsToFps(100), 10);
  assert.equal(fpsToDurationMs(10).durationMs, 100);
  assert.equal(validateTagRange({ name: "idle", from: 0, to: 2, direction: "forward" }, 4).ok, true);
  assert.equal(validateTagRange({ name: "bad", from: 3, to: 1, direction: "forward" }, 4).ok, false);
  assert.deepEqual(buildRangeSequence(0, 2, "forward"), [0, 1, 2]);
  assert.deepEqual(buildRangeSequence(0, 2, "reverse"), [2, 1, 0]);
  assert.deepEqual(buildRangeSequence(0, 2, "ping_pong"), [0, 1, 2, 1]);
});

test("TimelineController frames, layers, linked cels, compositing, and onion skin", () => {
  const tl = new TimelineController({ width: 4, height: 4 });
  tl.addFrame();
  tl.addFrame();
  assert.equal(tl.frames.length, 3);
  assert.equal(tl.frames[0].durationMs, DEFAULT_FRAME_DURATION_MS);

  // Add second layer, paint different colors, composite
  const l0 = tl.layerIds[0];
  const l1 = l0 + 1;
  tl.addLayer(l1);
  const cel0 = tl.getCel(l0, 0).rgba;
  cel0.set([255, 0, 0, 255], 0);
  const cel1 = tl.getCel(l1, 0).rgba;
  cel1.set([0, 0, 255, 255], 0);

  const comp = tl.compositeFrame(0);
  assert.deepEqual(Array.from(comp.slice(0, 4)), [0, 0, 255, 255]);

  // Hide top layer via visibleLayerSet -> bottom red pixel shows through
  const compHidden = tl.compositeFrame(0, new Set([l0]));
  assert.deepEqual(Array.from(compHidden.slice(0, 4)), [255, 0, 0, 255]);

  // Link cel across frames: target frame 1 -> source frame 0
  tl.linkCel(l0, 1, 0);
  assert.equal(tl.isLinkedCel(l0, 1), true);
  const cel0Frame1 = tl.getCel(l0, 1).rgba;
  assert.deepEqual(Array.from(cel0Frame1.slice(0, 4)), [255, 0, 0, 255]);
  tl.unlinkCel(l0, 1);
  assert.equal(tl.isLinkedCel(l0, 1), false);

  // Tag CRUD + onion skin (frame 1 of 3 with prevFrames=1, nextFrames=0 must omit frame 2)
  const tag = tl.addTag({ name: "idle", from: 0, to: 1, direction: "ping_pong" });
  assert.ok(tag && tag.ok !== false);
  tl.seekFrame(1);
  tl.setOnionSkin({ enabled: true, prevFrames: 1, nextFrames: 0 });
  const ghosts = tl.getOnionSkinGhosts();
  assert.equal(ghosts.length, 1);
  assert.equal(ghosts[0].role, "prev");
});

test("UnifiedHistoryStack cel deltas, agent undo extraction, and standalone .opix round-trip", () => {
  assert.deepEqual(
    unionDirtyRects({ x: 2, y: 2, w: 2, h: 2 }, { x: 0, y: 3, w: 3, h: 4 }),
    { x: 0, y: 2, w: 4, h: 5 }
  );

  const buf = new Uint8ClampedArray(4 * 4 * 4);
  const deltas = new Map([
    [0, new Uint8Array([0, 0, 0, 0, 255, 10, 20, 255])],
    [4, new Uint8Array([0, 0, 0, 0, 10, 255, 30, 255])],
  ]);
  assert.equal(applyCelDelta(buf, deltas, "redo"), 2);
  assert.deepEqual(Array.from(buf.slice(0, 4)), [255, 10, 20, 255]);
  assert.equal(applyCelDelta(buf, deltas, "undo"), 2);
  assert.deepEqual(Array.from(buf.slice(0, 4)), [0, 0, 0, 0]);

  const stack = new UnifiedHistoryStack({ maxEntries: 8 });
  stack.pushCelDelta({
    actor: "human",
    label: "pencil",
    layerId: 1,
    frameIndex: 0,
    dirtyRect: { x: 0, y: 0, w: 2, h: 1 },
    deltas,
  });
  stack.pushCelDelta({
    actor: "agent:bot1",
    batchId: 7,
    label: "agent stroke",
    layerId: 1,
    frameIndex: 0,
    dirtyRect: { x: 0, y: 0, w: 2, h: 1 },
    deltas,
  });
  assert.equal(stack.undoLen(), 2);
  const found = stack.findLatestAgentEntry(7);
  assert.ok(found && found.entry.actor === "agent:bot1" && found.entry.batchId === 7);

  const extracted = stack.extractAgentBatchUndo(7);
  assert.ok(extracted && extracted.entry.actor === "agent:bot1" && extracted.entry.batchId === 7);
  assert.equal(stack.undoLen(), 1);
  const popped = stack.popUndo();
  assert.ok(popped && popped.actor === "human");
  assert.equal(stack.canRedo(), true);
  const redone = stack.popRedo();
  assert.ok(redone && redone.actor === "human");

  // Standalone .opix encode/decode round-trip (8x8 valid + 2x2 fail-closed rejection)
  const celBytes = new Uint8ClampedArray(8 * 8 * 4);
  celBytes.set([12, 34, 56, 255], 0);
  const encoded = encodeStandaloneOpix({
    width: 8,
    height: 8,
    palette: [[12, 34, 56, 255]],
    layers: [{ id: 1, name: "Base", visible: true, opacity: 255, blendMode: "normal" }],
    frames: [{ id: 1, durationMs: 100 }],
    cels: [{ layerId: 1, frameIndex: 0, rgba: celBytes }],
    tags: [{ name: "loop", from: 0, to: 0, direction: "forward" }],
  });
  assert.ok(encoded instanceof Uint8Array && encoded.length > 0);
  assert.ok(new TextDecoder().decode(encoded).includes(LOCAL_OPIX_FORMAT));
  const decoded = decodeStandaloneOpix(encoded);
  assert.equal(decoded.ok, true);
  assert.equal(decoded.doc.width, 8);
  assert.equal(decoded.doc.height, 8);
  assert.deepEqual(Array.from(decoded.doc.cels[0].rgba.slice(0, 4)), [12, 34, 56, 255]);

  const badEncoded = encodeStandaloneOpix({
    width: 2,
    height: 2,
    palette: [[12, 34, 56, 255]],
    layers: [{ id: 1, name: "Base", visible: true, opacity: 255, blendMode: "normal" }],
    frames: [{ id: 1, durationMs: 100 }],
    cels: [{ layerId: 1, frameIndex: 0, rgba: new Uint8ClampedArray(2 * 2 * 4) }],
    tags: [],
  });
  assert.equal(decodeStandaloneOpix(badEncoded).ok, false);
});
