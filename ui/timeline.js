// Deterministic integer-millisecond animation timeline controller, linked-cel store,
// animation tag loop engine, and onion-skin ghost resolver for owo ui pixel.
// Mirrors crates/owo-pixel-core/src/timeline.rs semantics with zero external deps.

import { MIN_CANVAS_DIM, normalizeCanvasLimits, validateCanvasDimensions } from "./viewport.js";

export const MAX_ONION_SKIN_FRAMES = 16;
export const MIN_FRAME_DURATION_MS = 1;
export const MAX_FRAME_DURATION_MS = 60000;
export const DEFAULT_FRAME_DURATION_MS = 100;
export const MIN_FPS = 1;
export const MAX_FPS = 1000;
export const TAG_DIRECTIONS = Object.freeze(["forward", "reverse", "ping_pong"]);
export const BLEND_MODES = Object.freeze(["normal", "multiply", "screen", "overlay", "add", "subtract"]);

/** Exact rounded division by 255 for x in 0..=65025, matching owo-pixel-core::blend::div255. */
export function div255(x) {
  if (x >= 65025) {
    return 255;
  }
  if (x <= 0) {
    return 0;
  }
  return ((x + 127) / 255) | 0;
}

/** Pure-integer separable blend mode channel function matching owo-pixel-core::blend_channel. */
export function blendChannel(mode, dst, src) {
  switch (mode) {
    case "multiply":
      return div255(dst * src);
    case "screen":
      return 255 - div255((255 - dst) * (255 - src));
    case "overlay":
      return dst < 128 ? div255(2 * dst * src) : 255 - div255(2 * (255 - dst) * (255 - src));
    case "add":
      return dst + src > 255 ? 255 : dst + src;
    case "subtract":
      return dst > src ? dst - src : 0;
    case "normal":
    default:
      return src;
  }
}

/** In-place pure-integer Porter-Duff source-over + blend mode into out[offset..offset+4]. */
function blendPixelInto(out, offset, mode, srcR, srcG, srcB, srcA, opacity) {
  if (srcA === 0 || opacity === 0) {
    return;
  }
  const sa = opacity === 255 ? srcA : div255(srcA * opacity);
  if (sa === 0) {
    return;
  }
  const da = out[offset + 3];
  if (da === 0) {
    out[offset] = srcR;
    out[offset + 1] = srcG;
    out[offset + 2] = srcB;
    out[offset + 3] = sa;
    return;
  }
  if (mode === "normal" && sa === 255) {
    out[offset] = srcR;
    out[offset + 1] = srcG;
    out[offset + 2] = srcB;
    out[offset + 3] = 255;
    return;
  }
  const invSa = 255 - sa;
  const outA255 = sa * 255 + da * invSa;
  const outA = div255(outA255);
  if (outA === 0) {
    out[offset] = 0;
    out[offset + 1] = 0;
    out[offset + 2] = 0;
    out[offset + 3] = 0;
    return;
  }
  const half = outA255 >> 1;
  const invDa = 255 - da;
  const dstR = out[offset];
  const dstG = out[offset + 1];
  const dstB = out[offset + 2];
  const br = blendChannel(mode, dstR, srcR);
  const bg = blendChannel(mode, dstG, srcG);
  const bb = blendChannel(mode, dstB, srcB);
  const r = ((sa * (invDa * srcR + da * br) + da * invSa * dstR + half) / outA255) | 0;
  const g = ((sa * (invDa * srcG + da * bg) + da * invSa * dstG + half) / outA255) | 0;
  const b = ((sa * (invDa * srcB + da * bb) + da * invSa * dstB + half) / outA255) | 0;
  out[offset] = r > 255 ? 255 : r;
  out[offset + 1] = g > 255 ? 255 : g;
  out[offset + 2] = b > 255 ? 255 : b;
  out[offset + 3] = outA;
}

/** Pure-integer Porter-Duff source-over + blend mode matching owo-pixel-core::blend_pixel. */
export function blendPixel(mode, dstR, dstG, dstB, dstA, srcR, srcG, srcB, srcA, opacity) {
  const buf = [dstR, dstG, dstB, dstA];
  blendPixelInto(buf, 0, mode, srcR, srcG, srcB, srcA, opacity);
  return buf;
}

