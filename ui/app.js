// OwO Pixel WebView editor shell bootstrap (Zero-WASM Canvas2D, strict CSP: script-src 'self').

import {
  Canvas2DRenderer,
  screenToCanvas,
  shouldDrawPixelGrid,
  stepZoom,
} from "./viewport.js";
import { DirtyRectStreamClient } from "./stream.js";

const TOOLS = Object.freeze([
  { id: "pencil", label: "Pencil", key: "B" },
  { id: "eraser", label: "Eraser", key: "E" },
  { id: "fill", label: "Fill", key: "G" },
  { id: "line", label: "Line", key: "L" },
  { id: "rect", label: "Rect", key: "R" },
  { id: "eyedropper", label: "Picker", key: "I" },
  { id: "select", label: "Select", key: "M" },
  { id: "pan", label: "Pan", key: "H" },
]);

// Default 16-color OwO Brass / PS1-ready CLUT palette
const DEFAULT_PALETTE = Object.freeze([
  [16, 17, 19, 255],
  [38, 41, 48, 255],
  [94, 94, 94, 255],
  [236, 234, 228, 255],
  [200, 168, 107, 255],
  [222, 192, 132, 255],
  [141, 180, 255, 255],
  [124, 92, 255, 255],
  [57, 197, 207, 255],
  [86, 211, 100, 255],
  [227, 179, 65, 255],
  [255, 106, 92, 255],
  [184, 92, 56, 255],
  [107, 142, 78, 255],
  [65, 96, 140, 255],
  [40, 42, 92, 255],
]);

function rgbaToHex(rgba) {
  return (
    "#" +
    rgba
      .slice(0, 3)
      .map((c) => (c & 255).toString(16).padStart(2, "0"))
      .join("")
      .toUpperCase()
  );
}

