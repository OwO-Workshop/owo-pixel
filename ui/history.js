// Unified bounded Human + Agent Undo/Redo history stack and standalone .opix codec
// for owo ui pixel (Zero-WASM, strict CSP, zero external dependencies).

import { MAX_CANVAS_DIM, MIN_CANVAS_DIM } from "./viewport.js";

export const MAX_HISTORY_ENTRIES = 128;
export const MAX_HISTORY_BYTES = 16 * 1024 * 1024;
export const LOCAL_OPIX_FORMAT = "opix-local-v1";

/** Compute approximate byte footprint of a history entry for bounded memory enforcement. */
function estimateEntryBytes(entry) {
  if (!entry || typeof entry !== "object") {
    return 0;
  }
  if (entry.kind === "cel_delta") {
    const count = entry.deltas instanceof Map ? entry.deltas.size : 0;
    // Each pixel delta stores offset + 8 channel bytes + Map overhead (~32 bytes/entry).
    return 128 + count * 32;
  }
  if (entry.kind === "doc_state") {
    return 256 + estimateDocStateBytes(entry.beforeState) + estimateDocStateBytes(entry.afterState);
  }
  return 128;
}

function estimateDocStateBytes(snap) {
  if (!snap || typeof snap !== "object") {
    return 0;
  }
  let bytes = 256;
  if (Array.isArray(snap.cels)) {
    for (const c of snap.cels) {
      if (c && c.rgba && typeof c.rgba.byteLength === "number") {
        bytes += c.rgba.byteLength;
      }
    }
  }
  return bytes;
}

