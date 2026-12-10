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

function normalizeColorHex(color, fallbackRgba) {
  if (typeof color === "string" && /^#[0-9a-fA-F]{6}$/.test(color.trim())) {
    return color.trim().toUpperCase();
  }
  if (Array.isArray(color) && color.length >= 3) {
    return (
      "#" +
      color
        .slice(0, 3)
        .map((c) => (Number(c) & 255).toString(16).padStart(2, "0"))
        .join("")
        .toUpperCase()
    );
  }
  if (fallbackRgba && fallbackRgba.length >= 4 && fallbackRgba[3] > 0) {
    return (
      "#" +
      [fallbackRgba[0], fallbackRgba[1], fallbackRgba[2]]
        .map((c) => (c & 255).toString(16).padStart(2, "0"))
        .join("")
        .toUpperCase()
    );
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
 * Hard fail-closed invariant: allowAgentRelease is always false; agents can NEVER engage or release.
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
    if (this.active && isAgentActor(actor)) {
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

    // Fail-closed: block agent mutations while Instant Human Takeover Lock is active.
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

    // Capture exact pre-burst framebuffer snapshot BEFORE applying the first patch of a new Agent BatchId.
    if (isAgent && hasRgba && dirtyRect && this.renderer) {
      const batchKey = Number.isInteger(ev.batch_id) ? ev.batch_id : -(ev.seq || this.undoStack.length + 1);
      this._recordOrExtendAgentBatch(batchKey, actor, ev.label || ev.kind || "paint_batch", dirtyRect, ts);
    }

    let pixelDiffCount = 0;
    if (Number.isInteger(ev.pixel_diff_count) && ev.pixel_diff_count >= 0) {
      pixelDiffCount = ev.pixel_diff_count;
    } else if (dirtyRect && dirtyRect.w > 0 && dirtyRect.h > 0) {
      pixelDiffCount = dirtyRect.w * dirtyRect.h;
    }

    if (hasRgba && dirtyRect && this.renderer) {
      const patched = this.renderer.applyPatch(dirtyRect, ev.rgba);
      if (!Number.isInteger(ev.pixel_diff_count)) {
        pixelDiffCount = patched;
      }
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
          actor,
          batchId: ev.batch_id ?? null,
        });
      }
    }

    this._pushFeed({
      seq: ev.seq ?? null,
      batchId: ev.batch_id ?? null,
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
    const local = this.takeover.engage("human", reason, ts);
    if (!local.ok) {
      return local;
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

    const caller = this._resolveTransport();
    if (!caller) {
      return { ok: true, mode: "local", snapshot: local.snapshot };
    }
    try {
      const response = await caller("/api/pixel/rpc", {
        method: "pixel.lock_engage",
        params: { actor: "human", reason: local.snapshot.reason },
      });
      return { ok: true, mode: "daemon", snapshot: local.snapshot, response };
    } catch (err) {
      return {
        ok: true,
        mode: "local_fallback",
        snapshot: local.snapshot,
        warning: err instanceof Error ? err.message : String(err),
      };
    }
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

    const caller = this._resolveTransport();
    if (!caller) {
      return { ok: true, mode: "local", snapshot: local.snapshot };
    }
    try {
      const response = await caller("/api/pixel/rpc", {
        method: "pixel.lock_release",
        params: { actor: "human" },
      });
      return { ok: true, mode: "daemon", snapshot: local.snapshot, response };
    } catch (err) {
      return {
        ok: true,
        mode: "local_fallback",
        snapshot: local.snapshot,
        warning: err instanceof Error ? err.message : String(err),
      };
    }
  }

  /** Synchronously revert the latest ActorId::Agent BatchId atomically in-memory. */
  undoLatestAgentBatchSync() {
    const target = selectLatestAgentBatch(this.undoStack);
    if (!target) {
      return { ok: false, error: "no_agent_batch_to_undo" };
    }
    target.undone = true;
    const ts = Math.trunc(this.nowMs());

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
    this._pushFeed({
      seq: null,
      batchId: target.batchId,
      actor: "human",
      kind: "undo_agent_batch",
      label: `Cmd+Z reverted batch #${target.batchId} (${extractAgentSessionId(target.actor)})`,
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
    const caller = this._resolveTransport();
    if (!caller) {
      return { ...local, mode: "local" };
    }
    try {
      const response = await caller("/api/pixel/rpc", {
        method: "pixel.undo",
        params: { doc_id: this.docId, actor: "human", batch_id: local.batchId },
      });
      return { ...local, mode: "daemon", response };
    } catch (err) {
      return {
        ...local,
        mode: "local_fallback",
        warning: err instanceof Error ? err.message : String(err),
      };
    }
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

  /** Prune expired brass pulses and build the Canvas2D overlay state snapshot at nowMs. */
  getOverlayState(nowMs = this.nowMs()) {
    const now = Number.isFinite(nowMs) ? nowMs : 0;
    const activePulses = [];
    for (const p of this.pulses) {
      const alpha = computePulseAlpha(p, now);
      if (alpha > 0) {
        activePulses.push({ rect: p.rect, alpha });
      }
    }
    // Prune expired pulses in-place so memory stays bounded.
    this.pulses = this.pulses.filter((p) => computePulseAlpha(p, now) > 0);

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
      hasActiveAnimations: activePulses.length > 0 || (cursorOverlay !== null && now - this.cursor.movedAtMs < CURSOR_LERP_DURATION_MS),
    };
  }

  _recordOrExtendAgentBatch(batchId, actor, label, dirtyRect, timestampMs) {
    const existing = this.undoStack.length > 0 ? this.undoStack[this.undoStack.length - 1] : null;
    if (existing && !existing.undone && existing.batchId === batchId && existing.actor === actor) {
      existing.eventCount += 1;
      existing.pixelDiffCount += dirtyRect.w * dirtyRect.h;
      existing.dirtyRect = _unionRects(existing.dirtyRect, dirtyRect);
      existing.timestampMs = timestampMs;
      return;
    }
    const snapshot = new Uint8ClampedArray(this.renderer.framebuffer);
    this.undoStack.push({
      batchId,
      actor,
      label,
      preBurstFramebuffer: snapshot,
      dirtyRect: { x: dirtyRect.x, y: dirtyRect.y, w: dirtyRect.w, h: dirtyRect.h },
      pixelDiffCount: dirtyRect.w * dirtyRect.h,
      eventCount: 1,
      timestampMs,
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
