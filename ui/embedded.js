// Embedded Studio Chrome Controller for OwO Pixel (`html[data-owo-embedded="true"]`).
// Pure ES module, zero external URLs, strict-CSP compliant.

export const EMBEDDED_TOOL_IDS = Object.freeze([
  "pencil",
  "eraser",
  "fill",
  "select",
  "line",
  "rect",
  "ellipse",
  "eyedropper",
  "pan",
]);

const VALID_THEME_IDS = new Set([
  "owo_brass",
  "midnight",
  "nord",
  "gruvbox",
  "catppuccin",
  "tokyo_night",
  "monochrome_dark",
  "slate_light",
  "monochrome_light",
]);

const PRIMARY_LABELS = Object.freeze({
  pencil: "Brush",
  eraser: "Erase",
  fill: "Fill",
  select: "Select",
});

const LIGHT_THEME_IDS = new Set(["slate_light", "monochrome_light"]);

export function resolveThemeFromSearch(search) {
  if (typeof search !== "string" || search.length <= 1) {
    return null;
  }
  const params = new URLSearchParams(search);
  const raw = params.get("theme");
  if (typeof raw !== "string") {
    return null;
  }
  const normalized = raw.trim().toLowerCase().replace(/-/g, "_");
  return VALID_THEME_IDS.has(normalized) ? normalized : null;
}

export function bootstrapEmbeddedEnvironment({
  owo = typeof globalThis.OwOUI === "object" ? globalThis.OwOUI : null,
  search = typeof globalThis.location === "object" && typeof globalThis.location?.search === "string"
    ? globalThis.location.search
    : "",
  doc = typeof document !== "undefined" ? document : null,
  docEl = doc ? doc.documentElement : null,
} = {}) {
  let embedded = false;
  if (owo && typeof owo.syncEmbeddedMode === "function") {
    embedded = Boolean(owo.syncEmbeddedMode());
  } else if (docEl?.dataset?.owoEmbedded === "true") {
    embedded = true;
  }

  const queryTheme = resolveThemeFromSearch(search);
  let theme = null;
  if (queryTheme) {
    if (owo && typeof owo.applyTheme === "function") {
      theme = owo.applyTheme(queryTheme);
    } else if (docEl?.dataset) {
      docEl.dataset.owoTheme = queryTheme;
      theme = queryTheme;
    }
  } else if (owo && typeof owo.getTheme === "function") {
    theme = owo.getTheme();
  } else if (docEl?.dataset?.owoTheme) {
    theme = docEl.dataset.owoTheme;
  }

  if (theme && doc) {
    const scheme = LIGHT_THEME_IDS.has(theme) ? "light" : "dark";
    const meta = typeof doc.querySelector === "function" ? doc.querySelector('meta[name="color-scheme"]') : null;
    if (meta && typeof meta.setAttribute === "function") {
      meta.setAttribute("content", scheme);
    }
    const themeSelect = typeof doc.getElementById === "function" ? doc.getElementById("theme-select") : null;
    if (themeSelect && "value" in themeSelect) {
      themeSelect.value = theme;
    }
  }

  return { embedded, theme };
}