/** Clamp a frame duration to an integer millisecond value in [1, 60000]. */
export function clampFrameDurationMs(raw) {
  return clampInt(raw, MIN_FRAME_DURATION_MS, MAX_FRAME_DURATION_MS, DEFAULT_FRAME_DURATION_MS);
}

function parseStrictIntRange(raw, min, max, label) {
  let n;
  if (typeof raw === "number") {
    if (!Number.isInteger(raw)) {
      return { ok: false, error: `${label} must be an integer in ${min}..${max}` };
    }
    n = raw;
  } else if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (!/^\d+$/.test(trimmed)) {
      return { ok: false, error: `${label} must be an integer in ${min}..${max}` };
    }
    n = Number(trimmed);
  } else {
    return { ok: false, error: `${label} must be an integer in ${min}..${max}` };
  }
  if (!Number.isInteger(n) || n < min || n > max) {
    return { ok: false, error: `${label} ${n} out of range (${min}..${max})` };
  }
  return { ok: true, value: n };
}

/** Strictly parse a frame duration in integer milliseconds [1, 60000]; rejects empty/NaN/floats/out-of-range. */
export function parseStrictFrameDurationMs(raw) {
  const res = parseStrictIntRange(raw, MIN_FRAME_DURATION_MS, MAX_FRAME_DURATION_MS, "frame duration");
  return res.ok ? { ok: true, durationMs: res.value } : res;
}

/** Convert a frame duration in ms to an integer FPS readout (1..1000). */
export function durationMsToFps(durationMs) {
  const dur = clampFrameDurationMs(durationMs);
  return Math.max(MIN_FPS, Math.min(MAX_FPS, Math.round(1000 / dur)));
}

/** Strictly parse integer FPS in [1, 1000] and convert to integer frame duration in ms. */
export function fpsToDurationMs(rawFps) {
  const res = parseStrictIntRange(rawFps, MIN_FPS, MAX_FPS, "FPS");
  if (!res.ok) {
    return res;
  }
  return { ok: true, fps: res.value, durationMs: clampFrameDurationMs(Math.round(1000 / res.value)) };
}

/** Validate an animation tag range against the current frame count. */
export function validateTagRange(tag, frameCount) {
  if (!tag || typeof tag !== "object") {
    return { ok: false, error: "tag must be an object" };
  }
  const name = typeof tag.name === "string" ? tag.name.trim() : "";
  if (!name || name.length > 64) {
    return { ok: false, error: "tag name must be 1..64 characters" };
  }
  if (!Number.isInteger(frameCount) || frameCount < 1) {
    return { ok: false, error: "timeline must have at least 1 frame" };
  }
  if (!Number.isInteger(tag.from) || !Number.isInteger(tag.to)) {
    return { ok: false, error: "tag from/to must be integer frame indices" };
  }
  if (tag.from < 0 || tag.to < tag.from || tag.to >= frameCount) {
    return { ok: false, error: `tag range ${tag.from}..${tag.to} out of bounds for ${frameCount} frames` };
  }
  const direction = typeof tag.direction === "string" ? tag.direction : "forward";
  if (!TAG_DIRECTIONS.includes(direction)) {
    return { ok: false, error: `unsupported tag direction: ${direction}` };
  }
  return { ok: true, value: { name, from: tag.from, to: tag.to, direction } };
}

export function buildRangeSequence(from, to, direction) {
  if (to < from) {
    return [];
  }
  const seq = [];
  if (direction === "reverse") {
    for (let i = to; i >= from; i -= 1) {
      seq.push(i);
    }
    return seq;
  }
  for (let i = from; i <= to; i += 1) {
    seq.push(i);
  }
  if (direction === "ping_pong" && to > from) {
    for (let i = to - 1; i > from; i -= 1) {
      seq.push(i);
    }
  }
  return seq;
}

function clampInt(val, min, max, fallback) {
  if (typeof val !== "number" || !Number.isFinite(val)) {
    return fallback;
  }
  const n = Math.trunc(val);
  if (n < min) {
    return min;
  }
  if (n > max) {
    return max;
  }
  return n;
}

function celKey(layerId, frameId) {
  return `${layerId}:${frameId}`;
}

