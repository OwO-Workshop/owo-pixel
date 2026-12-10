// Live Watchable Agent Painting controller for owo ui pixel (PIX-14).
// Manages animated agent cursor badge, subtle OwO Brass dirty-rect pulses,
// collapsible live action feed, Instant Human Takeover Lock (fail-closed),
// and single-keystroke Cmd+Z / Ctrl+Z atomic ActorId::Agent BatchId undo.

import { unionDirtyRects } from "./history.js";

export const MAX_FEED_ENTRIES = 200;
export const MAX_PULSE_ENTRIES = 32;
export const MAX_AGENT_UNDO_BATCHES = 128;
export const MAX_AGENT_UNDO_BYTES = 16 * 1024 * 1024;
export const MAX_READ_REGION_DIM = 64;
export const DEFAULT_PULSE_DURATION_MS = 550;
export const CURSOR_LERP_DURATION_MS = 120;
export const CURSOR_IDLE_HIDE_MS = 4000;

/** Partition a DirtyRect into <= maxDim x maxDim tiles matching owo-pixeld MAX_READ_REGION_DIM (64). */
export function tileDirtyRect(rect, maxDim = MAX_READ_REGION_DIM) {
  if (
    !rect ||
    !Number.isInteger(rect.x) ||
    !Number.isInteger(rect.y) ||
    !Number.isInteger(rect.w) ||
    !Number.isInteger(rect.h) ||
    rect.w <= 0 ||
    rect.h <= 0
  ) {
    return [];
  }
  const step = Number.isInteger(maxDim) && maxDim > 0 ? maxDim : MAX_READ_REGION_DIM;
  const tiles = [];
  for (let ty = 0; ty < rect.h; ty += step) {
    const th = Math.min(step, rect.h - ty);
    for (let tx = 0; tx < rect.w; tx += step) {
      const tw = Math.min(step, rect.w - tx);
      tiles.push({
        x: rect.x + tx,
        y: rect.y + ty,
        w: tw,
        h: th,
        offsetX: tx,
        offsetY: ty,
      });
    }
  }
  return tiles;
}

/**
 * Fetch an arbitrary rectangular pixel region from owo-pixeld by chunking into <=64x64 pixel.read_region RPCs.
 * Shared by LiveAgentController hydration and .opix document open.
 */
export async function fetchRegionRgba(caller, opts) {
  const { docId, layerId, frameId, rect, resolvePaletteColor } = opts;
  const tiles = tileDirtyRect(rect, MAX_READ_REGION_DIM);
  if (tiles.length === 0) {
    return { ok: false, error: "empty_dirty_rect" };
  }
  const rgba = new Uint8ClampedArray(rect.w * rect.h * 4);
  for (const tile of tiles) {
    const params = {
      doc_id: docId,
      x: tile.x,
      y: tile.y,
      w: tile.w,
      h: tile.h,
      ...(Number.isInteger(layerId) ? { layer_id: layerId } : {}),
      ...(Number.isInteger(frameId) ? { frame_id: frameId } : {}),
    };
    const rawResp = await caller("/api/pixel/rpc", { method: "pixel.read_region", params });
    const payload = rawResp?.output || rawResp?.result || rawResp;
    const pixels = payload?.pixels;
    if (!Array.isArray(pixels) || pixels.length < tile.w * tile.h) {
      throw new Error("pixel.read_region returned truncated pixel array");
    }
    for (let py = 0; py < tile.h; py += 1) {
      for (let px = 0; px < tile.w; px += 1) {
        const pVal = pixels[py * tile.w + px];
        let color;
        if (Array.isArray(pVal) && pVal.length >= 4) {
          color = pVal;
        } else if (Number.isInteger(pVal) && typeof resolvePaletteColor === "function") {
          color = resolvePaletteColor(pVal) || [0, 0, 0, 0];
        } else {
          color = [0, 0, 0, 0];
        }
        const dstOff = ((tile.offsetY + py) * rect.w + (tile.offsetX + px)) * 4;
        rgba[dstOff] = color[0] & 255;
        rgba[dstOff + 1] = color[1] & 255;
        rgba[dstOff + 2] = color[2] & 255;
        rgba[dstOff + 3] = color[3] & 255;
      }
    }
  }
  return { ok: true, rgba, tiles: tiles.length };
}

const DEFAULT_AGENT_COLOR_HEX = "#C8A86B";
const DEFAULT_AGENT_COLOR_RGBA = Object.freeze([200, 168, 107, 255]);

