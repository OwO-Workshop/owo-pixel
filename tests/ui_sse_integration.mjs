#!/usr/bin/env node
/**
 * Live HTTP SSE integration test for ui/stream.js (DirtyRectStreamClient) and
 * ui/app.js silent-drop regression verification (issue #64).
 */

import assert from "node:assert/strict";
import http from "node:http";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";

import {
  DirtyRectStreamClient,
  TOPIC_DIRTY_RECT,
  TOPIC_DOC_CHANGED,
} from "../ui/stream.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const TOKEN = "test-loopback-token-64";

function waitFor(predicate, timeoutMs = 2000) {
  const start = Date.now();
  return new Promise((resolve, reject) => {
    const tick = () => {
      if (predicate()) {
        resolve();
        return;
      }
      if (Date.now() - start >= timeoutMs) {
        reject(new Error("timed out waiting for condition"));
        return;
      }
      setTimeout(tick, 10);
    };
    tick();
  });
}

async function runLiveSseIntegrationTest() {
  let activeRes = null;
  let requestCount = 0;
  let mode = "stream";

  const server = http.createServer((req, res) => {
    requestCount += 1;
    if (req.headers["x-owo-token"] !== TOKEN) {
      res.writeHead(401, { "Content-Type": "text/plain" });
      res.end("unauthorized");
      return;
    }
    if (mode === "http_503") {
      res.writeHead(503, { "Content-Type": "text/plain" });
      res.end("service unavailable");
      return;
    }
    res.writeHead(200, {
      "Content-Type": "text/event-stream",
      "Cache-Control": "no-cache",
      Connection: "keep-alive",
    });
    res.flushHeaders();
    activeRes = res;
    res.write(
      `data: ${JSON.stringify({
        topic: TOPIC_DOC_CHANGED,
        seq: 1,
        doc_id: "doc_live_64",
        revision: 1,
        actor: "agent:sse",
        kind: "doc_create",
      })}\n\n`
    );
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address();
  const baseUrl = `http://127.0.0.1:${addr.port}`;

  const realFetch = globalThis.fetch;
  globalThis.OwOUI = {
    transport: () => "loopback",
    getToken: () => TOKEN,
  };
  globalThis.fetch = (endpoint, init) => realFetch(`${baseUrl}${endpoint}`, init);

  const delivered = [];
  const errors = [];
  const resyncs = [];
  const statuses = [];

  const client = new DirtyRectStreamClient({
    onDirtyRect: (ev) => delivered.push(ev),
    onDocChanged: (ev) => delivered.push(ev),
    onLockChanged: (ev) => delivered.push(ev),
    onStatus: (s) => statuses.push(s),
    onError: (err) => errors.push(err),
    onResync: (reason) => resyncs.push(reason),
  });

  try {
    // 1. Normal live SSE delivery.
    assert.equal(client.connect("/api/pixel/events"), true);
    await waitFor(() => delivered.length === 1);
    assert.equal(delivered[0].topic, TOPIC_DOC_CHANGED);
    assert.equal(delivered[0].doc_id, "doc_live_64");
    assert.equal(statuses.includes("live"), true);

    // 2. Malformed JSON frame -> structured parse_error + resync hook, then normal delivery continues.
    activeRes.write("data: {malformed-json\n\n");
    activeRes.write(
      `data: ${JSON.stringify({
        topic: TOPIC_DIRTY_RECT,
        seq: 2,
        doc_id: "doc_live_64",
        revision: 2,
        actor: "agent:sse",
        dirty_rect: { x: 0, y: 0, w: 2, h: 2 },
        kind: "draw",
      })}\n\n`
    );
    await waitFor(() => delivered.length === 2 && errors.length >= 1);
    assert.equal(client.parseErrors, 1);
    assert.equal(client.eventsDropped, 1);
    assert.equal(errors[0].kind, "parse_error");
    assert.equal(errors[0].resyncRequired, true);
    assert.ok(resyncs.length >= 1, "expected onResync to be called on parse_error");
    assert.equal(delivered[1].topic, TOPIC_DIRTY_RECT);
    assert.equal(delivered[1].seq, 2);

    // 3. Canonical Envelope::Notify-shaped lag/eviction event -> structured lag_evicted + resync hook.
    activeRes.write(
      `data: ${JSON.stringify({
        method: "event.lagged",
        params: { dropped_count: 3, next_seq: 99 },
      })}\n\n`
    );
    await waitFor(() => errors.some((e) => e.kind === "lag_evicted"));
    const lagErr = errors.find((e) => e.kind === "lag_evicted");
    assert.equal(lagErr.resyncRequired, true);
    assert.equal(lagErr.droppedCount, 3);
    assert.equal(lagErr.nextSeq, 99);

    // 4. Transport error (abrupt socket destroy) -> structured transport_error + resync + reconnect.
    const resyncsBeforeDestroy = resyncs.length;
    activeRes.destroy(new Error("simulated reset"));
    await waitFor(() => errors.some((e) => e.kind === "transport_error"));
    assert.ok(client.transportErrors >= 1, "expected transportErrors >= 1 on abrupt disconnect");
    assert.ok(resyncs.length > resyncsBeforeDestroy, "expected onResync on abrupt disconnect");

    // 5. HTTP 503 error -> structured http_error + error status.
    client.disconnect();
    mode = "http_503";
    assert.equal(client.connect("/api/pixel/events"), true);
    await waitFor(() => errors.some((e) => e.kind === "http_error"));
    const httpErr = errors.find((e) => e.kind === "http_error");
    assert.equal(httpErr.status, 503);
    assert.equal(httpErr.resyncRequired, true);
    assert.ok(statuses.includes("error"), "expected error status on HTTP 503");

    // 5b. EventSource mode: named `event.lagged` listener and `error` transportErrors counter.
    client.disconnect();
    const listeners = new Map();
    const prevEventSource = globalThis.EventSource;
    globalThis.OwOUI = { transport: () => "native" };
    globalThis.EventSource = class MockEventSource {
      addEventListener(type, fn) {
        listeners.set(type, fn);
      }
      close() {}
    };
    const esErrors = [];
    const esClient = new DirtyRectStreamClient({ onError: (e) => esErrors.push(e) });
    assert.equal(esClient.connect("/api/pixel/events"), true);
    assert.equal(typeof listeners.get("event.lagged"), "function");
    listeners.get("event.lagged")({
      data: JSON.stringify({ method: "event.lagged", params: { dropped_count: 2, next_seq: 12 } }),
    });
    assert.equal(esErrors[0].kind, "lag_evicted");
    assert.equal(esErrors[0].droppedCount, 2);
    assert.equal(esErrors[0].nextSeq, 12);
    listeners.get("error")(new Error("es disconnect"));
    assert.equal(esClient.transportErrors, 1);
    assert.equal(esErrors[1].kind, "transport_error");
    esClient.disconnect();
    if (prevEventSource === undefined) {
      delete globalThis.EventSource;
    } else {
      globalThis.EventSource = prevEventSource;
    }

    // 6. Verify ui/app.js no longer silently swallows daemonRpcQueue rejections.
    const appJs = readFileSync(path.resolve(__dirname, "../ui/app.js"), "utf8");
    assert.equal(
      /daemonRpcQueue\s*=\s*next\.catch\s*\(\s*\(\s*\)\s*=>\s*\{\s*\}\s*\)/.test(appJs),
      false,
      "ui/app.js must not silently swallow daemonRpcQueue rejections"
    );
    assert.ok(
      appJs.includes('reportRpcError("daemon_rpc_queue"'),
      "ui/app.js must route daemonRpcQueue rejections to reportRpcError"
    );

    console.log(
      JSON.stringify({
        ok: true,
        requests: requestCount,
        delivered: delivered.length,
        errors: errors.map((e) => e.kind),
        resyncs: resyncs.length,
      })
    );
  } finally {
    client.disconnect();
    globalThis.fetch = realFetch;
    delete globalThis.OwOUI;
    await new Promise((resolve) => server.close(resolve));
  }
}

runLiveSseIntegrationTest().catch((err) => {
  console.error(err);
  process.exit(1);
});