/** Deterministic animation timeline, linked-cel, tag, and onion-skin state machine. */
export class TimelineController {
  constructor(options) {
    const opts = options && typeof options === "object" ? options : {};
    const limits = normalizeCanvasLimits(opts);
    this.maxWidth = limits.maxWidth;
    this.maxHeight = limits.maxHeight;
    const rawW = Number.isFinite(opts.width) ? Math.trunc(opts.width) : 64;
    const rawH = Number.isFinite(opts.height) ? Math.trunc(opts.height) : 64;
    this.width = Math.max(MIN_CANVAS_DIM, Math.min(this.maxWidth, rawW));
    this.height = Math.max(MIN_CANVAS_DIM, Math.min(this.maxHeight, rawH));
    const initialLayers = Array.isArray(opts.layerIds) && opts.layerIds.length > 0 ? opts.layerIds.slice() : [1];
    this.layerIds = initialLayers.map((id) => Math.trunc(id));
    this.activeLayerId = this.layerIds[0];

    this._nextFrameId = 1;
    this._nextCelId = 1;
    this._cels = new Map();
    this._celRefs = new Map();

    this.frames = [];
    this.tags = [];
    this.activeTag = null;
    this.direction = "forward";
    this.looping = true;
    this.state = "stopped";
    this.sequencePos = 0;
    this.activeFrameIndex = 0;
    this.accumulatedMs = 0;
    this.completedLoops = 0;

    this.onionSkin = {
      enabled: false,
      prevFrames: 1,
      nextFrames: 1,
      opacity: 35,
    };

    this.addFrame(DEFAULT_FRAME_DURATION_MS);
  }

  _allocCel(sourceRgba) {
    const celId = this._nextCelId;
    this._nextCelId += 1;
    const byteLen = this.width * this.height * 4;
    const rgba =
      sourceRgba instanceof Uint8ClampedArray && sourceRgba.length === byteLen
        ? new Uint8ClampedArray(sourceRgba)
        : new Uint8ClampedArray(byteLen);
    const cel = { celId, rgba };
    this._cels.set(celId, cel);
    return cel;
  }

  _gcUnreferencedCels() {
    const referenced = new Set(this._celRefs.values());
    for (const celId of this._cels.keys()) {
      if (!referenced.has(celId)) {
        this._cels.delete(celId);
      }
    }
  }

  setDimensionLimits(maxWidth, maxHeight) {
    const limits = normalizeCanvasLimits({ maxWidth, maxHeight });
    this.maxWidth = limits.maxWidth;
    this.maxHeight = limits.maxHeight;
    return limits;
  }

  /** Reset the timeline to a clean 1-frame, 1-layer, empty-tags document at width x height (fail closed). */
  resetDocument(width, height, options = {}) {
    const opts = options && typeof options === "object" ? options : {};
    const check = validateCanvasDimensions(width, height, {
      maxWidth: opts.maxWidth ?? this.maxWidth,
      maxHeight: opts.maxHeight ?? this.maxHeight,
    });
    if (!check.ok) {
      return check;
    }
    const nextLayers =
      Array.isArray(opts.layerIds) && opts.layerIds.length > 0
        ? opts.layerIds.map((id) => Math.trunc(id))
        : [1];
    this.width = check.width;
    this.height = check.height;
    this.layerIds = nextLayers;
    this.activeLayerId = this.layerIds[0];
    this._nextFrameId = 1;
    this._nextCelId = 1;
    this._cels.clear();
    this._celRefs.clear();
    this.frames = [];
    this.tags = [];
    this.activeTag = null;
    this.direction = "forward";
    this.looping = true;
    this.state = "stopped";
    this.sequencePos = 0;
    this.activeFrameIndex = 0;
    this.accumulatedMs = 0;
    this.completedLoops = 0;
    this.addFrame(DEFAULT_FRAME_DURATION_MS);
    return { ok: true, width: this.width, height: this.height };
  }

