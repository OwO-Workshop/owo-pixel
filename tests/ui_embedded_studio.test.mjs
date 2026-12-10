import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  EMBEDDED_TOOL_IDS,
  resolveThemeFromSearch,
  bootstrapEmbeddedEnvironment,
  createEmbeddedStudioController,
  mountEmbeddedStudio,
} from "../ui/embedded.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_DIR = path.resolve(__dirname, "../ui");

function makeFakeElement(tag = "div") {
  const listeners = new Map();
  const attrs = new Map();
  const children = [];
  return {
    tagName: tag.toUpperCase(),
    dataset: {},
    hidden: false,
    disabled: false,
    value: "",
    textContent: "",
    title: "",
    className: "",
    children,
    setAttribute: (k, v) => attrs.set(k, String(v)),
    getAttribute: (k) => (attrs.has(k) ? attrs.get(k) : null),
    addEventListener: (ev, fn) => {
      const list = listeners.get(ev) || [];
      list.push(fn);
      listeners.set(ev, list);
    },
    dispatch: (ev, payload = {}) => {
      for (const fn of listeners.get(ev) || []) {
        fn(payload);
      }
    },
    append: (...nodes) => children.push(...nodes),
    appendChild: (node) => {
      children.push(node);
      return node;
    },
    replaceChildren: (...nodes) => {
      children.length = 0;
      children.push(...nodes);
    },
  };
}

