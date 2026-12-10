// DirtyRect incremental event stream client subscribed to owo-pixeld notifications.
// Matches crates/owo-pixeld/src/engine.rs PixelEventNotification envelopes.

export const TOPIC_DIRTY_RECT = "pixel.dirty_rect";
export const TOPIC_DOC_CHANGED = "pixel.doc.changed";
export const TOPIC_LOCK_CHANGED = "pixel.lock.changed";

/** Validate and normalize a PixelEventNotification payload; returns null if malformed. */
export function parsePixelEvent(raw) {
  if (!raw || typeof raw !== "object") {
    return null;
  }
  const topic = typeof raw.topic === "string" ? raw.topic : "";
  if (topic !== TOPIC_DIRTY_RECT && topic !== TOPIC_DOC_CHANGED && topic !== TOPIC_LOCK_CHANGED) {
    return null;
  }
  const seq = Number.isInteger(raw.seq) && raw.seq >= 0 ? raw.seq : null;
  if (seq === null) {
    return null;
  }
  const revision = Number.isInteger(raw.revision) && raw.revision >= 0 ? raw.revision : 0;

  let dirtyRect = null;
  if (raw.dirty_rect && typeof raw.dirty_rect === "object") {
    const { x, y, w, h } = raw.dirty_rect;
    if (Number.isInteger(x) && Number.isInteger(y) && Number.isInteger(w) && Number.isInteger(h)) {
      dirtyRect = { x, y, w, h };
    }
  }

  let rgba = null;
  if (raw.rgba instanceof Uint8ClampedArray || raw.rgba instanceof Uint8Array) {
    rgba = raw.rgba;
  } else if (Array.isArray(raw.rgba)) {
    rgba = new Uint8ClampedArray(raw.rgba);
  }
  if (rgba !== null) {
    if (!dirtyRect || dirtyRect.w <= 0 || dirtyRect.h <= 0) {
      return null;
    }
    if (rgba.length < dirtyRect.w * dirtyRect.h * 4) {
      return null;
    }
  }

  let cursor = null;
  if (raw.cursor && typeof raw.cursor === "object" && Number.isInteger(raw.cursor.x) && Number.isInteger(raw.cursor.y)) {
    cursor = { x: raw.cursor.x, y: raw.cursor.y };
  }

  return {
    topic,
    seq,
    doc_id: typeof raw.doc_id === "string" ? raw.doc_id : null,
    revision,
    actor: typeof raw.actor === "string" ? raw.actor : "unknown",
    batch_id: Number.isInteger(raw.batch_id) ? raw.batch_id : null,
    dirty_rect: dirtyRect,
    layer_id: Number.isInteger(raw.layer_id) ? raw.layer_id : null,
    frame_id: Number.isInteger(raw.frame_id) ? raw.frame_id : null,
    kind: typeof raw.kind === "string" ? raw.kind : "",
    label: typeof raw.label === "string" ? raw.label : null,
    takeover_active: typeof raw.takeover_active === "boolean" ? raw.takeover_active : null,
    tool: typeof raw.tool === "string" ? raw.tool : null,
    color: typeof raw.color === "string" || Array.isArray(raw.color) ? raw.color : null,
    cursor,
    pixel_diff_count: Number.isInteger(raw.pixel_diff_count) && raw.pixel_diff_count >= 0 ? raw.pixel_diff_count : null,
    ts_ms: Number.isFinite(raw.ts_ms) ? Math.trunc(raw.ts_ms) : null,
    rgba,
  };
}

/** Monotonic event stream subscriber for live DirtyRect mirroring and deterministic replay. */
export class DirtyRectStreamClient {
  constructor(handlers) {
    const h = handlers && typeof handlers === "object" ? handlers : {};
    this._onDirtyRect = typeof h.onDirtyRect === "function" ? h.onDirtyRect : null;
    this._onDocChanged = typeof h.onDocChanged === "function" ? h.onDocChanged : null;
    this._onLockChanged = typeof h.onLockChanged === "function" ? h.onLockChanged : null;
    this._onStatus = typeof h.onStatus === "function" ? h.onStatus : null;

    this.lastSeq = -1;
    this.eventsApplied = 0;
    this.eventsDropped = 0;
    this._eventSource = null;
  }

  /** Ingest a single daemon notification; drops stale/duplicate seqs fail-closed. */
  ingestEvent(raw) {
    const ev = parsePixelEvent(raw);
    if (!ev) {
      this.eventsDropped += 1;
      return false;
    }
    if (ev.seq <= this.lastSeq) {
      this.eventsDropped += 1;
      return false;
    }
    this.lastSeq = ev.seq;
    this.eventsApplied += 1;

    if (ev.topic === TOPIC_DIRTY_RECT && this._onDirtyRect) {
      this._onDirtyRect(ev);
    } else if (ev.topic === TOPIC_DOC_CHANGED && this._onDocChanged) {
      this._onDocChanged(ev);
    } else if (ev.topic === TOPIC_LOCK_CHANGED && this._onLockChanged) {
      this._onLockChanged(ev);
    }
    return true;
  }

  /** Replay a recorded array of PixelEventNotifications deterministically. */
  replayStream(events) {
    if (!Array.isArray(events)) {
      return 0;
    }
    let count = 0;
    for (const item of events) {
      if (this.ingestEvent(item)) {
        count += 1;
      }
    }
    return count;
  }

  /** Subscribe to same-origin owo-pixeld SSE stream when hosted by owo-control. */
  connect(endpoint = "/api/pixel/events") {
    this.disconnect();
    const owo = typeof globalThis.OwOUI === "object" ? globalThis.OwOUI : null;
    const mode = owo && typeof owo.transport === "function" ? owo.transport() : "offline";
    if (mode === "offline" || typeof globalThis.EventSource !== "function") {
      this._emitStatus("local");
      return false;
    }
    if (typeof endpoint !== "string" || !endpoint.startsWith("/") || endpoint.startsWith("//") || endpoint.includes("..")) {
      this._emitStatus("rejected");
      return false;
    }
    const source = new globalThis.EventSource(endpoint);
    const onMessage = (msg) => {
      try {
        const parsed = JSON.parse(msg.data);
        this.ingestEvent(parsed);
      } catch (_err) {
        this.eventsDropped += 1;
      }
    };
    source.addEventListener("message", onMessage);
    source.addEventListener(TOPIC_DIRTY_RECT, onMessage);
    source.addEventListener(TOPIC_DOC_CHANGED, onMessage);
    source.addEventListener(TOPIC_LOCK_CHANGED, onMessage);
    source.addEventListener("open", () => this._emitStatus("live"));
    source.addEventListener("error", () => this._emitStatus("reconnecting"));
    this._eventSource = source;
    return true;
  }

  disconnect() {
    if (this._eventSource && typeof this._eventSource.close === "function") {
      this._eventSource.close();
    }
    this._eventSource = null;
  }

  _emitStatus(state) {
    if (this._onStatus) {
      this._onStatus(state);
    }
  }
}