  /** Resize every cel buffer to width x height (8..=activeMax), preserving linked cels and optional pixels. */
  resizeCanvas(width, height, options = {}) {
    const opts = options && typeof options === "object" ? options : {};
    const check = validateCanvasDimensions(width, height, {
      maxWidth: opts.maxWidth ?? this.maxWidth,
      maxHeight: opts.maxHeight ?? this.maxHeight,
    });
    if (!check.ok) {
      return check;
    }
    const preservePixels = opts.preservePixels !== false;
    const oldW = this.width;
    const oldH = this.height;
    const copyW = Math.min(oldW, check.width);
    const copyH = Math.min(oldH, check.height);
    const nextByteLen = check.width * check.height * 4;

    for (const cel of this._cels.values()) {
      const nextRgba = new Uint8ClampedArray(nextByteLen);
      if (preservePixels && cel.rgba.length >= oldW * oldH * 4) {
        for (let y = 0; y < copyH; y += 1) {
          const srcStart = y * oldW * 4;
          const dstStart = y * check.width * 4;
          nextRgba.set(cel.rgba.subarray(srcStart, srcStart + copyW * 4), dstStart);
        }
      }
      cel.rgba = nextRgba;
    }

    this.width = check.width;
    this.height = check.height;
    return { ok: true, width: this.width, height: this.height };
  }

  addLayer(layerId) {
    const id = Math.trunc(layerId);
    if (this.layerIds.includes(id)) {
      return false;
    }
    this.layerIds.unshift(id);
    for (const frame of this.frames) {
      const cel = this._allocCel(null);
      this._celRefs.set(celKey(id, frame.id), cel.celId);
    }
    return true;
  }

  /** Remove a non-last layer, reclaiming unreferenced cel buffers and keeping activeLayerId valid. */
  removeLayer(layerId) {
    if (this.layerIds.length <= 1) {
      return false;
    }
    const id = Math.trunc(layerId);
    const idx = this.layerIds.indexOf(id);
    if (idx === -1) {
      return false;
    }
    this.layerIds.splice(idx, 1);
    for (const frame of this.frames) {
      this._celRefs.delete(celKey(id, frame.id));
    }
    this._gcUnreferencedCels();
    if (this.activeLayerId === id) {
      this.activeLayerId = this.layerIds[Math.min(idx, this.layerIds.length - 1)];
    }
    return true;
  }

  /** Reorder layerId to toIndex (0 = top of stack, length - 1 = bottom) while preserving all cels/links. */
  reorderLayer(layerId, toIndex) {
    const id = Math.trunc(layerId);
    const fromIndex = this.layerIds.indexOf(id);
    if (fromIndex === -1) {
      return false;
    }
    if (!Number.isInteger(toIndex) || toIndex < 0 || toIndex >= this.layerIds.length) {
      return false;
    }
    if (fromIndex === toIndex) {
      return false;
    }
    this.layerIds.splice(fromIndex, 1);
    this.layerIds.splice(toIndex, 0, id);
    return true;
  }

  /** Move layerId by delta (-1 = up/higher z-order, +1 = down/lower z-order). */
  moveLayer(layerId, delta) {
    const id = Math.trunc(layerId);
    const idx = this.layerIds.indexOf(id);
    if (idx === -1 || !Number.isInteger(delta)) {
      return false;
    }
    return this.reorderLayer(id, idx + delta);
  }

  addFrame(durationMs = DEFAULT_FRAME_DURATION_MS, cloneFromIndex = null) {
    return this.insertFrame(this.frames.length, durationMs, cloneFromIndex, false);
  }

  /** Insert a frame at atIndex (0..frames.length), optionally reconciling tags around the insertion. */
  insertFrame(atIndex, durationMs = DEFAULT_FRAME_DURATION_MS, cloneFromIndex = null, reconcileTags = true) {
    const idx = Number.isInteger(atIndex) ? Math.max(0, Math.min(this.frames.length, atIndex)) : this.frames.length;
    const frame = {
      id: this._nextFrameId,
      durationMs: clampFrameDurationMs(durationMs),
    };
    this._nextFrameId += 1;
    const srcFrame =
      Number.isInteger(cloneFromIndex) && cloneFromIndex >= 0 && cloneFromIndex < this.frames.length
        ? this.frames[cloneFromIndex]
        : null;

    this.frames.splice(idx, 0, frame);
    for (const layerId of this.layerIds) {
      const srcCel = srcFrame ? this._cels.get(this._celRefs.get(celKey(layerId, srcFrame.id))) : null;
      const cel = this._allocCel(srcCel ? srcCel.rgba : null);
      this._celRefs.set(celKey(layerId, frame.id), cel.celId);
    }

    if (reconcileTags) {
      this.tags = this.tags.map((tag) => {
        if (idx <= tag.from) {
          return { ...tag, from: tag.from + 1, to: tag.to + 1 };
        }
        if (idx <= tag.to || (this.activeTag === tag.name && idx === tag.to + 1)) {
          return { ...tag, to: tag.to + 1 };
        }
        return tag;
      });
    }
    this.sync();
    return frame;
  }

