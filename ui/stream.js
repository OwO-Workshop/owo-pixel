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
    epoch:
      typeof raw.epoch === "string" || Number.isInteger(raw.epoch)
        ? String(raw.epoch)
        : typeof raw.session_id === "string"
          ? raw.session_id
          : null,
    rgba,
  };
}

/** Parse complete SSE frames from a text buffer, returning { events, remainder }. */
export function parseSseBuffer(buffer) {
  const events = [];
  const normalized = buffer.replace(/\r\n/g, "\n");
  const blocks = normalized.split("\n\n");
  const remainder = blocks.pop() ?? "";
  for (const block of blocks) {
    if (!block.trim()) {
      continue;
    }
    const dataLines = [];
    for (const line of block.split("\n")) {
      if (line.startsWith("data:")) {
        dataLines.push(line.slice(5).trimStart());
      }
    }
    if (dataLines.length > 0) {
      events.push(dataLines.join("\n"));
    }
  }
  return { events, remainder };
}

/** Monotonic event stream subscriber for live DirtyRect mirroring and deterministic replay. */
export class DirtyRectStreamClient {
  constructor(handlers) {
    const h = handlers && typeof handlers === "object" ? handlers : {};
    this._onDirtyRect = typeof h.onDirtyRect === "function" ? h.onDirtyRect : null;
    this._onDocChanged = typeof h.onDocChanged === "function" ? h.onDocChanged : null;
    this._onLockChanged = typeof h.onLockChanged === "function" ? h.onLockChanged : null;
    this._onStatus = typeof h.onStatus === "function" ? h.onStatus : null;
    this._onError = typeof h.onError === "function" ? h.onError : null;
    this._onResync = typeof h.onResync === "function" ? h.onResync : null;

    this.lastSeq = -1;
    this.epoch = null;
    this.eventsApplied = 0;
    this.eventsDropped = 0;
    this.parseErrors = 0;
    this.transportErrors = 0;
    this.lastError = null;
    this._eventSource = null;
    this._abortController = null;
    this._reconnectTimer = null;
    this._reconnectAttempt = 0;
  }

  /** Reset sequence tracking (e.g. on reconnect or daemon restart). */
  resetSequence() {
    this.lastSeq = -1;
    this.epoch = null;
  }