const TOOL_GLYPHS = Object.freeze({
  pencil: "✎",
  eraser: "⌫",
  fill: "▣",
  line: "╱",
  rect: "▭",
  eyedropper: "◉",
  select: "⬚",
  noise: "✦",
});

/** Return true iff actor identifies an ActorId::Agent ("agent:<id>"). */
export function isAgentActor(actor) {
  return typeof actor === "string" && actor.startsWith("agent:");
}

/** Extract the human-readable agent session ID from "agent:<session>". */
export function extractAgentSessionId(actor) {
  if (!isAgentActor(actor)) {
    return "";
  }
  const suffix = actor.slice("agent:".length).trim();
  return suffix || "agent";
}

/** Deterministic integer cursor interpolation between two canvas pixel points (t clamped to [0, 1]). */
export function interpolateCursor(from, to, t) {
  const fx = Number.isFinite(from?.x) ? Math.trunc(from.x) : 0;
  const fy = Number.isFinite(from?.y) ? Math.trunc(from.y) : 0;
  const tx = Number.isFinite(to?.x) ? Math.trunc(to.x) : fx;
  const ty = Number.isFinite(to?.y) ? Math.trunc(to.y) : fy;

  const clampedT = typeof t === "number" && Number.isFinite(t) ? Math.max(0, Math.min(1, t)) : 1;
  return {
    x: Math.round(fx + (tx - fx) * clampedT),
    y: Math.round(fy + (ty - fy) * clampedT),
  };
}

/** Compute smooth OwO Brass dirty-rect pulse opacity in [0, 0.72]; 0 when expired. */
export function computePulseAlpha(pulse, nowMs) {
  if (!pulse || !Number.isFinite(pulse.startedAtMs) || !Number.isFinite(pulse.durationMs) || pulse.durationMs <= 0) {
    return 0;
  }
  const now = Number.isFinite(nowMs) ? nowMs : pulse.startedAtMs;
  const elapsed = now - pulse.startedAtMs;
  if (elapsed < 0 || elapsed >= pulse.durationMs) {
    return 0;
  }
  const remaining = 1 - elapsed / pulse.durationMs;
  return Number((0.72 * remaining * remaining).toFixed(4));
}

/** Select the latest active (non-undone) ActorId::Agent batch entry from a history stack. */
export function selectLatestAgentBatch(stack) {
  if (!Array.isArray(stack) || stack.length === 0) {
    return null;
  }
  for (let i = stack.length - 1; i >= 0; i -= 1) {
    const entry = stack[i];
    if (entry && !entry.undone && isAgentActor(entry.actor)) {
      return entry;
    }
  }
  return null;
}

function rgbTripleToHex(rgb) {
  return (
    "#" +
    [rgb[0], rgb[1], rgb[2]]
      .map((c) => (Number(c) & 255).toString(16).padStart(2, "0"))
      .join("")
      .toUpperCase()
  );
}

function normalizeColorHex(color, fallbackRgba) {
  if (typeof color === "string" && /^#[0-9a-fA-F]{6}$/.test(color.trim())) {
    return color.trim().toUpperCase();
  }
  if (Array.isArray(color) && color.length >= 3) {
    return rgbTripleToHex(color);
  }
  if (fallbackRgba && fallbackRgba.length >= 4 && fallbackRgba[3] > 0) {
    return rgbTripleToHex(fallbackRgba);
  }
  return DEFAULT_AGENT_COLOR_HEX;
}