test("vendored ui-kit and themes include embedded chrome contract and semantic tokens", () => {
  const owoUiCss = readFileSync(path.join(UI_DIR, "ui-kit/owo-ui.css"), "utf8");
  assert.match(owoUiCss, /--owo-subnav-height:\s*32px/);
  assert.match(owoUiCss, /html\[data-owo-embedded="true"\]\s+\.owo-topbar\s*\{\s*display:\s*none;/);

  const owoUiJs = readFileSync(path.join(UI_DIR, "ui-kit/owo-ui.js"), "utf8");
  assert.match(owoUiJs, /function isEmbedded\(/);
  assert.match(owoUiJs, /function syncEmbeddedMode\(/);

  const themesCss = readFileSync(path.join(UI_DIR, "themes/themes.css"), "utf8");
  assert.match(themesCss, /\[data-owo-theme="owo_brass"\][\s\S]*?--owo-canvas-bg:/);
  assert.match(themesCss, /\[data-owo-theme="slate_light"\][\s\S]*?--owo-canvas-bg:/);
  assert.match(themesCss, /--owo-accent-border:/);
});

test("index.html and styles.css implement single unified embedded studio view with strict CSP", () => {
  const html = readFileSync(path.join(UI_DIR, "index.html"), "utf8");
  assert.match(html, /id="embedded-tool-strip"/);
  assert.match(html, /id="embedded-tool-list"/);
  assert.match(html, /id="embedded-takeover-btn"/);
  assert.match(html, /id="embedded-zoom-out-btn"/);
  assert.match(html, /id="embedded-zoom-readout"/);
  assert.match(html, /id="embedded-zoom-in-btn"/);
  assert.match(html, /id="embedded-zoom-fit-btn"/);
  assert.match(html, /id="embedded-undo-btn"/);
  assert.match(html, /id="embedded-redo-btn"/);

  // Strict CSP hygiene: no inline event handlers, no external URLs, no wasm-unsafe-eval
  assert.doesNotMatch(html, /\son[a-z]+\s*=/i);
  assert.doesNotMatch(html, /https?:\/\//i);
  assert.doesNotMatch(html, /wasm-unsafe-eval|unsafe-eval/i);

  const css = readFileSync(path.join(UI_DIR, "styles.css"), "utf8");
  assert.match(css, /html\[data-owo-embedded="true"\]\s+\.owo-topbar/);
  assert.match(css, /html\[data-owo-embedded="true"\]\s+\.pixel-left-dock/);
  assert.match(css, /html\[data-owo-embedded="true"\]\s+\.pixel-embedded-strip/);
  assert.match(css, /height:\s*32px;/);
  // No hardcoded raw error rgba override
  assert.doesNotMatch(css, /rgba\(\s*255\s*,\s*106\s*,\s*92/);
});

test("resolveThemeFromSearch validates query theme preset fail-closed", () => {
  assert.equal(resolveThemeFromSearch("?embedded=1&theme=slate_light"), "slate_light");
  assert.equal(resolveThemeFromSearch("?theme=OWO_BRASS"), "owo_brass");
  assert.equal(resolveThemeFromSearch("?theme=unknown_theme"), null);
  assert.equal(resolveThemeFromSearch(""), null);
  assert.equal(resolveThemeFromSearch(null), null);
});

test("EmbeddedStudioController wires compact tool strip, zoom, history, and Human Takeover Lock", () => {
  const toolListEl = makeFakeElement("div");
  const takeoverBtn = makeFakeElement("button");
  const takeoverLabel = makeFakeElement("span");
  const zoomOutBtn = makeFakeElement("button");
  const zoomInBtn = makeFakeElement("button");
  const zoomFitBtn = makeFakeElement("button");
  const zoomReadout = makeFakeElement("span");
  const undoBtn = makeFakeElement("button");
  const redoBtn = makeFakeElement("button");
  const agentFeedToggle = makeFakeElement("button");
  const agentFeedList = makeFakeElement("ul");

  let activeTool = "pencil";
  let takeoverActive = false;
  let zoomCalls = [];
  let fitCalls = 0;
  let undoCalls = 0;
  let redoCalls = 0;

  const tools = EMBEDDED_TOOL_IDS.map((id) => ({ id, label: id.toUpperCase(), key: id[0].toUpperCase() }));
  const ctrl = createEmbeddedStudioController({
    elements: {
      toolList: toolListEl,
      takeoverBtn,
      takeoverLabel,
      zoomOutBtn,
      zoomInBtn,
      zoomFitBtn,
      zoomReadout,
      undoBtn,
      redoBtn,
      agentFeedToggle,
      agentFeedList,
    },
    tools,
    createIcon: (id) => makeFakeElement(`svg-${id}`),
    createElement: (tag) => makeFakeElement(tag),
    getActiveTool: () => activeTool,
    onSelectTool: (id) => {
      activeTool = id;
    },
    onZoomStep: (delta) => zoomCalls.push(delta),
    onZoomFit: () => {
      fitCalls += 1;
    },
    onUndo: () => {
      undoCalls += 1;
    },
    onRedo: () => {
      redoCalls += 1;
    },
    onToggleTakeover: () => {
      takeoverActive = !takeoverActive;
      ctrl.syncTakeover(takeoverActive);
    },
  });

  ctrl.renderTools();
  assert.equal(toolListEl.children.length, EMBEDDED_TOOL_IDS.length);
  assert.equal(toolListEl.children[0].getAttribute("aria-checked"), "true");
  assert.equal(toolListEl.children[1].getAttribute("aria-checked"), "false");

  toolListEl.children[1].dispatch("click");
  assert.equal(activeTool, EMBEDDED_TOOL_IDS[1]);

  ctrl.syncZoom(12);
  assert.equal(zoomReadout.textContent, "12×");
  zoomInBtn.dispatch("click");
  zoomOutBtn.dispatch("click");
  zoomFitBtn.dispatch("click");
  assert.deepEqual(zoomCalls, [1, -1]);
  assert.equal(fitCalls, 1);

  ctrl.syncHistory(true, false);
  assert.equal(undoBtn.disabled, false);
  assert.equal(redoBtn.disabled, true);
  undoBtn.dispatch("click");
  redoBtn.dispatch("click");
  assert.equal(undoCalls, 1);
  assert.equal(redoCalls, 1);

  ctrl.syncTakeover(false);
  assert.equal(takeoverBtn.getAttribute("aria-pressed"), "false");
  assert.equal(takeoverBtn.dataset.active, "false");
  assert.match(takeoverLabel.textContent, /Human Takeover Lock/i);

  takeoverBtn.dispatch("click");
  assert.equal(takeoverActive, true);
  assert.equal(takeoverBtn.getAttribute("aria-pressed"), "true");
  assert.equal(takeoverBtn.dataset.active, "true");
  assert.match(takeoverLabel.textContent, /Takeover Lock Active/i);

  ctrl.applyEmbeddedDefaults(true);
  assert.equal(agentFeedList.hidden, true);
  assert.equal(agentFeedToggle.getAttribute("aria-expanded"), "false");
});

test("bootstrapEmbeddedEnvironment and mountEmbeddedStudio sync light color-scheme and injected doc", () => {
  const docEl = makeFakeElement("html");
  docEl.dataset.owoEmbedded = "true";
  docEl.dataset.owoTheme = "slate_light";
  const colorSchemeMeta = makeFakeElement("meta");
  const themeSelect = makeFakeElement("select");
  const toolList = makeFakeElement("div");
  const agentFeedToggle = makeFakeElement("button");
  const agentFeedList = makeFakeElement("ul");

  const elementsById = new Map([
    ["theme-select", themeSelect],
    ["embedded-tool-list", toolList],
    ["agent-feed-toggle", agentFeedToggle],
    ["agent-feed-list", agentFeedList],
  ]);
  const fakeDoc = {
    documentElement: docEl,
    getElementById: (id) => elementsById.get(id) || null,
    querySelector: (sel) => (sel === 'meta[name="color-scheme"]' ? colorSchemeMeta : null),
    createElement: (tag) => makeFakeElement(tag),
  };

  const env = bootstrapEmbeddedEnvironment({ owo: null, search: "", doc: fakeDoc });
  assert.equal(env.embedded, true);
  assert.equal(env.theme, "slate_light");
  assert.equal(colorSchemeMeta.getAttribute("content"), "light");
  assert.equal(themeSelect.value, "slate_light");

  const ctrl = mountEmbeddedStudio({
    doc: fakeDoc,
    tools: [{ id: "pencil", label: "Pencil", key: "B" }],
    getActiveTool: () => "pencil",
  });
  ctrl.renderTools();
  assert.equal(toolList.children.length, 1);
  assert.equal(agentFeedList.hidden, true);
});