function initEditorShell() {
  const canvas = document.getElementById("pixel-canvas");
  if (!(canvas instanceof HTMLCanvasElement)) {
    return;
  }
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    return;
  }

  const state = {
    activeTool: "pencil",
    activeColorIndex: 4, // OwO Brass
    palette: DEFAULT_PALETTE.map((c) => c.slice()),
    layers: [
      { id: 1, name: "Layer 1", visible: true },
      { id: 2, name: "Background", visible: true },
    ],
    activeLayerId: 1,
    revision: 0,
    takeoverActive: false,
    drawing: false,
    panning: false,
    lastPointer: null,
  };

  const renderer = new Canvas2DRenderer({
    ctx,
    canvasWidth: 64,
    canvasHeight: 64,
    viewportWidth: canvas.clientWidth || 512,
    viewportHeight: canvas.clientHeight || 512,
    zoom: 8,
    tileWrap: false,
  });

  // Seed a clean 4x4 OwO Brass corner registration mark on first boot
  const brass = state.palette[4];
  const starlight = state.palette[6];
  for (let i = 0; i < 4; i += 1) {
    renderer.setPixel(2 + i, 2, brass);
    renderer.setPixel(2, 2 + i, brass);
    renderer.setPixel(61 - i, 61, starlight);
    renderer.setPixel(61, 61 - i, starlight);
  }

  const zoomReadout = document.getElementById("zoom-readout");
  const gridBadge = document.getElementById("grid-badge");
  const tileToggle = document.getElementById("tile-wrap-toggle");
  const lockBadge = document.getElementById("lock-badge");
  const streamBadge = document.getElementById("stream-badge");
  const hudCoords = document.getElementById("hud-coords");
  const hudDirty = document.getElementById("hud-dirty");
  const themeSelect = document.getElementById("theme-select");
  const toolList = document.getElementById("tool-list");
  const layerList = document.getElementById("layer-list");
  const paletteGrid = document.getElementById("palette-grid");
  const paletteActiveHex = document.getElementById("palette-active-hex");

  function syncCanvasSize() {
    const rect = canvas.getBoundingClientRect();
    const w = Math.max(1, Math.floor(rect.width || 512));
    const h = Math.max(1, Math.floor(rect.height || 512));
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
      renderer.resizeViewport(w, h);
      renderer.centerCanvas();
    }
    renderer.scheduleRender();
  }

  function updateViewportHud() {
    if (zoomReadout) {
      zoomReadout.textContent = `${renderer.zoom}×`;
    }
    if (gridBadge) {
      const active = shouldDrawPixelGrid(renderer.zoom);
      gridBadge.textContent = active ? "Grid: ON" : "Grid: ≥8×";
    }
    if (tileToggle) {
      tileToggle.setAttribute("aria-pressed", String(renderer.tileWrap));
      tileToggle.classList.toggle("pixel-btn-active", renderer.tileWrap);
    }
    if (hudDirty) {
      hudDirty.textContent = `Rev: ${state.revision} · Events: ${stream.eventsApplied}`;
    }
  }

  function renderTools() {
    if (!toolList) {
      return;
    }
    toolList.replaceChildren();
    for (const tool of TOOLS) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "pixel-tool-btn";
      btn.setAttribute("role", "radio");
      btn.setAttribute("aria-checked", String(state.activeTool === tool.id));
      btn.dataset.tool = tool.id;

      const name = document.createElement("span");
      name.textContent = tool.label;
      const key = document.createElement("span");
      key.className = "pixel-tool-key owo-mono";
      key.textContent = tool.key;
      btn.append(name, key);

      btn.addEventListener("click", () => {
        state.activeTool = tool.id;
        renderTools();
      });
      toolList.appendChild(btn);
    }
  }

  function renderLayers() {
    if (!layerList) {
      return;
    }
    layerList.replaceChildren();
    for (const layer of state.layers) {
      const li = document.createElement("li");
      li.className = "pixel-layer-item";
      li.dataset.active = String(layer.id === state.activeLayerId);

      const nameSpan = document.createElement("span");
      nameSpan.textContent = layer.name;
      const visBtn = document.createElement("button");
      visBtn.type = "button";
      visBtn.className = "pixel-layer-vis owo-mono";
      visBtn.textContent = layer.visible ? "ON" : "OFF";
      visBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        layer.visible = !layer.visible;
        renderLayers();
      });

      li.addEventListener("click", () => {
        state.activeLayerId = layer.id;
        renderLayers();
      });
      li.append(nameSpan, visBtn);
      layerList.appendChild(li);
    }
  }

  function renderPalette() {
    if (!paletteGrid) {
      return;
    }
    paletteGrid.replaceChildren();
    state.palette.forEach((rgba, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "pixel-swatch";
      btn.setAttribute("role", "option");
      btn.setAttribute("aria-selected", String(idx === state.activeColorIndex));
      btn.setAttribute("aria-label", `Color ${idx}: ${rgbaToHex(rgba)}`);

      const chip = document.createElement("canvas");
      chip.className = "pixel-swatch-chip";
      chip.width = 16;
      chip.height = 16;
      const cctx = chip.getContext("2d");
      if (cctx) {
        cctx.fillStyle = rgbaToHex(rgba);
        cctx.fillRect(0, 0, 16, 16);
      }
      btn.appendChild(chip);

      btn.addEventListener("click", () => {
        state.activeColorIndex = idx;
        renderPalette();
      });
      paletteGrid.appendChild(btn);
    });
    if (paletteActiveHex) {
      paletteActiveHex.textContent = rgbaToHex(state.palette[state.activeColorIndex]);
    }
  }

  // DirtyRect stream subscription to owo-pixeld
  const stream = new DirtyRectStreamClient({
    onDirtyRect: (ev) => {
      state.revision = Math.max(state.revision, ev.revision);
      if (ev.dirty_rect && ev.rgba) {
        renderer.applyPatch(ev.dirty_rect, ev.rgba);
        renderer.scheduleRender();
      }
      updateViewportHud();
    },
    onDocChanged: (ev) => {
      state.revision = Math.max(state.revision, ev.revision);
      updateViewportHud();
    },
    onLockChanged: (ev) => {
      if (typeof ev.takeover_active === "boolean") {
        state.takeoverActive = ev.takeover_active;
        if (lockBadge) {
          lockBadge.textContent = state.takeoverActive ? "Lock: Human Takeover" : "Lock: Ready";
        }
      }
    },
    onStatus: (status) => {
      if (streamBadge) {
        streamBadge.textContent = `Stream: ${status}`;
      }
    },
  });

  // Theme switcher across all 9 OwO themes
  if (themeSelect instanceof HTMLSelectElement) {
    themeSelect.addEventListener("change", () => {
      const owo = globalThis.OwOUI;
      if (owo && typeof owo.applyTheme === "function") {
        owo.applyTheme(themeSelect.value);
      } else {
        document.documentElement.dataset.owoTheme = themeSelect.value;
      }
    });
  }

  document.getElementById("zoom-in-btn")?.addEventListener("click", () => {
    renderer.setZoom(stepZoom(renderer.zoom, 1));
    updateViewportHud();
    renderer.scheduleRender();
  });
  document.getElementById("zoom-out-btn")?.addEventListener("click", () => {
    renderer.setZoom(stepZoom(renderer.zoom, -1));
    updateViewportHud();
    renderer.scheduleRender();
  });
  document.getElementById("zoom-fit-btn")?.addEventListener("click", () => {
    renderer.centerCanvas();
    renderer.scheduleRender();
  });
  tileToggle?.addEventListener("click", () => {
    renderer.setTileWrap(!renderer.tileWrap);
    updateViewportHud();
    renderer.scheduleRender();
  });
  document.getElementById("layer-add-btn")?.addEventListener("click", () => {
    const nextId = state.layers.length + 1;
    state.layers.unshift({ id: nextId, name: `Layer ${nextId}`, visible: true });
    state.activeLayerId = nextId;
    renderLayers();
  });

  function applyPointerToolAt(pt) {
    if (hudCoords) {
      hudCoords.textContent = pt.inBounds ? `X: ${pt.x} Y: ${pt.y}` : "X: — Y: —";
    }
    if (!pt.inBounds) {
      return;
    }
    if (state.activeTool === "eraser") {
      renderer.setPixel(pt.x, pt.y, [0, 0, 0, 0]);
      state.revision += 1;
      renderer.scheduleRender();
      updateViewportHud();
    } else if (state.activeTool === "eyedropper") {
      const px = renderer.getPixel(pt.x, pt.y);
      if (px && px[3] > 0) {
        state.palette[state.activeColorIndex] = px;
        renderPalette();
      }
    } else if (state.activeTool === "pencil") {
      renderer.setPixel(pt.x, pt.y, state.palette[state.activeColorIndex]);
      state.revision += 1;
      renderer.scheduleRender();
      updateViewportHud();
    }
  }

  function canvasPointFromEvent(ev) {
    const rect = canvas.getBoundingClientRect();
    return screenToCanvas(ev.clientX - rect.left, ev.clientY - rect.top, renderer.viewportState());
  }

  function endPointerGesture() {
    state.drawing = false;
    state.panning = false;
    state.lastPointer = null;
  }

  canvas.addEventListener("pointerdown", (ev) => {
    if (ev.button === 1 || (ev.button === 0 && state.activeTool === "pan")) {
      canvas.setPointerCapture?.(ev.pointerId);
      state.panning = true;
      state.lastPointer = { x: ev.clientX, y: ev.clientY };
      return;
    }
    if (ev.button !== 0) {
      return;
    }
    canvas.setPointerCapture?.(ev.pointerId);
    state.drawing = true;
    applyPointerToolAt(canvasPointFromEvent(ev));
  });

  canvas.addEventListener("pointermove", (ev) => {
    if (state.panning && state.lastPointer) {
      renderer.panBy(ev.clientX - state.lastPointer.x, ev.clientY - state.lastPointer.y);
      state.lastPointer = { x: ev.clientX, y: ev.clientY };
      renderer.scheduleRender();
      return;
    }
    const pt = canvasPointFromEvent(ev);
    if (state.drawing) {
      applyPointerToolAt(pt);
    } else if (hudCoords) {
      hudCoords.textContent = pt.inBounds ? `X: ${pt.x} Y: ${pt.y}` : "X: — Y: —";
    }
  });

  canvas.addEventListener("pointerup", endPointerGesture);
  canvas.addEventListener("pointercancel", endPointerGesture);
  canvas.addEventListener("lostpointercapture", endPointerGesture);

  canvas.addEventListener("wheel", (ev) => {
    ev.preventDefault();
    const rect = canvas.getBoundingClientRect();
    const delta = ev.deltaY < 0 ? 1 : -1;
    renderer.setZoom(stepZoom(renderer.zoom, delta), ev.clientX - rect.left, ev.clientY - rect.top);
    updateViewportHud();
    renderer.scheduleRender();
  }, { passive: false });

  document.addEventListener("keydown", (ev) => {
    if (ev.metaKey || ev.ctrlKey || ev.altKey) {
      return;
    }
    if (ev.target instanceof HTMLSelectElement || ev.target instanceof HTMLInputElement) {
      return;
    }
    const upper = ev.key.toUpperCase();
    const matched = TOOLS.find((t) => t.key === upper);
    if (matched) {
      state.activeTool = matched.id;
      renderTools();
      return;
    }
    if (ev.key === "=" || ev.key === "+") {
      renderer.setZoom(stepZoom(renderer.zoom, 1));
      updateViewportHud();
      renderer.scheduleRender();
    } else if (ev.key === "-") {
      renderer.setZoom(stepZoom(renderer.zoom, -1));
      updateViewportHud();
      renderer.scheduleRender();
    } else if (upper === "T") {
      renderer.setTileWrap(!renderer.tileWrap);
      updateViewportHud();
      renderer.scheduleRender();
    }
  });

  if (typeof globalThis.ResizeObserver === "function") {
    const ro = new globalThis.ResizeObserver(() => syncCanvasSize());
    ro.observe(canvas);
  }
  window.addEventListener("resize", syncCanvasSize);

  renderTools();
  renderLayers();
  renderPalette();
  syncCanvasSize();
  updateViewportHud();
  stream.connect();

  // Expose shell handle for PIX-14 live-watchable agent painting hooks and verification
  globalThis.__owoPixelShell = Object.freeze({ renderer, stream, state });
}

if (typeof document !== "undefined") {
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", initEditorShell);
  } else {
    initEditorShell();
  }
}