function sampleFirstOpaqueRgba(rgba) {
  if (!(rgba instanceof Uint8ClampedArray || rgba instanceof Uint8Array)) {
    return DEFAULT_AGENT_COLOR_RGBA;
  }
  for (let i = 0; i + 3 < rgba.length; i += 4) {
    if (rgba[i + 3] > 0) {
      return [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
    }
  }
  return DEFAULT_AGENT_COLOR_RGBA;
}

/**
 * Deterministic Instant Human Takeover Lock state machine mirroring crates/owo-pixeld/src/takeover.rs.
 * Hard fail-closed invariant: allowAgentRelease is always false; only "human" may engage, release,
 * or write while the takeover lock is active.
 */
export class TakeoverLockState {
  constructor() {
    this.active = false;
    this.owner = null;
    this.reason = null;
    this.engagedAtMs = null;
    this.lastHumanActivityMs = null;
    this.allowAgentRelease = false;
  }

  engage(actor, reason = "pointer_down", nowMs = Date.now()) {
    if (actor !== "human") {
      return { ok: false, error: "agent_lock_release_denied", snapshot: this.snapshot() };
    }
    const ts = Number.isFinite(nowMs) ? Math.trunc(nowMs) : 0;
    if (!this.active) {
      this.active = true;
      this.owner = "human";
      this.engagedAtMs = ts;
    }
    this.lastHumanActivityMs = ts;
    this.reason = typeof reason === "string" && reason.trim() ? reason.trim().slice(0, 128) : "pointer_down";
    return { ok: true, snapshot: this.snapshot() };
  }

  release(actor, nowMs = Date.now()) {
    if (actor !== "human") {
      return { ok: false, error: "agent_lock_release_denied", snapshot: this.snapshot() };
    }
    this.active = false;
    this.owner = null;
    this.reason = null;
    this.engagedAtMs = null;
    this.lastHumanActivityMs = Number.isFinite(nowMs) ? Math.trunc(nowMs) : null;
    return { ok: true, snapshot: this.snapshot() };
  }

  syncFromDaemon(takeoverActive, reason = null, nowMs = Date.now()) {
    if (typeof takeoverActive !== "boolean") {
      return this.snapshot();
    }
    if (takeoverActive) {
      return this.engage("human", reason || "daemon_sync", nowMs).snapshot;
    }
    return this.release("human", nowMs).snapshot;
  }

  checkWriteAllowed(actor) {
    // Fail closed: any non-"human" actor (including "agent:*" and "unknown") is blocked while locked.
    if (this.active && actor !== "human") {
      return {
        ok: false,
        error: "human_takeover_active",
        owner: this.owner || "human",
        engagedAtMs: this.engagedAtMs ?? 0,
      };
    }
    return { ok: true };
  }

  snapshot() {
    return {
      active: this.active,
      owner: this.owner,
      reason: this.reason,
      engagedAtMs: this.engagedAtMs,
      lastHumanActivityMs: this.lastHumanActivityMs,
      allowAgentRelease: false,
    };
  }
}

/**
 * Live-watchable agent painting controller coordinating Canvas2D overlays,
 * collapsible action feed, Instant Human Takeover Lock, and atomic Cmd+Z batch undo.
 */
export class LiveAgentController {
  constructor(options) {
    const opts = options && typeof options === "object" ? options : {};
    this.docId = typeof opts.docId === "string" && opts.docId.trim() ? opts.docId.trim() : null;
    this.renderer = opts.renderer || null;
    this.nowMs = typeof opts.nowMs === "function" ? opts.nowMs : () => Date.now();
    this.transport = typeof opts.transport === "function" ? opts.transport : null;
    this.onApplyPatch = typeof opts.onApplyPatch === "function" ? opts.onApplyPatch : null;
    this.onApplyUndoDelta =
      typeof opts.onApplyUndoDelta === "function" ? opts.onApplyUndoDelta : null;
    this.onResolvePaletteColor =
      typeof opts.onResolvePaletteColor === "function" ? opts.onResolvePaletteColor : null;
    this.onRestoreFramebuffer =
      typeof opts.onRestoreFramebuffer === "function" ? opts.onRestoreFramebuffer : null;
    this.onRpcError = typeof opts.onRpcError === "function" ? opts.onRpcError : null;
    this.onChange = typeof opts.onChange === "function" ? opts.onChange : null;

    this.takeover = new TakeoverLockState();
    this.feed = [];
    this.pulses = [];
    this.undoStack = [];
    this._undoBytes = 0;
    this._nextSyntheticBatchId = -1;
    this.cursor = {
      visible: false,
      actor: null,
      sessionId: "",
      tool: "pencil",
      toolGlyph: TOOL_GLYPHS.pencil,
      colorHex: DEFAULT_AGENT_COLOR_HEX,
      fromX: 0,
      fromY: 0,
      targetX: 0,
      targetY: 0,
      movedAtMs: 0,
      updatedAtMs: 0,
    };
  }

  /** Handle an incoming normalized PixelEventNotification from DirtyRectStreamClient. */
  handlePixelEvent(ev) {
    if (!ev || typeof ev !== "object") {
      return { applied: false, error: "invalid_event" };
    }
    const actor = typeof ev.actor === "string" ? ev.actor : "unknown";
    // Anchor animations & pulses to local monotonic clock (immune to daemon ts_ms clock skew).
    const localNow = Math.trunc(this.nowMs());
    const feedTs =
      Number.isFinite(ev.ts_ms) && ev.ts_ms >= 0 ? Math.trunc(ev.ts_ms) : localNow;

    const writeCheck = this.takeover.checkWriteAllowed(actor);
    if (!writeCheck.ok) {
      this._pushFeed({
        seq: ev.seq ?? null,
        batchId: ev.batch_id ?? null,
        actor,
        kind: "blocked",
        label: `Blocked (${ev.label || ev.kind || "paint_batch"})`,
        tool: ev.tool || "pencil",
        pixelDiffCount: 0,
        dirtyRect: ev.dirty_rect || null,
        timestampMs: feedTs,
        undone: false,
      });
      this._notifyChange();
      return { applied: false, error: writeCheck.error };
    }

    const isAgent = isAgentActor(actor);
    const dirtyRect = ev.dirty_rect || null;
    const hasRgba = ev.rgba instanceof Uint8ClampedArray || ev.rgba instanceof Uint8Array;
    if (hasRgba) {
      if (
        !dirtyRect ||
        !Number.isInteger(dirtyRect.w) ||
        !Number.isInteger(dirtyRect.h) ||
        dirtyRect.w <= 0 ||
        dirtyRect.h <= 0 ||
        ev.rgba.length < dirtyRect.w * dirtyRect.h * 4
      ) {
        return { applied: false, error: "invalid_rgba_length" };
      }
    }

    const feedBatchId = Number.isInteger(ev.batch_id) ? ev.batch_id : isAgent ? this._nextSyntheticBatchId-- : null;

    let pixelDiffCount = 0;
    let hydrationPromise = null;
    if (hasRgba && dirtyRect) {
      pixelDiffCount = this._applyPatchWithDelta(dirtyRect, ev.rgba, {
        actor,
        isAgent,
        batchId: feedBatchId,
        label: ev.label || ev.kind || "paint_batch",
        layerId: ev.layer_id ?? null,
        frameId: ev.frame_id ?? null,
        pixelDiffCountHint: ev.pixel_diff_count,
      });
    } else if (
      isAgent &&
      !hasRgba &&
      ev.kind !== "undone" &&
      ev.kind !== "redone" &&
      dirtyRect &&
      dirtyRect.w > 0 &&
      dirtyRect.h > 0 &&
      this._resolveTransport()
    ) {
      pixelDiffCount =
        Number.isInteger(ev.pixel_diff_count) && ev.pixel_diff_count >= 0
          ? ev.pixel_diff_count
          : dirtyRect.w * dirtyRect.h;
      hydrationPromise = this.hydrateDirtyRectFromDaemon({
        ...ev,
        batch_id: feedBatchId,
        actor,
      });
    } else if (Number.isInteger(ev.pixel_diff_count) && ev.pixel_diff_count >= 0) {
      pixelDiffCount = ev.pixel_diff_count;
    } else if (dirtyRect && dirtyRect.w > 0 && dirtyRect.h > 0) {
      pixelDiffCount = dirtyRect.w * dirtyRect.h;
    }

    if (isAgent) {
      const toolId = typeof ev.tool === "string" && ev.tool.trim() ? ev.tool.trim().toLowerCase() : "pencil";
      const colorHex = normalizeColorHex(ev.color, hasRgba ? sampleFirstOpaqueRgba(ev.rgba) : null);
      const targetX = Number.isInteger(ev.cursor?.x)
        ? ev.cursor.x
        : dirtyRect
          ? dirtyRect.x + Math.floor(dirtyRect.w / 2)
          : this.cursor.targetX;
      const targetY = Number.isInteger(ev.cursor?.y)
        ? ev.cursor.y
        : dirtyRect
          ? dirtyRect.y + Math.floor(dirtyRect.h / 2)
          : this.cursor.targetY;

      const prevPos = this.cursor.visible ? this.getInterpolatedCursor(localNow) : { x: targetX, y: targetY };
      this.cursor = {
        visible: true,
        actor,
        sessionId: extractAgentSessionId(actor),
        tool: toolId,
        toolGlyph: TOOL_GLYPHS[toolId] || TOOL_GLYPHS.pencil,
        colorHex,
        fromX: prevPos.x,
        fromY: prevPos.y,
        targetX,
        targetY,
        movedAtMs: localNow,
        updatedAtMs: localNow,
      };

      if (dirtyRect && dirtyRect.w > 0 && dirtyRect.h > 0) {
        this._pushPulse({
          rect: { x: dirtyRect.x, y: dirtyRect.y, w: dirtyRect.w, h: dirtyRect.h },
          startedAtMs: localNow,
          durationMs: DEFAULT_PULSE_DURATION_MS,
        });
      }
    }

    this._pushFeed({
      seq: ev.seq ?? null,
      batchId: feedBatchId,
      actor,
      kind: ev.kind || "paint_batch",
      label: ev.label || ev.kind || "paint_batch",
      tool: ev.tool || "pencil",
      pixelDiffCount,
      dirtyRect,
      timestampMs: feedTs,
      undone: false,
    });

    this._notifyChange();
    return {
      applied: true,
      pixelDiffCount,
      ...(hydrationPromise ? { pendingHydration: true, hydrationPromise } : {}),
    };
  }

  /** Fetch missing dirty_rect pixels from owo-pixeld via chunked pixel.read_region (<=64x64 tiles). */
  async hydrateDirtyRectFromDaemon(ev) {
    const dirtyRect = ev?.dirty_rect;
    const docId = (typeof ev?.doc_id === "string" && ev.doc_id) || this.docId;
    if (!dirtyRect || !docId) {
      return { ok: false, error: "missing_dirty_rect_or_doc_id" };
    }
    const caller = this._resolveTransport();
    if (!caller) {
      return { ok: false, error: "no_daemon_transport" };
    }
    const startWidth = this.renderer ? this.renderer.canvasWidth : null;
    const startHeight = this.renderer ? this.renderer.canvasHeight : null;

    let fetched;
    try {
      fetched = await fetchRegionRgba(caller, {
        docId,
        layerId: ev.layer_id,
        frameId: ev.frame_id,
        rect: dirtyRect,
        resolvePaletteColor: this.onResolvePaletteColor,
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (this.onRpcError) {
        this.onRpcError("pixel.read_region", msg);
      }
      return { ok: false, mode: "daemon_error", error: msg };
    }
    if (!fetched.ok) {
      return fetched;
    }

    // Abort stale hydration if document switched or canvas was resized while RPCs were in flight.
    if (
      (this.docId && this.docId !== docId) ||
      (this.renderer && (this.renderer.canvasWidth !== startWidth || this.renderer.canvasHeight !== startHeight))
    ) {
      return { ok: false, error: "stale_hydration_discarded" };
    }

    const actor = typeof ev.actor === "string" ? ev.actor : "unknown";
    const patched = this._applyPatchWithDelta(dirtyRect, fetched.rgba, {
      actor,
      isAgent: isAgentActor(actor),
      batchId: Number.isInteger(ev.batch_id) ? ev.batch_id : null,
      label: ev.label || ev.kind || "paint_batch",
      layerId: ev.layer_id ?? null,
      frameId: ev.frame_id ?? null,
      pixelDiffCountHint: ev.pixel_diff_count,
    });
    this._notifyChange();
    return { ok: true, patched, tiles: fetched.tiles, rgba: fetched.rgba };
  }

  _applyPatchWithDelta(dirtyRect, rgba, meta) {
    let deltas = null;
    let patched = 0;
    let layerId = meta.layerId;
    let frameIndex = 0;

    if (this.onApplyPatch) {
      const applied = this.onApplyPatch(dirtyRect, rgba, meta);
      if (applied && typeof applied === "object") {
        deltas = applied.deltas instanceof Map ? applied.deltas : null;
        patched = Number.isInteger(applied.patched) ? applied.patched : 0;
        if (Number.isInteger(applied.layerId)) {
          layerId = applied.layerId;
        }
        if (Number.isInteger(applied.frameIndex)) {
          frameIndex = applied.frameIndex;
        }
      }
    } else if (this.renderer) {
      const cw = this.renderer.canvasWidth;
      const ch = this.renderer.canvasHeight;
      const fb = this.renderer.framebuffer;
      deltas = new Map();
      for (let dy = 0; dy < dirtyRect.h; dy += 1) {
        const cy = dirtyRect.y + dy;
        if (cy < 0 || cy >= ch) {
          continue;
        }
        for (let dx = 0; dx < dirtyRect.w; dx += 1) {
          const cx = dirtyRect.x + dx;
          if (cx < 0 || cx >= cw) {
            continue;
          }
          const srcOff = (dy * dirtyRect.w + dx) * 4;
          const dstOff = (cy * cw + cx) * 4;
          const ar = rgba[srcOff];
          const ag = rgba[srcOff + 1];
          const ab = rgba[srcOff + 2];
          const aa = rgba[srcOff + 3];
          const br = fb[dstOff];
          const bg = fb[dstOff + 1];
          const bb = fb[dstOff + 2];
          const ba = fb[dstOff + 3];
          if (br !== ar || bg !== ag || bb !== ab || ba !== aa) {
            deltas.set(dstOff, [br, bg, bb, ba, ar, ag, ab, aa]);
          }
        }
      }
      patched = this.renderer.applyPatch(dirtyRect, rgba);
    }

    const pixelDiffCount =
      Number.isInteger(meta.pixelDiffCountHint) && meta.pixelDiffCountHint >= 0
        ? meta.pixelDiffCountHint
        : patched;
    if (meta.isAgent && patched > 0 && deltas && deltas.size > 0) {
      this._recordOrExtendAgentBatch(
        meta.batchId,
        meta.actor,
        meta.label,
        dirtyRect,
        pixelDiffCount,
        deltas,
        layerId,
        frameIndex
      );
    }
    return pixelDiffCount;
  }

  /** Synchronize takeover lock state from an incoming daemon pixel.lock.changed event. */
  syncLockFromDaemon(ev) {
    if (!ev || typeof ev.takeover_active !== "boolean") {
      return this.takeover.snapshot();
    }
    const ts = Number.isFinite(ev.ts_ms) ? Math.trunc(ev.ts_ms) : Math.trunc(this.nowMs());
    const snap = this.takeover.syncFromDaemon(ev.takeover_active, ev.label || null, ts);
    this._notifyChange();
    return snap;
  }

  /** Engage Instant Human Takeover Lock (pointerdown / Esc) and notify owo-pixeld. */
  async engageTakeover(reason = "pointer_down") {
    const ts = Math.trunc(this.nowMs());
    const normalizedReason = typeof reason === "string" && reason.trim() ? reason.trim().slice(0, 128) : "pointer_down";
    const alreadyActiveSameReason = this.takeover.active && this.takeover.reason === normalizedReason;
    const local = this.takeover.engage("human", normalizedReason, ts);

    // Avoid flooding the Live Feed or daemon RPCs when already locked for the same reason.
    if (alreadyActiveSameReason) {
      return { ok: true, mode: "local", alreadyActive: true, snapshot: local.snapshot };
    }

    this._pushFeed({
      seq: null,
      batchId: null,
      actor: "human",
      kind: "takeover_engaged",
      label: `Human takeover (${local.snapshot.reason})`,
      tool: "lock",
      pixelDiffCount: 0,
      dirtyRect: null,
      timestampMs: ts,
      undone: false,
    });
    this._notifyChange();

    return this._callRpc(
      "pixel.lock_engage",
      { actor: "human", reason: local.snapshot.reason },
      { ok: true, snapshot: local.snapshot }
    );
  }

  /** Release Instant Human Takeover Lock (human actor only; agents fail closed). */
  async releaseTakeover(actor = "human") {
    const ts = Math.trunc(this.nowMs());
    const local = this.takeover.release(actor, ts);
    if (!local.ok) {
      return local;
    }
    this._pushFeed({
      seq: null,
      batchId: null,
      actor: "human",
      kind: "takeover_released",
      label: "Human takeover released",
      tool: "unlock",
      pixelDiffCount: 0,
      dirtyRect: null,
      timestampMs: ts,
      undone: false,
    });
    this._notifyChange();

    return this._callRpc("pixel.lock_release", { actor: "human" }, { ok: true, snapshot: local.snapshot });
  }

  /** Clear cached delta undo entries and pulses (e.g. after a canvas dimension resize). */
  clearUndoHistory() {
    this.undoStack = [];
    this._undoBytes = 0;
    this.pulses = [];
    this._notifyChange();
  }

  /** Mark feed items matching (batchId, actor) as undone/active. */
  markFeedBatchUndone(batchId, actor, undone = true) {
    for (const item of this.feed) {
      if (item.batchId === batchId && (!actor || item.actor === actor)) {
        item.undone = Boolean(undone);
      }
    }
    this._notifyChange();
  }

  /** Synchronously revert the latest ActorId::Agent BatchId atomically using compact per-pixel deltas. */
  undoLatestAgentBatchSync() {
    const target = selectLatestAgentBatch(this.undoStack);
    if (!target) {
      return { ok: false, error: "no_agent_batch_to_undo" };
    }
    if (
      this.renderer &&
      (target.canvasWidth !== this.renderer.canvasWidth ||
        target.canvasHeight !== this.renderer.canvasHeight)
    ) {
      return { ok: false, error: "dimension_mismatch" };
    }
    target.undone = true;
    const ts = Math.trunc(this.nowMs());

    if (this.onApplyUndoDelta) {
      this.onApplyUndoDelta(target);
    } else if (this.renderer && target.deltas instanceof Map) {
      const fb = this.renderer.framebuffer;
      for (const [off, pair] of target.deltas) {
        if (off >= 0 && off + 3 < fb.length) {
          fb[off] = pair[0];
          fb[off + 1] = pair[1];
          fb[off + 2] = pair[2];
          fb[off + 3] = pair[3];
        }
      }
      this.renderer.scheduleRender();
      if (this.onRestoreFramebuffer) {
        this.onRestoreFramebuffer(fb);
      }
    }

    for (const item of this.feed) {
      if (item.batchId === target.batchId && item.actor === target.actor) {
        item.undone = true;
      }
    }
    const batchLabel = target.batchId >= 0 ? `#${target.batchId}` : "(unbatched)";
    this._pushFeed({
      seq: null,
      batchId: target.batchId,
      actor: "human",
      kind: "undo_agent_batch",
      label: `Cmd+Z reverted batch ${batchLabel} (${extractAgentSessionId(target.actor)})`,
      tool: "undo",
      pixelDiffCount: target.pixelDiffCount,
      dirtyRect: target.dirtyRect,
      timestampMs: ts,
      undone: false,
    });
    this._notifyChange();

    return {
      ok: true,
      batchId: target.batchId,
      actor: target.actor,
      label: target.label,
    };
  }

  /** Single-keystroke Cmd+Z / Ctrl+Z atomic agent batch undo (local delta restore + daemon pixel.undo RPC). */
  async undoLatestAgentBatch() {
    const local = this.undoLatestAgentBatchSync();
    if (!local.ok) {
      return local;
    }
    if (!this.docId) {
      return { ...local, mode: "local" };
    }
    const params = {
      doc_id: this.docId,
      actor: "human",
      ...(Number.isInteger(local.batchId) && local.batchId >= 0 ? { batch_id: local.batchId } : {}),
    };
    return this._callRpc("pixel.undo", params, local);
  }

  /** Return interpolated canvas pixel coordinates for the animated agent cursor at nowMs. */
  getInterpolatedCursor(nowMs = this.nowMs()) {
    const t = CURSOR_LERP_DURATION_MS > 0 ? (nowMs - this.cursor.movedAtMs) / CURSOR_LERP_DURATION_MS : 1;
    return interpolateCursor(
      { x: this.cursor.fromX, y: this.cursor.fromY },
      { x: this.cursor.targetX, y: this.cursor.targetY },
      t
    );
  }

  /** Prune expired brass pulses in one pass and build the Canvas2D overlay snapshot at nowMs. */
  getOverlayState(nowMs = this.nowMs()) {
    const now = Number.isFinite(nowMs) ? nowMs : 0;
    const activePulses = [];
    const keptPulses = [];
    for (const p of this.pulses) {
      const alpha = computePulseAlpha(p, now);
      if (alpha > 0) {
        keptPulses.push(p);
        activePulses.push({ rect: p.rect, alpha });
      }
    }
    this.pulses = keptPulses;

    let cursorOverlay = null;
    if (this.cursor.visible && now - this.cursor.updatedAtMs <= CURSOR_IDLE_HIDE_MS) {
      const pos = this.getInterpolatedCursor(now);
      cursorOverlay = {
        x: pos.x,
        y: pos.y,
        sessionId: this.cursor.sessionId,
        tool: this.cursor.tool,
        toolGlyph: this.cursor.toolGlyph,
        colorHex: this.cursor.colorHex,
      };
    }
    return {
      cursor: cursorOverlay,
      pulses: activePulses,
      hasActiveAnimations:
        activePulses.length > 0 || (cursorOverlay !== null && now - this.cursor.movedAtMs < CURSOR_LERP_DURATION_MS),
    };
  }

  _canExtendTopAgentBatch(batchId, actor, layerId = null, frameIndex = 0) {
    const top = this.undoStack.length > 0 ? this.undoStack[this.undoStack.length - 1] : null;
    return Boolean(
      top &&
        !top.undone &&
        top.batchId === batchId &&
        top.actor === actor &&
        top.layerId === (Number.isInteger(layerId) ? layerId : null) &&
        top.frameIndex === (Number.isInteger(frameIndex) ? frameIndex : 0)
    );
  }

  _recordOrExtendAgentBatch(batchId, actor, label, dirtyRect, pixelDiffCount, deltas, layerId, frameIndex) {
    if (this._canExtendTopAgentBatch(batchId, actor, layerId, frameIndex)) {
      const existing = this.undoStack[this.undoStack.length - 1];
      const oldBytes = existing.bytes || 0;
      for (const [off, pair] of deltas) {
        const cur = existing.deltas.get(off);
        if (cur) {
          cur[4] = pair[4];
          cur[5] = pair[5];
          cur[6] = pair[6];
          cur[7] = pair[7];
        } else {
          existing.deltas.set(off, pair.slice());
        }
      }
      existing.pixelDiffCount += pixelDiffCount;
      existing.dirtyRect = unionDirtyRects(existing.dirtyRect, dirtyRect);
      existing.bytes = 128 + existing.deltas.size * 32;
      this._undoBytes += existing.bytes - oldBytes;
      this._enforceUndoBounds();
      return;
    }
    const copied = new Map();
    for (const [off, pair] of deltas) {
      copied.set(off, pair.slice());
    }
    const bytes = 128 + copied.size * 32;
    this.undoStack.push({
      batchId,
      actor,
      label,
      deltas: copied,
      bytes,
      layerId: Number.isInteger(layerId) ? layerId : null,
      frameIndex: Number.isInteger(frameIndex) ? frameIndex : 0,
      canvasWidth: this.renderer ? this.renderer.canvasWidth : null,
      canvasHeight: this.renderer ? this.renderer.canvasHeight : null,
      dirtyRect: { x: dirtyRect.x, y: dirtyRect.y, w: dirtyRect.w, h: dirtyRect.h },
      pixelDiffCount,
      undone: false,
    });
    this._undoBytes += bytes;
    this._enforceUndoBounds();
  }

  _enforceUndoBounds() {
    while (this.undoStack.length > MAX_AGENT_UNDO_BATCHES) {
      const dropped = this.undoStack.shift();
      this._undoBytes = Math.max(0, this._undoBytes - (dropped?.bytes || 0));
    }
    while (this._undoBytes > MAX_AGENT_UNDO_BYTES && this.undoStack.length > 1) {
      const dropped = this.undoStack.shift();
      this._undoBytes = Math.max(0, this._undoBytes - (dropped?.bytes || 0));
    }
  }

  _pushPulse(pulse) {
    this.pulses.push(pulse);
    if (this.pulses.length > MAX_PULSE_ENTRIES) {
      this.pulses.splice(0, this.pulses.length - MAX_PULSE_ENTRIES);
    }
  }

  _pushFeed(entry) {
    this.feed.push(entry);
    if (this.feed.length > MAX_FEED_ENTRIES) {
      this.feed.splice(0, this.feed.length - MAX_FEED_ENTRIES);
    }
  }

  async _callRpc(method, params, baseResult) {
    const caller = this._resolveTransport();
    if (!caller) {
      return { ...baseResult, mode: "local" };
    }
    try {
      const response = await caller("/api/pixel/rpc", { method, params });
      if (response && response.ok === false) {
        const msg =
          typeof response.error === "string"
            ? response.error
            : response.error?.message || `daemon rejected ${method}`;
        if (this.onRpcError) {
          this.onRpcError(method, msg);
        }
        return {
          ...baseResult,
          ok: false,
          localApplied: Boolean(baseResult?.ok),
          mode: "daemon_error",
          error: msg,
          response,
        };
      }
      return { ...baseResult, mode: "daemon", response };
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (this.onRpcError) {
        this.onRpcError(method, msg);
      }
      return {
        ...baseResult,
        ok: false,
        localApplied: Boolean(baseResult?.ok),
        mode: "daemon_error",
        error: msg,
      };
    }
  }

  _resolveTransport() {
    if (this.transport) {
      return this.transport;
    }
    const owo = typeof globalThis.OwOUI === "object" ? globalThis.OwOUI : null;
    if (owo && typeof owo.transport === "function" && owo.transport() !== "offline" && typeof owo.call === "function") {
      return (endpoint, body) => owo.call(endpoint, body);
    }
    return null;
  }

  _notifyChange() {
    if (this.onChange) {
      this.onChange();
    }
  }
}