  deleteFrame(frameIndex) {
    if (this.frames.length <= 1) {
      return false;
    }
    if (!Number.isInteger(frameIndex) || frameIndex < 0 || frameIndex >= this.frames.length) {
      return false;
    }
    const [removed] = this.frames.splice(frameIndex, 1);
    for (const layerId of this.layerIds) {
      this._celRefs.delete(celKey(layerId, removed.id));
    }
    this._gcUnreferencedCels();

    // Reconcile tags against shortened timeline
    const maxIdx = this.frames.length - 1;
    const nextTags = [];
    for (const tag of this.tags) {
      let from = tag.from;
      let to = tag.to;
      if (frameIndex < from) {
        from -= 1;
        to -= 1;
      } else if (frameIndex <= to) {
        to -= 1;
      }
      if (from <= to && from >= 0 && to <= maxIdx) {
        nextTags.push({ ...tag, from, to });
      } else if (this.activeTag === tag.name) {
        this.activeTag = null;
      }
    }
    this.tags = nextTags;
    this.accumulatedMs = 0;
    this.sync();
    return true;
  }

  setFrameDuration(frameIndex, durationMs) {
    if (!Number.isInteger(frameIndex) || frameIndex < 0 || frameIndex >= this.frames.length) {
      return false;
    }
    const parsed = parseStrictFrameDurationMs(durationMs);
    if (!parsed.ok) {
      return false;
    }
    this.frames[frameIndex].durationMs = parsed.durationMs;
    return true;
  }

  selectCell(layerId, frameIndex) {
    if (!this.layerIds.includes(layerId)) {
      return false;
    }
    if (!Number.isInteger(frameIndex) || frameIndex < 0 || frameIndex >= this.frames.length) {
      return false;
    }
    this.activeLayerId = layerId;
    this.seekFrame(frameIndex);
    return true;
  }

  getCel(layerId, frameIndex) {
    if (!Number.isInteger(frameIndex) || frameIndex < 0 || frameIndex >= this.frames.length) {
      return null;
    }
    const frame = this.frames[frameIndex];
    const celId = this._celRefs.get(celKey(layerId, frame.id));
    if (celId === undefined) {
      return null;
    }
    return this._cels.get(celId) || null;
  }

  linkCel(layerId, targetFrameIndex, sourceFrameIndex) {
    if (!this.layerIds.includes(layerId)) {
      return false;
    }
    if (
      !Number.isInteger(targetFrameIndex) ||
      !Number.isInteger(sourceFrameIndex) ||
      targetFrameIndex < 0 ||
      targetFrameIndex >= this.frames.length ||
      sourceFrameIndex < 0 ||
      sourceFrameIndex >= this.frames.length ||
      targetFrameIndex === sourceFrameIndex
    ) {
      return false;
    }
    const srcFrame = this.frames[sourceFrameIndex];
    const dstFrame = this.frames[targetFrameIndex];
    const srcCelId = this._celRefs.get(celKey(layerId, srcFrame.id));
    if (srcCelId === undefined) {
      return false;
    }
    this._celRefs.set(celKey(layerId, dstFrame.id), srcCelId);
    this._gcUnreferencedCels();
    return true;
  }

  unlinkCel(layerId, frameIndex) {
    const cel = this.getCel(layerId, frameIndex);
    if (!cel) {
      return false;
    }
    if (!this.isLinkedCel(layerId, frameIndex)) {
      return true;
    }
    const clone = this._allocCel(cel.rgba);
    const frame = this.frames[frameIndex];
    this._celRefs.set(celKey(layerId, frame.id), clone.celId);
    return true;
  }

  isLinkedCel(layerId, frameIndex) {
    const cel = this.getCel(layerId, frameIndex);
    if (!cel) {
      return false;
    }
    let count = 0;
    for (const frame of this.frames) {
      if (this._celRefs.get(celKey(layerId, frame.id)) === cel.celId) {
        count += 1;
        if (count >= 2) {
          return true;
        }
      }
    }
    return false;
  }

