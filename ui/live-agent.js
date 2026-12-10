// Live Watchable Agent Painting controller for owo ui pixel (PIX-14).
// Manages animated agent cursor badge, subtle OwO Brass dirty-rect pulses,
// collapsible live action feed, Instant Human Takeover Lock (fail-closed),
// and single-keystroke Cmd+Z / Ctrl+Z atomic ActorId::Agent BatchId undo.

export const MAX_FEED_ENTRIES = 200;
export const MAX_PULSE_ENTRIES = 32;
export const MAX_AGENT_UNDO_BATCHES = 128;
export const DEFAULT_PULSE_DURATION_MS = 550;
export const CURSOR_LERP_DURATION_MS = 120;
export const CURSOR_IDLE_HIDE_MS = 4000;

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
    this.docId = typeof opts.docId === "string" ? opts.docId : "doc-active";
    this.renderer = opts.renderer || null;
    this.nowMs = typeof opts.nowMs === "function" ? opts.nowMs : () => Date.now();
    this.transport = typeof opts.transport === "function" ? opts.transport : null;
    this.onRestoreFramebuffer =
      typeof opts.onRestoreFramebuffer === "function" ? opts.onRestoreFramebuffer : null;
    this.onChange = typeof opts.onChange === "function" ? opts.onChange : null;

    this.takeover = new TakeoverLockState();
    this.feed = [];
    this.pulses = [];
    this.undoStack = [];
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
    const ts = Number.isFinite(ev.ts_ms) ? Math.trunc(ev.ts_ms) : Math.trunc(this.nowMs());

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
        timestampMs: ts,
        undone: false,
      });
      this._notifyChange();
      return { applied: false, error: writeCheck.error };
    }

    const isAgent = isAgentActor(actor);
    const dirtyRect = ev.dirty_rect || null;
    const hasRgba = ev.rgba instanceof Uint8ClampedArray || ev.rgba instanceof Uint8Array;
    const feedBatchId = Number.isInteger(ev.batch_id) ? ev.batch_id : isAgent ? this._nextSyntheticBatchId-- : null;

    // Capture pre-patch snapshot only if we may need a new agent batch entry; commit to undoStack after applyPatch succeeds.
    const needsSnapshot =
      isAgent &&
      hasRgba &&
      dirtyRect &&
      this.renderer &&
      !this._canExtendTopAgentBatch(feedBatchId, actor);
    const preSnapshot = needsSnapshot ? new Uint8ClampedArray(this.renderer.framebuffer) : null;

    let pixelDiffCount = 0;
    if (hasRgba && dirtyRect && this.renderer) {
      const patched = this.renderer.applyPatch(dirtyRect, ev.rgba);
      pixelDiffCount = Number.isInteger(ev.pixel_diff_count) && ev.pixel_diff_count >= 0 ? ev.pixel_diff_count : patched;
      if (isAgent && patched > 0) {
        this._recordOrExtendAgentBatch(feedBatchId, actor, ev.label || ev.kind || "paint_batch", dirtyRect, patched, preSnapshot);
      }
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

      const prevPos = this.cursor.visible ? this.getInterpolatedCursor(ts) : { x: targetX, y: targetY };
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
        movedAtMs: ts,
        updatedAtMs: ts,
      };

      if (dirtyRect && dirtyRect.w > 0 && dirtyRect.h > 0) {
        this._pushPulse({
          rect: { x: dirtyRect.x, y: dirtyRect.y, w: dirtyRect.w, h: dirtyRect.h },
          startedAtMs: ts,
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
      timestampMs: ts,
      undone: false,
    });

    this._notifyChange();
    return { applied: true, pixelDiffCount };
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

  /** Clear cached pre-burst undo snapshots and pulses (e.g. after a canvas dimension resize). */
  clearUndoHistory() {
    this.undoStack = [];
    this.pulses = [];
    this._notifyChange();
  }

  /** Synchronously revert the latest ActorId::Agent BatchId atomically in-memory. */
  undoLatestAgentBatchSync() {
    const target = selectLatestAgentBatch(this.undoStack);
    if (!target) {
      return { ok: false, error: "no_agent_batch_to_undo" };
    }
    if (
      this.renderer &&
      target.preBurstFramebuffer &&
      (target.canvasWidth !== this.renderer.canvasWidth ||
        target.canvasHeight !== this.renderer.canvasHeight ||
        target.preBurstFramebuffer.length !== this.renderer.canvasWidth * this.renderer.canvasHeight * 4)
    ) {
      return { ok: false, error: "dimension_mismatch" };
    }
    target.undone = true;
    const ts = Math.trunc(this.nowMs());

    // shortcut: restores full pre-burst framebuffer on Cmd+Z; per-pixel delta layers can replace this when multi-layer client compositing syncs with daemon undo.
    if (this.renderer && target.preBurstFramebuffer) {
      this.renderer.applyPatch(
        { x: 0, y: 0, w: this.renderer.canvasWidth, h: this.renderer.canvasHeight },
        target.preBurstFramebuffer
      );
      if (this.onRestoreFramebuffer) {
        this.onRestoreFramebuffer(target.preBurstFramebuffer);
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

  /** Single-keystroke Cmd+Z / Ctrl+Z atomic agent batch undo (local restore + daemon pixel.undo RPC). */
  async undoLatestAgentBatch() {
    const local = this.undoLatestAgentBatchSync();
    if (!local.ok) {
      return local;
    }
    return this._callRpc("pixel.undo", { doc_id: this.docId, actor: "human" }, local);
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

  _canExtendTopAgentBatch(batchId, actor) {
    const top = this.undoStack.length > 0 ? this.undoStack[this.undoStack.length - 1] : null;
    return Boolean(top && !top.undone && top.batchId === batchId && top.actor === actor);
  }

  _recordOrExtendAgentBatch(batchId, actor, label, dirtyRect, pixelDiffCount, preSnapshot) {
    if (this._canExtendTopAgentBatch(batchId, actor)) {
      const existing = this.undoStack[this.undoStack.length - 1];
      existing.pixelDiffCount += pixelDiffCount;
      existing.dirtyRect = _unionRects(existing.dirtyRect, dirtyRect);
      return;
    }
    this.undoStack.push({
      batchId,
      actor,
      label,
      preBurstFramebuffer: preSnapshot,
      canvasWidth: this.renderer ? this.renderer.canvasWidth : null,
      canvasHeight: this.renderer ? this.renderer.canvasHeight : null,
      dirtyRect: { x: dirtyRect.x, y: dirtyRect.y, w: dirtyRect.w, h: dirtyRect.h },
      pixelDiffCount,
      undone: false,
    });
    if (this.undoStack.length > MAX_AGENT_UNDO_BATCHES) {
      this.undoStack.splice(0, this.undoStack.length - MAX_AGENT_UNDO_BATCHES);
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
      return { ...baseResult, mode: "daemon", response };
    } catch (err) {
      return {
        ...baseResult,
        mode: "local_fallback",
        warning: err instanceof Error ? err.message : String(err),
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

function _unionRects(a, b) {
  if (!a) return { x: b.x, y: b.y, w: b.w, h: b.h };
  if (!b) return a;
  const x0 = Math.min(a.x, b.x);
  const y0 = Math.min(a.y, b.y);
  const x1 = Math.max(a.x + a.w, b.x + b.w);
  const y1 = Math.max(a.y + a.h, b.y + b.h);
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}