export function createEmbeddedStudioController({
  elements = {},
  tools = [],
  createIcon = null,
  createElement = (tag) => document.createElement(tag),
  getActiveTool = () => "pencil",
  onSelectTool = () => {},
  onZoomStep = () => {},
  onZoomFit = () => {},
  onUndo = () => {},
  onRedo = () => {},
  onToggleTakeover = () => {},
} = {}) {
  const {
    toolList,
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
  } = elements;

  const toolMap = new Map();
  for (const t of tools) {
    if (t && typeof t.id === "string") {
      toolMap.set(t.id, t);
    }
  }
  const orderedTools = EMBEDDED_TOOL_IDS.map((id) => toolMap.get(id)).filter(Boolean);

  zoomOutBtn?.addEventListener("click", () => onZoomStep(-1));
  zoomInBtn?.addEventListener("click", () => onZoomStep(1));
  zoomFitBtn?.addEventListener("click", () => onZoomFit());
  undoBtn?.addEventListener("click", () => onUndo());
  redoBtn?.addEventListener("click", () => onRedo());
  takeoverBtn?.addEventListener("click", () => onToggleTakeover());

  function renderTools() {
    if (!toolList) {
      return;
    }
    const active = getActiveTool();
    toolList.replaceChildren();
    for (const tool of orderedTools) {
      const btn = createElement("button");
      btn.type = "button";
      const compactLabel = PRIMARY_LABELS[tool.id] || null;
      btn.className = compactLabel
        ? "pixel-embedded-tool-btn pixel-embedded-tool-btn--labeled"
        : "pixel-embedded-tool-btn";
      btn.setAttribute("role", "radio");
      btn.setAttribute("aria-checked", String(active === tool.id));
      btn.setAttribute("aria-label", `${tool.label} (${tool.key})`);
      btn.dataset.tool = tool.id;
      btn.title = `${tool.label} (${tool.key})`;

      if (typeof createIcon === "function") {
        btn.append(createIcon(tool.id, 13, "pixel-embedded-tool-icon"));
      }
      if (compactLabel) {
        const span = createElement("span");
        span.className = "pixel-embedded-tool-label";
        span.textContent = compactLabel;
        btn.append(span);
      }

      btn.addEventListener("click", () => onSelectTool(tool.id));
      toolList.appendChild(btn);
    }
  }

  function syncZoom(zoom) {
    if (zoomReadout) {
      zoomReadout.textContent = `${zoom}×`;
    }
  }

  function syncHistory(canUndo, canRedo) {
    if (undoBtn) {
      undoBtn.disabled = !canUndo;
    }
    if (redoBtn) {
      redoBtn.disabled = !canRedo;
    }
  }

  function syncTakeover(active) {
    const isActive = Boolean(active);
    if (takeoverBtn) {
      takeoverBtn.setAttribute("aria-pressed", String(isActive));
      takeoverBtn.dataset.active = String(isActive);
      takeoverBtn.title = isActive
        ? "Release Human Takeover Lock (resume agent writes)"
        : "Engage Instant Human Takeover Lock (pause agent writes)";
    }
    if (takeoverLabel) {
      takeoverLabel.textContent = isActive ? "Takeover Lock Active" : "Human Takeover Lock";
    }
  }

  function applyEmbeddedDefaults(embedded) {
    if (!embedded) {
      return;
    }
    if (agentFeedList && agentFeedToggle) {
      agentFeedList.hidden = true;
      agentFeedToggle.setAttribute("aria-expanded", "false");
    }
  }

  return Object.freeze({
    renderTools,
    syncZoom,
    syncHistory,
    syncTakeover,
    applyEmbeddedDefaults,
  });
}

export function mountEmbeddedStudio({
  doc = typeof document !== "undefined" ? document : null,
  tools = [],
  createIcon = null,
  getActiveTool = () => "pencil",
  onSelectTool = () => {},
  onZoomStep = () => {},
  onZoomFit = () => {},
  onUndo = () => {},
  onRedo = () => {},
  onToggleTakeover = () => {},
  onEmbeddedChange = () => {},
} = {}) {
  const env = bootstrapEmbeddedEnvironment({ doc, docEl: doc?.documentElement || null });
  const ctrl = createEmbeddedStudioController({
    elements: {
      toolList: doc?.getElementById("embedded-tool-list"),
      takeoverBtn: doc?.getElementById("embedded-takeover-btn"),
      takeoverLabel: doc?.getElementById("embedded-takeover-label"),
      zoomOutBtn: doc?.getElementById("embedded-zoom-out-btn"),
      zoomInBtn: doc?.getElementById("embedded-zoom-in-btn"),
      zoomFitBtn: doc?.getElementById("embedded-zoom-fit-btn"),
      zoomReadout: doc?.getElementById("embedded-zoom-readout"),
      undoBtn: doc?.getElementById("embedded-undo-btn"),
      redoBtn: doc?.getElementById("embedded-redo-btn"),
      agentFeedToggle: doc?.getElementById("agent-feed-toggle"),
      agentFeedList: doc?.getElementById("agent-feed-list"),
    },
    tools,
    createIcon,
    createElement: doc && typeof doc.createElement === "function" ? (tag) => doc.createElement(tag) : undefined,
    getActiveTool,
    onSelectTool,
    onZoomStep,
    onZoomFit,
    onUndo,
    onRedo,
    onToggleTakeover,
  });

  ctrl.applyEmbeddedDefaults(env.embedded);
  doc?.documentElement?.addEventListener?.("owo:embedded-change", (ev) => {
    const nextEmbedded = Boolean(ev?.detail?.embedded);
    ctrl.applyEmbeddedDefaults(nextEmbedded);
    onEmbeddedChange(nextEmbedded);
  });
  return ctrl;
}