  addTag(tagSpec) {
    const check = validateTagRange(tagSpec, this.frames.length);
    if (!check.ok) {
      return check;
    }
    const { name, from, to, direction } = check.value;
    const existingIdx = this.tags.findIndex((t) => t.name === name);
    const entry = { name, from, to, direction };
    if (existingIdx >= 0) {
      this.tags[existingIdx] = entry;
    } else {
      this.tags.push(entry);
    }
    this.sync();
    return { ok: true, tag: entry };
  }

  /** Edit an existing tag's name, frame range, or direction, keeping activeTag synchronized. */
  updateTag(oldName, tagSpec) {
    const targetName = typeof oldName === "string" ? oldName.trim() : "";
    const existingIdx = this.tags.findIndex((t) => t.name === targetName);
    if (existingIdx < 0) {
      return { ok: false, error: `tag not found: ${targetName}` };
    }
    const check = validateTagRange(tagSpec, this.frames.length);
    if (!check.ok) {
      return check;
    }
    const { name, from, to, direction } = check.value;
    if (name !== targetName && this.tags.some((t, idx) => idx !== existingIdx && t.name === name)) {
      return { ok: false, error: `tag already exists: ${name}` };
    }
    const entry = { name, from, to, direction };
    this.tags[existingIdx] = entry;
    if (this.activeTag === targetName) {
      this.activeTag = name;
      this.accumulatedMs = 0;
    }
    this.sync();
    return { ok: true, tag: entry };
  }

  /** Delete an animation tag by name, clearing activeTag if it was active. */
  deleteTag(tagName) {
    const targetName = typeof tagName === "string" ? tagName.trim() : "";
    const existingIdx = this.tags.findIndex((t) => t.name === targetName);
    if (existingIdx < 0) {
      return false;
    }
    this.tags.splice(existingIdx, 1);
    if (this.activeTag === targetName) {
      this.activeTag = null;
      this.sequencePos = 0;
      this.accumulatedMs = 0;
    }
    this.sync();
    return true;
  }

  /** Return the effective playback direction (active tag's direction if a tag is active, else global). */
  effectiveDirection() {
    if (this.activeTag !== null) {
      const tag = this.tags.find((t) => t.name === this.activeTag);
      if (tag) {
        return tag.direction;
      }
    }
    return this.direction;
  }

  setActiveTag(tagName) {
    if (tagName === null || tagName === "") {
      this.activeTag = null;
    } else {
      const found = this.tags.find((t) => t.name === tagName);
      if (!found) {
        return false;
      }
      this.activeTag = found.name;
    }
    this.sequencePos = 0;
    this.accumulatedMs = 0;
    this.completedLoops = 0;
    this.sync();
    return true;
  }

  setLooping(enabled) {
    this.looping = Boolean(enabled);
  }

  setDirection(direction) {
    if (!TAG_DIRECTIONS.includes(direction)) {
      return false;
    }
    const active = this.activeTag !== null ? this.tags.find((t) => t.name === this.activeTag) : null;
    if (active) {
      active.direction = direction;
    } else {
      this.activeTag = null;
      this.direction = direction;
    }
    this.sequencePos = 0;
    this.accumulatedMs = 0;
    this.sync();
    return true;
  }

  play() {
    const seq = this.activeSequence();
    if (this.state === "stopped" && !this.looping && seq.length > 0 && this.sequencePos >= seq.length - 1) {
      this.sequencePos = 0;
      this.accumulatedMs = 0;
    }
    this.state = "playing";
    return this.sync();
  }

  pause() {
    if (this.state === "playing") {
      this.state = "paused";
    }
  }

  stop() {
    this.state = "stopped";
    this.accumulatedMs = 0;
    this.sequencePos = 0;
    this.completedLoops = 0;
    return this.sync();
  }

  _resolveSequence() {
    const len = this.frames.length;
    if (len === 0) {
      return { seq: [], tagValid: false };
    }
    if (this.activeTag !== null) {
      const tag = this.tags.find((t) => t.name === this.activeTag);
      if (tag && tag.from >= 0 && tag.to >= tag.from && tag.to < len) {
        return { seq: buildRangeSequence(tag.from, tag.to, tag.direction), tagValid: true };
      }
      return { seq: buildRangeSequence(0, len - 1, this.direction), tagValid: false };
    }
    return { seq: buildRangeSequence(0, len - 1, this.direction), tagValid: true };
  }