  /** Ingest a single daemon notification; drops stale/duplicate seqs fail-closed. */
  ingestEvent(raw) {
    const ev = parsePixelEvent(raw);
    if (!ev) {
      this.eventsDropped += 1;
      return false;
    }
    if (ev.epoch !== null) {
      if (this.epoch !== null && ev.epoch !== this.epoch) {
        this.lastSeq = -1;
      }
      this.epoch = ev.epoch;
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
    // Always reset monotonic seq on fresh connection so daemon restarts (seq restarting at 0/1) are never dropped.
    this.resetSequence();
    const owo = typeof globalThis.OwOUI === "object" ? globalThis.OwOUI : null;
    const mode = owo && typeof owo.transport === "function" ? owo.transport() : "offline";
    if (mode === "offline") {
      this._emitStatus("standalone");
      return false;
    }
    if (typeof endpoint !== "string" || !endpoint.startsWith("/") || endpoint.startsWith("//") || endpoint.includes("..")) {
      this._emitStatus("rejected");
      return false;
    }

    // Loopback (127.0.0.1) requires X-OwO-Token header auth, which EventSource cannot send.
    if (mode === "loopback") {
      const token = owo && typeof owo.getToken === "function" ? owo.getToken() : null;
      if (!token) {
        this._emitStatus("unauthorized");
        return false;
      }
      if (typeof globalThis.fetch !== "function") {
        this._emitStatus("standalone");
        return false;
      }
      const controller = typeof globalThis.AbortController === "function" ? new globalThis.AbortController() : null;
      this._abortController = controller;
      this._connectFetchSse(endpoint, token, controller);
      return true;
    }

    if (typeof globalThis.EventSource !== "function") {
      this._emitStatus("standalone");
      return false;
    }
    const source = new globalThis.EventSource(endpoint);
    const onMessage = (msg) => {
      this._ingestRawJson(msg.data, "eventsource");
    };
    source.addEventListener("message", onMessage);
    source.addEventListener(TOPIC_DIRTY_RECT, onMessage);
    source.addEventListener(TOPIC_DOC_CHANGED, onMessage);
    source.addEventListener(TOPIC_LOCK_CHANGED, onMessage);
    source.addEventListener("event.lagged", onMessage);
    source.addEventListener("pixel.stream.lagged", onMessage);
    source.addEventListener("open", () => {
      this.resetSequence();
      this._emitStatus("live");
    });
    source.addEventListener("error", (err) => {
      this.transportErrors += 1;
      this._emitError("transport_error", err instanceof Error ? err : new Error("EventSource stream error"), {
        endpoint,
        source: "eventsource",
        resyncRequired: true,
      });
      this._emitStatus("reconnecting");
    });
    this._eventSource = source;
    return true;
  }

  _ingestRawJson(rawText, source) {
    let parsed;
    try {
      parsed = JSON.parse(rawText);
    } catch (err) {
      this.eventsDropped += 1;
      this.parseErrors += 1;
      this._emitError("parse_error", err, {
        source,
        rawLength: typeof rawText === "string" ? rawText.length : 0,
        resyncRequired: true,
      });
      return false;
    }
    if (parsed && typeof parsed === "object" && (parsed.method === "event.lagged" || parsed.topic === "pixel.stream.lagged")) {
      const meta = parsed.params && typeof parsed.params === "object" ? parsed.params : parsed;
      const droppedCount = Number.isInteger(meta.dropped_count) && meta.dropped_count > 0 ? meta.dropped_count : 1;
      const nextSeq = Number.isInteger(meta.next_seq)
        ? meta.next_seq
        : Number.isInteger(meta.dropped_seq)
          ? meta.dropped_seq
          : null;
      const reason = typeof meta.reason === "string" ? meta.reason : "subscriber_queue_full";
      this._emitError("lag_evicted", new Error(`event stream lagged: ${reason}`), {
        source,
        reason,
        droppedCount,
        nextSeq,
        droppedSeq: nextSeq,
        resyncRequired: true,
      });
      return false;
    }
    return this.ingestEvent(parsed);
  }

  _scheduleReconnect(endpoint, token) {
    if (this._reconnectTimer !== null) {
      return;
    }
    const delayMs = Math.min(8000, 500 * Math.pow(2, Math.min(this._reconnectAttempt, 4)));
    this._reconnectAttempt += 1;
    this._emitStatus("reconnecting");
    this._reconnectTimer = setTimeout(() => {
      this._reconnectTimer = null;
      if (this._abortController && this._abortController.signal.aborted) {
        return;
      }
      this.resetSequence();
      const controller = typeof globalThis.AbortController === "function" ? new globalThis.AbortController() : null;
      this._abortController = controller;
      this._connectFetchSse(endpoint, token, controller);
    }, delayMs);
    if (this._reconnectTimer && typeof this._reconnectTimer.unref === "function") {
      this._reconnectTimer.unref();
    }
  }

  _connectFetchSse(endpoint, token, controller) {
    const fetchInit = {
      method: "GET",
      headers: {
        Accept: "text/event-stream",
        "X-OwO-Token": token,
      },
      credentials: "same-origin",
      ...(controller ? { signal: controller.signal } : {}),
    };
    Promise.resolve(globalThis.fetch(endpoint, fetchInit))
      .then(async (response) => {
        if (controller && controller.signal.aborted) {
          return;
        }
        if (!response || !response.ok) {
          const status = response ? response.status : 0;
          this.transportErrors += 1;
          this._emitError("http_error", new Error(`SSE HTTP error ${status}`), {
            endpoint,
            status,
            resyncRequired: true,
          });
          this._emitStatus("error");
          return;
        }
        const reader = response.body && typeof response.body.getReader === "function" ? response.body.getReader() : null;
        if (!reader) {
          this.transportErrors += 1;
          this._emitError("transport_error", new Error("SSE response body is not readable"), {
            endpoint,
            source: "fetch_sse",
            resyncRequired: true,
          });
          this._emitStatus("error");
          return;
        }
        this._reconnectAttempt = 0;
        this._emitStatus("live");
        const decoder = new TextDecoder();
        let buffer = "";
        while (true) {
          const { value, done } = await reader.read();
          if (done) {
            break;
          }
          buffer += decoder.decode(value, { stream: true });
          const { events, remainder } = parseSseBuffer(buffer);
          buffer = remainder;
          for (const dataStr of events) {
            this._ingestRawJson(dataStr, "fetch_sse");
          }
        }
        if (!controller || !controller.signal.aborted) {
          this.transportErrors += 1;
          this._emitError("transport_error", new Error("SSE stream closed unexpectedly"), {
            endpoint,
            source: "fetch_sse",
            attempt: this._reconnectAttempt,
            resyncRequired: true,
          });
          this._scheduleReconnect(endpoint, token);
        }
      })
      .catch((err) => {
        if (!controller || !controller.signal.aborted) {
          this.transportErrors += 1;
          this._emitError("transport_error", err, {
            endpoint,
            source: "fetch_sse",
            attempt: this._reconnectAttempt,
            resyncRequired: true,
          });
          this._scheduleReconnect(endpoint, token);
        }
      });
  }

  disconnect() {
    if (this._reconnectTimer !== null) {
      clearTimeout(this._reconnectTimer);
      this._reconnectTimer = null;
    }
    this._reconnectAttempt = 0;
    if (this._eventSource && typeof this._eventSource.close === "function") {
      this._eventSource.close();
    }
    this._eventSource = null;
    if (this._abortController && typeof this._abortController.abort === "function") {
      this._abortController.abort();
    }
    this._abortController = null;
  }

  _emitStatus(state) {
    if (this._onStatus) {
      this._onStatus(state);
    }
  }

  _emitError(kind, err, details = {}) {
    const message = err instanceof Error ? err.message : String(err || kind);
    const errorEvent = { kind, message, ...details, ts_ms: Date.now() };
    this.lastError = errorEvent;
    if (this._onError) {
      this._onError(errorEvent);
    }
    if (details.resyncRequired && this._onResync) {
      this._onResync(errorEvent);
    }
  }
}