/** Merge two DirtyRects into their bounding union. */
export function unionDirtyRects(a, b) {
  if (!a) {
    return b ? { x: b.x, y: b.y, w: b.w, h: b.h } : null;
  }
  if (!b) {
    return { x: a.x, y: a.y, w: a.w, h: a.h };
  }
  const x0 = Math.min(a.x, b.x);
  const y0 = Math.min(a.y, b.y);
  const x1 = Math.max(a.x + a.w, b.x + b.w);
  const y1 = Math.max(a.y + a.h, b.y + b.h);
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/**
 * Apply a compact pixel delta Map<byteOffset, [br,bg,bb,ba, ar,ag,ab,aa]> to a cel RGBA buffer.
 * direction = "undo" restores before-pixels; direction = "redo" applies after-pixels.
 */
export function applyCelDelta(rgbaBuf, deltas, direction = "undo") {
  if (!(rgbaBuf instanceof Uint8ClampedArray || rgbaBuf instanceof Uint8Array) || !(deltas instanceof Map)) {
    return 0;
  }
  const baseIdx = direction === "redo" ? 4 : 0;
  let changed = 0;
  for (const [off, pair] of deltas) {
    if (off < 0 || off + 3 >= rgbaBuf.length) {
      continue;
    }
    rgbaBuf[off] = pair[baseIdx];
    rgbaBuf[off + 1] = pair[baseIdx + 1];
    rgbaBuf[off + 2] = pair[baseIdx + 2];
    rgbaBuf[off + 3] = pair[baseIdx + 3];
    changed += 1;
  }
  return changed;
}

/**
 * Unified Human + Agent Undo/Redo history stack.
 * - Never retains full-canvas framebuffer snapshots for pixel edits (compact per-pixel deltas only).
 * - Enforces hard entry count and byte memory ceilings.
 * - Preserves single-keystroke atomic Agent BatchId grouping while ordering Human & Agent edits cleanly.
 */
export class UnifiedHistoryStack {
  constructor(options = {}) {
    const opts = options && typeof options === "object" ? options : {};
    this.maxEntries =
      Number.isInteger(opts.maxEntries) && opts.maxEntries > 0 ? opts.maxEntries : MAX_HISTORY_ENTRIES;
    this.maxBytes =
      Number.isInteger(opts.maxBytes) && opts.maxBytes > 0 ? opts.maxBytes : MAX_HISTORY_BYTES;
    this.undoStack = [];
    this.redoStack = [];
    this._nextId = 1;
    this._totalBytes = 0;
    this.onChange = typeof opts.onChange === "function" ? opts.onChange : null;
  }

  canUndo() {
    return this.undoStack.length > 0;
  }

  canRedo() {
    return this.redoStack.length > 0;
  }

  undoLen() {
    return this.undoStack.length;
  }

  redoLen() {
    return this.redoStack.length;
  }

  totalBytes() {
    return this._totalBytes;
  }

  clear() {
    this.undoStack = [];
    this.redoStack = [];
    this._totalBytes = 0;
    this._notify();
  }

  /**
   * Push or merge a compact cel pixel delta entry onto the unified undo stack.
   * When mergeWithTop is true and the top entry matches (actor, batchId, layerId, frameIndex, dims),
   * merges into the existing atomic batch keeping original `before` pixels and updating `after`.
   */
  pushCelDelta(spec, mergeWithTop = false) {
    if (!spec || !(spec.deltas instanceof Map) || spec.deltas.size === 0) {
      return null;
    }
    const actor = typeof spec.actor === "string" && spec.actor ? spec.actor : "human";
    const batchId = Number.isInteger(spec.batchId) ? spec.batchId : null;
    const layerId = Number.isInteger(spec.layerId) ? spec.layerId : 1;
    const frameIndex = Number.isInteger(spec.frameIndex) ? spec.frameIndex : 0;
    const frameId = Number.isInteger(spec.frameId) ? spec.frameId : 1;
    const canvasWidth = Number.isInteger(spec.canvasWidth) ? spec.canvasWidth : 0;
    const canvasHeight = Number.isInteger(spec.canvasHeight) ? spec.canvasHeight : 0;

    this._clearRedo();

    if (mergeWithTop && batchId !== null && this.undoStack.length > 0) {
      const top = this.undoStack[this.undoStack.length - 1];
      if (
        top.kind === "cel_delta" &&
        top.actor === actor &&
        top.batchId === batchId &&
        top.layerId === layerId &&
        top.frameIndex === frameIndex &&
        top.canvasWidth === canvasWidth &&
        top.canvasHeight === canvasHeight
      ) {
        const oldBytes = top.bytes;
        for (const [off, pair] of spec.deltas) {
          const existing = top.deltas.get(off);
          if (existing) {
            // Keep original before-color (indices 0..3), update after-color (indices 4..7).
            existing[4] = pair[4];
            existing[5] = pair[5];
            existing[6] = pair[6];
            existing[7] = pair[7];
          } else {
            top.deltas.set(off, pair.slice());
          }
        }
        top.dirtyRect = unionDirtyRects(top.dirtyRect, spec.dirtyRect || null);
        top.pixelDiffCount = top.deltas.size;
        top.bytes = estimateEntryBytes(top);
        this._totalBytes += top.bytes - oldBytes;
        this._enforceLimits();
        this._notify();
        return top;
      }
    }

    const deltasCopy = new Map();
    for (const [off, pair] of spec.deltas) {
      deltasCopy.set(off, pair.slice());
    }
    const entry = {
      id: this._nextId++,
      kind: "cel_delta",
      actor,
      batchId,
      label: typeof spec.label === "string" && spec.label ? spec.label : "edit",
      layerId,
      frameIndex,
      frameId,
      canvasWidth,
      canvasHeight,
      dirtyRect: spec.dirtyRect
        ? { x: spec.dirtyRect.x, y: spec.dirtyRect.y, w: spec.dirtyRect.w, h: spec.dirtyRect.h }
        : null,
      daemonBatchCount:
        Number.isInteger(spec.daemonBatchCount) && spec.daemonBatchCount > 0 ? spec.daemonBatchCount : 1,
      pixelDiffCount: deltasCopy.size,
      deltas: deltasCopy,
      bytes: 0,
    };
    entry.bytes = estimateEntryBytes(entry);
    this.undoStack.push(entry);
    this._totalBytes += entry.bytes;
    this._enforceLimits();
    this._notify();
    return entry;
  }

  /** Push a reversible document-level state transition (resize, layer/frame mutation). */
  pushDocState(spec) {
    if (!spec || !spec.beforeState || !spec.afterState) {
      return null;
    }
    this._clearRedo();
    const entry = {
      id: this._nextId++,
      kind: "doc_state",
      actor: typeof spec.actor === "string" && spec.actor ? spec.actor : "human",
      batchId: Number.isInteger(spec.batchId) ? spec.batchId : null,
      label: typeof spec.label === "string" && spec.label ? spec.label : "doc_change",
      beforeState: spec.beforeState,
      afterState: spec.afterState,
      bytes: 0,
    };
    entry.bytes = estimateEntryBytes(entry);
    this.undoStack.push(entry);
    this._totalBytes += entry.bytes;
    this._enforceLimits();
    this._notify();
    return entry;
  }

  /** Pop the most recent entry from undoStack onto redoStack. */
  popUndo() {
    if (this.undoStack.length === 0) {
      return null;
    }
    const entry = this.undoStack.pop();
    this.redoStack.push(entry);
    this._notify();
    return entry;
  }

  /** Pop the most recently undone entry from redoStack back onto undoStack. */
  popRedo() {
    if (this.redoStack.length === 0) {
      return null;
    }
    const entry = this.redoStack.pop();
    this.undoStack.push(entry);
    this._notify();
    return entry;
  }

  /** Find the latest active Agent entry on the undo stack (optionally matching batchId). */
  findLatestAgentEntry(batchId = null) {
    for (let i = this.undoStack.length - 1; i >= 0; i -= 1) {
      const entry = this.undoStack[i];
      if (typeof entry.actor === "string" && entry.actor.startsWith("agent:")) {
        if (batchId === null || entry.batchId === batchId) {
          return { index: i, entry };
        }
      }
    }
    return null;
  }

  /**
   * Remove a specific Agent batch entry from undoStack (even if human edits occurred after it)
   * and return the filtered delta map excluding pixels overwritten by later entries on the same cel.
   */
  extractAgentBatchUndo(batchId = null) {
    const found = this.findLatestAgentEntry(batchId);
    if (!found) {
      return null;
    }
    const { index, entry } = found;
    if (entry.kind !== "cel_delta") {
      return null;
    }
    // Collect pixel offsets touched by any later entry on the same cel so we never clobber subsequent human strokes.
    // Refuse if a later doc_state (e.g. canvas resize) invalidated pre-resize pixel byte offsets.
    const laterTouched = new Set();
    for (let i = index + 1; i < this.undoStack.length; i += 1) {
      const later = this.undoStack[i];
      if (later.kind === "doc_state") {
        return null;
      }
      if (
        later.kind === "cel_delta" &&
        later.layerId === entry.layerId &&
        later.frameIndex === entry.frameIndex
      ) {
        for (const off of later.deltas.keys()) {
          laterTouched.add(off);
        }
      }
    }
    const safeDeltas = new Map();
    for (const [off, pair] of entry.deltas) {
      if (!laterTouched.has(off)) {
        safeDeltas.set(off, pair);
      }
    }
    this.undoStack.splice(index, 1);
    this._totalBytes = Math.max(0, this._totalBytes - entry.bytes);
    this._notify();
    return { entry, safeDeltas, skippedOverlappingPixels: entry.deltas.size - safeDeltas.size };
  }

  _clearRedo() {
    if (this.redoStack.length === 0) {
      return;
    }
    for (const item of this.redoStack) {
      this._totalBytes = Math.max(0, this._totalBytes - (item.bytes || 0));
    }
    this.redoStack = [];
  }

  _enforceLimits() {
    while (this.undoStack.length > this.maxEntries) {
      const dropped = this.undoStack.shift();
      this._totalBytes = Math.max(0, this._totalBytes - (dropped?.bytes || 0));
    }
    while (this._totalBytes > this.maxBytes && this.undoStack.length > 1) {
      const dropped = this.undoStack.shift();
      this._totalBytes = Math.max(0, this._totalBytes - (dropped?.bytes || 0));
    }
  }

  _notify() {
    if (this.onChange) {
      this.onChange();
    }
  }
}

/**
 * Serialize a standalone browser project snapshot to a UTF-8 JSON `.opix` byte buffer.
 * Used when no owo-pixeld daemon is attached; daemon sessions use canonical binary `.opix` via pixel.doc_save.
 */
export function encodeStandaloneOpix(doc) {
  const payload = {
    format: LOCAL_OPIX_FORMAT,
    width: doc.width,
    height: doc.height,
    palette: doc.palette.map((c) => [c[0] & 255, c[1] & 255, c[2] & 255, c[3] & 255]),
    layers: doc.layers.map((l) => ({
      id: l.id,
      name: l.name,
      visible: Boolean(l.visible),
      locked: Boolean(l.locked),
      opacity: l.opacity & 255,
      blendMode: l.blendMode,
    })),
    frames: doc.frames.map((f) => ({ id: f.id, durationMs: f.durationMs })),
    tags: doc.tags.map((t) => ({ name: t.name, from: t.from, to: t.to, direction: t.direction })),
    cels: doc.cels.map((c) => ({
      layerId: c.layerId,
      frameIndex: c.frameIndex,
      // Compact run-length encoded RGBA to keep standalone .opix files tiny
      rle: rleEncodeRgba(c.rgba),
    })),
  };
  return new TextEncoder().encode(JSON.stringify(payload));
}

/** Decode and strictly validate a standalone browser `.opix` buffer. */
export function decodeStandaloneOpix(rawBytes) {
  if (!(rawBytes instanceof Uint8Array || rawBytes instanceof Uint8ClampedArray) || rawBytes.length === 0) {
    return { ok: false, error: "empty .opix payload" };
  }
  if (rawBytes.length > 32 * 1024 * 1024) {
    return { ok: false, error: ".opix file exceeds 32 MiB limit" };
  }
  // Detect canonical binary OPIX\0\x01 header (requires owo-pixeld to decode binary .opix)
  if (
    rawBytes.length >= 6 &&
    rawBytes[0] === 0x4f &&
    rawBytes[1] === 0x50 &&
    rawBytes[2] === 0x49 &&
    rawBytes[3] === 0x58
  ) {
    return {
      ok: false,
      error: "Binary .opix files require owo-pixeld (open via daemon workspace path)",
    };
  }
  let parsed;
  try {
    parsed = JSON.parse(new TextDecoder().decode(rawBytes));
  } catch {
    return { ok: false, error: "malformed .opix file" };
  }
  if (!parsed || typeof parsed !== "object" || parsed.format !== LOCAL_OPIX_FORMAT) {
    return { ok: false, error: "unsupported .opix format" };
  }
  const width = parsed.width;
  const height = parsed.height;
  if (
    !Number.isInteger(width) ||
    !Number.isInteger(height) ||
    width < MIN_CANVAS_DIM ||
    width > MAX_CANVAS_DIM ||
    height < MIN_CANVAS_DIM ||
    height > MAX_CANVAS_DIM
  ) {
    return { ok: false, error: `invalid .opix canvas dimensions (must be ${MIN_CANVAS_DIM}..${MAX_CANVAS_DIM})` };
  }
  if (!Array.isArray(parsed.layers) || parsed.layers.length === 0 || parsed.layers.length > 128) {
    return { ok: false, error: "invalid .opix layer list" };
  }
  const layers = [];
  for (const l of parsed.layers) {
    if (!l || typeof l !== "object" || !Number.isInteger(l.id) || l.id < 1 || typeof l.name !== "string") {
      return { ok: false, error: "malformed layer entry in .opix" };
    }
    layers.push({
      id: l.id,
      name: l.name.slice(0, 256) || `Layer ${l.id}`,
      visible: l.visible !== false,
      locked: Boolean(l.locked),
      opacity: Number.isInteger(l.opacity) ? Math.max(0, Math.min(255, l.opacity)) : 255,
      blendMode: typeof l.blendMode === "string" ? l.blendMode : "normal",
    });
  }
  if (!Array.isArray(parsed.frames) || parsed.frames.length === 0 || parsed.frames.length > 1024) {
    return { ok: false, error: "invalid .opix frame list" };
  }
  const frames = [];
  for (const f of parsed.frames) {
    if (!f || typeof f !== "object" || !Number.isInteger(f.id) || f.id < 1) {
      return { ok: false, error: "malformed frame entry in .opix" };
    }
    frames.push({
      id: f.id,
      durationMs: Number.isInteger(f.durationMs) ? Math.max(1, Math.min(60000, f.durationMs)) : 100,
    });
  }
  const expectedBytes = width * height * 4;
  const MAX_DECODED_BYTES = 64 * 1024 * 1024;
  const maxCels = Math.min(layers.length * frames.length, 4096);
  const cels = [];
  if (Array.isArray(parsed.cels)) {
    if (parsed.cels.length > maxCels) {
      return { ok: false, error: ".opix cel count exceeds bounded limit" };
    }
    if (parsed.cels.length * expectedBytes > MAX_DECODED_BYTES) {
      return { ok: false, error: ".opix decoded cel memory exceeds 64 MiB limit" };
    }
    for (const c of parsed.cels) {
      if (
        !c ||
        !Number.isInteger(c.layerId) ||
        !Number.isInteger(c.frameIndex) ||
        c.frameIndex < 0 ||
        c.frameIndex >= frames.length ||
        !Array.isArray(c.rle)
      ) {
        return { ok: false, error: "malformed cel entry in .opix" };
      }
      const rgba = rleDecodeRgba(c.rle, expectedBytes);
      if (!rgba) {
        return { ok: false, error: "corrupt cel pixel data in .opix" };
      }
      cels.push({ layerId: c.layerId, frameIndex: c.frameIndex, rgba });
    }
  }
  const palette = Array.isArray(parsed.palette)
    ? parsed.palette
        .filter((c) => Array.isArray(c) && c.length === 4 && c.every((v) => Number.isInteger(v) && v >= 0 && v <= 255))
        .slice(0, 256)
    : [];
  const tags = Array.isArray(parsed.tags)
    ? parsed.tags.filter(
        (t) =>
          t &&
          typeof t.name === "string" &&
          Number.isInteger(t.from) &&
          Number.isInteger(t.to) &&
          t.from >= 0 &&
          t.to >= t.from &&
          t.to < frames.length
      )
    : [];
  return {
    ok: true,
    doc: {
      width,
      height,
      palette,
      layers,
      frames,
      tags,
      cels,
    },
  };
}

function rleEncodeRgba(rgba) {
  const out = [];
  let i = 0;
  while (i + 3 < rgba.length) {
    const r = rgba[i];
    const g = rgba[i + 1];
    const b = rgba[i + 2];
    const a = rgba[i + 3];
    let run = 1;
    while (
      i + run * 4 + 3 < rgba.length &&
      run < 65535 &&
      rgba[i + run * 4] === r &&
      rgba[i + run * 4 + 1] === g &&
      rgba[i + run * 4 + 2] === b &&
      rgba[i + run * 4 + 3] === a
    ) {
      run += 1;
    }
    out.push(run, r, g, b, a);
    i += run * 4;
  }
  return out;
}

function rleDecodeRgba(rle, expectedBytes) {
  if (rle.length % 5 !== 0) {
    return null;
  }
  const out = new Uint8ClampedArray(expectedBytes);
  let off = 0;
  for (let i = 0; i < rle.length; i += 5) {
    const run = rle[i];
    const r = rle[i + 1];
    const g = rle[i + 2];
    const b = rle[i + 3];
    const a = rle[i + 4];
    if (!Number.isInteger(run) || run <= 0 || off + run * 4 > expectedBytes) {
      return null;
    }
    for (let k = 0; k < run; k += 1) {
      out[off] = r & 255;
      out[off + 1] = g & 255;
      out[off + 2] = b & 255;
      out[off + 3] = a & 255;
      off += 4;
    }
  }
  return off === expectedBytes ? out : null;
}