  activeSequence() {
    return this._resolveSequence().seq;
  }

  sync() {
    const prevFrame = this.activeFrameIndex;
    const { seq, tagValid } = this._resolveSequence();
    if (!tagValid) {
      this.activeTag = null;
    }
    if (seq.length === 0) {
      this.activeFrameIndex = 0;
      this.sequencePos = 0;
      return this._tickSnapshot(false, 0);
    }
    if (this.sequencePos >= seq.length) {
      this.sequencePos = seq.length - 1;
    }
    this.activeFrameIndex = seq[this.sequencePos];
    return this._tickSnapshot(this.activeFrameIndex !== prevFrame, 0);
  }

  seekFrame(frameIndex) {
    if (!Number.isInteger(frameIndex) || frameIndex < 0 || frameIndex >= this.frames.length) {
      return this._tickSnapshot(false, 0);
    }
    const prevFrame = this.activeFrameIndex;
    let { seq, tagValid } = this._resolveSequence();
    if (!tagValid) {
      this.activeTag = null;
    }
    let pos = seq.indexOf(frameIndex);
    if (pos < 0) {
      this.activeTag = null;
      seq = this._resolveSequence().seq;
      pos = Math.max(0, seq.indexOf(frameIndex));
    }
    this.sequencePos = pos;
    this.activeFrameIndex = frameIndex;
    this.accumulatedMs = 0;
    return this._tickSnapshot(this.activeFrameIndex !== prevFrame, 0);
  }

  stepNext() {
    const seq = this.activeSequence();
    if (seq.length === 0) {
      return this._tickSnapshot(false, 0);
    }
    const prev = this.activeFrameIndex;
    this.sequencePos = (this.sequencePos + 1) % seq.length;
    this.activeFrameIndex = seq[this.sequencePos];
    this.accumulatedMs = 0;
    return this._tickSnapshot(this.activeFrameIndex !== prev, 0);
  }

  stepPrev() {
    const seq = this.activeSequence();
    if (seq.length === 0) {
      return this._tickSnapshot(false, 0);
    }
    const prev = this.activeFrameIndex;
    this.sequencePos = (this.sequencePos + seq.length - 1) % seq.length;
    this.activeFrameIndex = seq[this.sequencePos];
    this.accumulatedMs = 0;
    return this._tickSnapshot(this.activeFrameIndex !== prev, 0);
  }

  /** Advance playback by an integer millisecond delta matching Rust TimelinePlayer::advance_ms. */
  advanceMs(deltaMs) {
    if (this.frames.length === 0 || this.state !== "playing") {
      return this.sync();
    }
    const dt = typeof deltaMs === "number" && Number.isFinite(deltaMs) && deltaMs > 0 ? Math.trunc(deltaMs) : 0;
    const prevFrame = this.activeFrameIndex;
    const { seq, tagValid } = this._resolveSequence();
    if (!tagValid) {
      this.activeTag = null;
    }
    if (this.sequencePos >= seq.length) {
      this.sequencePos = seq.length - 1;
    }

    let remaining = this.accumulatedMs + dt;
    let loopsDelta = 0;

    if (this.looping) {
      let cycleMs = 0;
      for (const idx of seq) {
        cycleMs += clampFrameDurationMs(this.frames[idx].durationMs);
      }
      if (cycleMs > 0 && remaining >= cycleMs) {
        const fullCycles = Math.floor(remaining / cycleMs);
        remaining %= cycleMs;
        loopsDelta += fullCycles;
      }
    }

    const maxSteps = seq.length + 1;
    for (let step = 0; step < maxSteps; step += 1) {
      const curFrame = seq[this.sequencePos];
      const dur = clampFrameDurationMs(this.frames[curFrame].durationMs);
      if (remaining < dur) {
        break;
      }
      remaining -= dur;
      if (this.sequencePos + 1 < seq.length) {
        this.sequencePos += 1;
      } else if (this.looping) {
        this.sequencePos = 0;
        loopsDelta += 1;
      } else {
        loopsDelta += 1;
        this.state = "stopped";
        remaining = 0;
        break;
      }
    }

    this.activeFrameIndex = seq[this.sequencePos];
    this.accumulatedMs = Math.trunc(remaining);
    this.completedLoops += loopsDelta;
    return this._tickSnapshot(this.activeFrameIndex !== prevFrame, loopsDelta);
  }

  _tickSnapshot(frameChanged, loopsCompleted) {
    const frame = this.frames[this.activeFrameIndex] || null;
    return {
      frameIndex: this.activeFrameIndex,
      frameId: frame ? frame.id : null,
      sequencePos: this.sequencePos,
      accumulatedMs: this.accumulatedMs,
      frameChanged,
      loopsCompleted,
      state: this.state,
    };
  }

  setOnionSkin(opts) {
    if (!opts || typeof opts !== "object") {
      return;
    }
    if (typeof opts.enabled === "boolean") {
      this.onionSkin.enabled = opts.enabled;
    }
    if (opts.prevFrames !== undefined) {
      this.onionSkin.prevFrames = clampInt(opts.prevFrames, 0, MAX_ONION_SKIN_FRAMES, this.onionSkin.prevFrames);
    }
    if (opts.nextFrames !== undefined) {
      this.onionSkin.nextFrames = clampInt(opts.nextFrames, 0, MAX_ONION_SKIN_FRAMES, this.onionSkin.nextFrames);
    }
    if (opts.opacity !== undefined) {
      this.onionSkin.opacity = clampInt(opts.opacity, 1, 100, this.onionSkin.opacity);
    }
  }

  /** Composite visible layers for frameIndex (bottom-to-top, last in layerIds is bottom). */
  compositeFrame(frameIndex, visibleLayerSet = null, layerPropsMap = null) {
    const out = new Uint8ClampedArray(this.width * this.height * 4);
    if (!Number.isInteger(frameIndex) || frameIndex < 0 || frameIndex >= this.frames.length) {
      return out;
    }
    for (let li = this.layerIds.length - 1; li >= 0; li -= 1) {
      const layerId = this.layerIds[li];
      if (visibleLayerSet && !visibleLayerSet.has(layerId)) {
        continue;
      }
      const cel = this.getCel(layerId, frameIndex);
      if (!cel) {
        continue;
      }
      const props =
        layerPropsMap instanceof Map
          ? layerPropsMap.get(layerId)
          : layerPropsMap && typeof layerPropsMap === "object"
            ? layerPropsMap[layerId]
            : null;
      const opacity = props && props.opacity !== undefined ? clampInt(props.opacity, 0, 255, 255) : 255;
      if (opacity === 0) {
        continue;
      }
      const rawMode = props && typeof props.blendMode === "string" ? props.blendMode : "normal";
      const mode = BLEND_MODES.includes(rawMode) ? rawMode : "normal";
      const src = cel.rgba;
      for (let i = 0; i < src.length; i += 4) {
        const srcA = src[i + 3];
        if (srcA === 0) {
          continue;
        }
        blendPixelInto(out, i, mode, src[i], src[i + 1], src[i + 2], srcA, opacity);
      }
    }
    return out;
  }

  /** Resolve active onion-skin ghost frames around activeFrameIndex. */
  getOnionSkinGhosts(visibleLayerSet = null, layerPropsMap = null) {
    if (!this.onionSkin.enabled || this.frames.length <= 1) {
      return [];
    }
    const ghosts = [];
    const baseOpacity = this.onionSkin.opacity / 100;

    for (let d = 1; d <= this.onionSkin.prevFrames; d += 1) {
      const idx = this.activeFrameIndex - d;
      if (idx < 0) {
        break;
      }
      ghosts.push({
        frameIndex: idx,
        role: "prev",
        distance: d,
        alpha: Math.max(0.08, baseOpacity / d),
        rgba: this.compositeFrame(idx, visibleLayerSet, layerPropsMap),
      });
    }

    for (let d = 1; d <= this.onionSkin.nextFrames; d += 1) {
      const idx = this.activeFrameIndex + d;
      if (idx >= this.frames.length) {
        break;
      }
      ghosts.push({
        frameIndex: idx,
        role: "next",
        distance: d,
        alpha: Math.max(0.08, baseOpacity / d),
        rgba: this.compositeFrame(idx, visibleLayerSet, layerPropsMap),
      });
    }

    return ghosts;
  }
}
