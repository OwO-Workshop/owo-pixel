// OwO Pixel WebView editor shell bootstrap (Zero-WASM Canvas2D, strict CSP: script-src 'self').

import {
  CANVAS_PRESETS,
  Canvas2DRenderer,
  DEFAULT_MAX_CANVAS_DIM,
  MAX_CANVAS_DIM,
  MIN_CANVAS_DIM,
  normalizeCanvasLimits,
  screenToCanvas,
  shouldDrawPixelGrid,
  stepZoom,
  validateCanvasDimensions,
} from "./viewport.js";
import { DirtyRectStreamClient } from "./stream.js";
import {
  BLEND_MODES,
  TimelineController,
  buildRangeSequence,
  durationMsToFps,
  fpsToDurationMs,
} from "./timeline.js";
import { ProcgenPanelController, normalizeSeed } from "./procgen.js";
import {
  EXPORT_PRESETS,
  ExportDialogController,
  defaultExportPathForPreset,
  exportStandaloneBrowser,
} from "./export.js";
import { CURSOR_IDLE_HIDE_MS, LiveAgentController, fetchRegionRgba } from "./live-agent.js";
import {
  UnifiedHistoryStack,
  applyCelDelta,
  decodeStandaloneOpix,
  encodeStandaloneOpix,
  unionDirtyRects,
} from "./history.js";
import { PaletteController, parseHexColor, rgbaToHex } from "./palette.js";
import {
  MAX_LASSO_VERTICES,
  SelectionMask,
  expandMirrorPoints,
  floodFillCoords,
  normalizeBrushSize,
  normalizeDitherMode,
  normalizeFillConnectivity,
  normalizeMirrorMode,
  normalizeShapeMode,
  pixelPerfectStroke,
  rasterizeEllipse,
  rasterizeLine,
  rasterizeRect,
  sampleDitherColor,
  stampBrush,
} from "./selection.js";
import { mountEmbeddedStudio } from "./embedded.js";

const TOOLS = Object.freeze([
  { id: "pencil", label: "Pencil", key: "B" },
  { id: "eraser", label: "Eraser", key: "E" },
  { id: "fill", label: "Fill", key: "G" },
  { id: "line", label: "Line", key: "L" },
  { id: "rect", label: "Rect", key: "R" },
  { id: "ellipse", label: "Ellipse", key: "C" },
  { id: "eyedropper", label: "Picker", key: "I" },
  { id: "select", label: "Select", key: "M" },
  { id: "lasso", label: "Lasso", key: "O" },
  { id: "wand", label: "Wand", key: "W" },
  { id: "pan", label: "Pan", key: "H" },
]);

const SVG_NS = "http://www.w3.org/2000/svg";

const SVG_ICONS = Object.freeze({
  pencil: [["path", { d: "M11.6 2.4l2 2-7.8 7.8-2.8.8.8-2.8 7.8-7.8z", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-linejoin": "round" }], ["path", { d: "M9.8 4.2l2 2", fill: "none", stroke: "currentColor", "stroke-width": "1.4" }]],
  eraser: [["path", { d: "M9.5 3.2l3.8 3.8-5.3 5.3H4.6L2.7 10.4 9.5 3.2z", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-linejoin": "round" }], ["path", { d: "M7.2 12.3h6.3", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-linecap": "round" }]],
  fill: [["path", { d: "M3 8.5L7.8 3.7l4.5 4.5-4.8 4.8L3 8.5z", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-linejoin": "round" }], ["path", { d: "M6.2 2.3l1.6 1.6M13.2 10.2c.8 1 .8 2.2 0 2.8-.8.6-1.9 0-1.9-1.1 0-.7.5-1.3 1-1.7l.9 0z", fill: "currentColor" }]],
  line: [["path", { d: "M3 13L13 3", fill: "none", stroke: "currentColor", "stroke-width": "1.6", "stroke-linecap": "round" }], ["circle", { cx: "3.2", cy: "12.8", r: "1.4", fill: "currentColor" }], ["circle", { cx: "12.8", cy: "3.2", r: "1.4", fill: "currentColor" }]],
  rect: [["rect", { x: "2.8", y: "3.5", width: "10.4", height: "9", rx: "1", fill: "none", stroke: "currentColor", "stroke-width": "1.5" }]],
  ellipse: [["ellipse", { cx: "8", cy: "8", rx: "5.2", ry: "4.4", fill: "none", stroke: "currentColor", "stroke-width": "1.5" }]],
  eyedropper: [["path", { d: "M10.2 3.2l2.6 2.6M9.4 4.4l2.2 2.2-5.4 5.4-2.5.7.7-2.5 5-5.8z", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-linecap": "round", "stroke-linejoin": "round" }]],
  select: [["rect", { x: "2.8", y: "3.2", width: "10.4", height: "9.6", rx: "0.8", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-dasharray": "2.4 2" }]],
  lasso: [["path", { d: "M8 3.2c3.2 0 5.4 1.8 5.4 4.1 0 2.2-2.2 4-5.4 4-3.2 0-5.4-1.8-5.4-4 0-2.3 2.2-4.1 5.4-4.1z", fill: "none", stroke: "currentColor", "stroke-width": "1.4" }], ["path", { d: "M6.5 11.2c-.8.9-.6 2.1.5 2.4 1 .3 1.9-.3 1.7-1.2", fill: "none", stroke: "currentColor", "stroke-width": "1.3", "stroke-linecap": "round" }]],
  wand: [["path", { d: "M3 13l6.8-6.8", fill: "none", stroke: "currentColor", "stroke-width": "1.6", "stroke-linecap": "round" }], ["path", { d: "M11 2.2v2.2M11 7.2v1.6M8 5h1.6M12.4 5h2M9.2 3.2l1 1M12.6 6.6l1 1", fill: "none", stroke: "currentColor", "stroke-width": "1.3", "stroke-linecap": "round" }]],
  pan: [["path", { d: "M5 8.2V4.5a.9.9 0 0 1 1.8 0v2.7M6.8 6.8V3.5a.9.9 0 0 1 1.8 0v3.5M8.6 6.8V4.2a.9.9 0 0 1 1.8 0v3.3M10.4 7.2V5.5a.9.9 0 0 1 1.8 0v4.3c0 2.3-1.6 3.7-3.8 3.7-2 0-3.4-1.1-4.3-2.9l-.9-1.8a.9.9 0 0 1 1.6-.8l.2.2", fill: "none", stroke: "currentColor", "stroke-width": "1.3", "stroke-linecap": "round", "stroke-linejoin": "round" }]],
  eye: [["path", { d: "M1.8 8s2.3-4.2 6.2-4.2S14.2 8 14.2 8s-2.3 4.2-6.2 4.2S1.8 8 1.8 8z", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-linejoin": "round" }], ["circle", { cx: "8", cy: "8", r: "1.9", fill: "currentColor" }]],
  eyeOff: [["path", { d: "M2.5 2.5l11 11M6.3 4.1A6.5 6.5 0 0 1 8 3.8c3.9 0 6.2 4.2 6.2 4.2a10.4 10.4 0 0 1-2.1 2.6M9.7 11.9A6.5 6.5 0 0 1 8 12.2C4.1 12.2 1.8 8 1.8 8a10.8 10.8 0 0 1 2.3-2.8", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-linecap": "round", "stroke-linejoin": "round" }]],
  lock: [["rect", { x: "3.5", y: "7.2", width: "9", height: "6.2", rx: "1.2", fill: "none", stroke: "currentColor", "stroke-width": "1.4" }], ["path", { d: "M5.5 7.2V5.3a2.5 2.5 0 0 1 5 0v1.9", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-linecap": "round" }]],
  unlock: [["rect", { x: "3.5", y: "7.2", width: "9", height: "6.2", rx: "1.2", fill: "none", stroke: "currentColor", "stroke-width": "1.4" }], ["path", { d: "M5.5 7.2V5.3a2.5 2.5 0 0 1 4.8-1", fill: "none", stroke: "currentColor", "stroke-width": "1.4", "stroke-linecap": "round" }]],
  play: [["path", { d: "M5 3.2L12.5 8 5 12.8V3.2z", fill: "currentColor" }]],
  pause: [["rect", { x: "4.2", y: "3.5", width: "2.6", height: "9", rx: "0.6", fill: "currentColor" }], ["rect", { x: "9.2", y: "3.5", width: "2.6", height: "9", rx: "0.6", fill: "currentColor" }]],
});

function createSvgIcon(name, size = 16, className = "") {
  const mk = (tag) =>
    typeof document.createElementNS === "function"
      ? document.createElementNS(SVG_NS, tag)
      : document.createElement(tag);
  const svg = mk("svg");
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("aria-hidden", "true");
  if (className) {
    svg.setAttribute("class", className);
  }
  const shapes = SVG_ICONS[name] || [];
  for (const [tag, attrs] of shapes) {
    const node = mk(tag);
    for (const [k, v] of Object.entries(attrs)) {
      node.setAttribute(k, v);
    }
    svg.appendChild(node);
  }
  return svg;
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

  const palette = new PaletteController({
    docId: "",
    onChange: () => {
      syncPaletteStateMirror();
      renderPalette();
      updateViewportHud();
    },
  });

  const state = {
    docId: null,
    connectionMode: "standalone",
    dirty: false,
    lastSavePath: "project.opix",
    lastRpcError: null,
    activeHumanDelta: null,
    activeTool: "pencil",
    activeColorIndex: palette.activeColorIndex,
    secondaryColorIndex: palette.secondaryColorIndex,
    palette: palette.palette,
    layers: [
      { id: 1, name: "Layer 1", visible: true, locked: false, opacity: 255, blendMode: "normal" },
      { id: 2, name: "Background", visible: true, locked: false, opacity: 255, blendMode: "normal" },
    ],
    nextLayerId: 3,
    activeLayerId: 1,
    renamingLayerId: null,
    revision: 0,
    takeoverActive: false,
    drawing: false,
    drawingSecondary: false,
    panning: false,
    spacePanHeld: false,
    spacePanDragged: false,
    spacePanPrevTool: null,
    maxCanvasWidth: DEFAULT_MAX_CANVAS_DIM,
    maxCanvasHeight: DEFAULT_MAX_CANVAS_DIM,
    lastPointer: null,
    lastCanvasPt: null,
    dragOrigin: null,
    lastShapeEnd: null,
    lassoPoints: [],
    strokePoints: [],
    strokeSavedPixels: null,
    strokeTarget: null,
    brushSize: 1,
    pixelPerfect: false,
    shapeMode: "outline",
    fillConnectivity: 4,
    mirrorMode: "none",
    ditherMode: "none",
    wandContiguous: true,
    wandTolerance: 0,
    selection: null,
  };

  function syncPaletteStateMirror() {
    state.palette = palette.palette;
    state.activeColorIndex = palette.activeColorIndex;
    state.secondaryColorIndex = palette.secondaryColorIndex;
  }

  const renderer = new Canvas2DRenderer({
    ctx,
    canvasWidth: 64,
    canvasHeight: 64,
    viewportWidth: canvas.clientWidth || 512,
    viewportHeight: canvas.clientHeight || 512,
    zoom: 8,
    tileWrap: false,
  });

  const timeline = new TimelineController({
    width: renderer.canvasWidth,
    height: renderer.canvasHeight,
    layerIds: state.layers.map((l) => l.id),
  });

  const selection = new SelectionMask(renderer.canvasWidth, renderer.canvasHeight);
  state.selection = selection;
  renderer.setSelectionMask(selection);

  function visibleLayerSet() {
    return new Set(state.layers.filter((l) => l.visible).map((l) => l.id));
  }

  function layerPropsMap() {
    const map = new Map();
    for (const layer of state.layers) {
      map.set(layer.id, { opacity: layer.opacity, blendMode: layer.blendMode });
    }
    return map;
  }

  function getLayerById(layerId) {
    return state.layers.find((l) => l.id === layerId) || null;
  }

  function writeCelPixel(layerId, frameIndex, x, y, rgba) {
    const layer = getLayerById(layerId);
    if (layer && (layer.locked || !layer.visible)) {
      return false;
    }
    const cel = timeline.getCel(layerId, frameIndex);
    if (!cel || x < 0 || y < 0 || x >= renderer.canvasWidth || y >= renderer.canvasHeight) {
      return false;
    }
    const off = (y * renderer.canvasWidth + x) * 4;
    const r = rgba[0] & 255;
    const g = rgba[1] & 255;
    const b = rgba[2] & 255;
    const a = rgba[3] & 255;
    const prevR = cel.rgba[off];
    const prevG = cel.rgba[off + 1];
    const prevB = cel.rgba[off + 2];
    const prevA = cel.rgba[off + 3];
    if (prevR === r && prevG === g && prevB === b && prevA === a) {
      return false;
    }
    if (
      state.activeHumanDelta &&
      state.activeHumanDelta.layerId === layerId &&
      state.activeHumanDelta.frameIndex === frameIndex
    ) {
      const existing = state.activeHumanDelta.deltas.get(off);
      if (existing) {
        existing[4] = r;
        existing[5] = g;
        existing[6] = b;
        existing[7] = a;
      } else {
        state.activeHumanDelta.deltas.set(off, [prevR, prevG, prevB, prevA, r, g, b, a]);
      }
      state.activeHumanDelta.dirtyRect = unionDirtyRects(state.activeHumanDelta.dirtyRect, {
        x,
        y,
        w: 1,
        h: 1,
      });
    }
    cel.rgba[off] = r;
    cel.rgba[off + 1] = g;
    cel.rgba[off + 2] = b;
    cel.rgba[off + 3] = a;
    return true;
  }

  // Seed a clean 4x4 OwO Brass corner registration mark on first boot
  const brass = state.palette[4];
  const starlight = state.palette[6];
  for (let i = 0; i < 4; i += 1) {
    writeCelPixel(1, 0, 2 + i, 2, brass);
    writeCelPixel(1, 0, 2, 2 + i, brass);
    writeCelPixel(1, 0, 61 - i, 61, starlight);
    writeCelPixel(1, 0, 61, 61 - i, starlight);
  }

  const zoomReadout = document.getElementById("zoom-readout");
  const gridBadge = document.getElementById("grid-badge");
  const tileToggle = document.getElementById("tile-wrap-toggle");
  const lockBadge = document.getElementById("lock-badge");
  const streamBadge = document.getElementById("stream-badge");
  const undoBtn = document.getElementById("undo-btn");
  const redoBtn = document.getElementById("redo-btn");
  const fileOpenBtn = document.getElementById("file-open-btn");
  const fileSaveBtn = document.getElementById("file-save-btn");
  const fileOpenInput = document.getElementById("file-open-input");
  const fileDialog = document.getElementById("file-dialog");
  const fileDialogTitle = document.getElementById("file-dialog-title");
  const filePathInput = document.getElementById("file-path-input");
  const fileDialogStatus = document.getElementById("file-dialog-status");
  const fileDialogSubmitBtn = document.getElementById("file-dialog-submit-btn");
  const rpcErrorBanner = document.getElementById("rpc-error-banner");
  const rpcErrorText = document.getElementById("rpc-error-text");
  const rpcErrorDismissBtn = document.getElementById("rpc-error-dismiss-btn");
  const hudCoords = document.getElementById("hud-coords");
  const hudCanvas = document.getElementById("hud-canvas");
  const hudFrame = document.getElementById("hud-frame");
  const hudDirty = document.getElementById("hud-dirty");
  const themeSelect = document.getElementById("theme-select");
  const toolList = document.getElementById("tool-list");
  const layerList = document.getElementById("layer-list");
  const layerUpBtn = document.getElementById("layer-up-btn");
  const layerDownBtn = document.getElementById("layer-down-btn");
  const layerDelBtn = document.getElementById("layer-del-btn");
  const layerBlendSelect = document.getElementById("layer-blend-select");
  const layerOpacityInput = document.getElementById("layer-opacity-input");
  const layerOpacityReadout = document.getElementById("layer-opacity-readout");
  const layerFeedback = document.getElementById("layer-feedback");
  const paletteGrid = document.getElementById("palette-grid");
  const paletteActiveHex = document.getElementById("palette-active-hex");
  const paletteFgChip = document.getElementById("palette-fg-chip");
  const paletteBgChip = document.getElementById("palette-bg-chip");
  const paletteSwapBtn = document.getElementById("palette-swap-btn");
  const paletteColorInput = document.getElementById("palette-color-input");
  const paletteHexInput = document.getElementById("palette-hex-input");
  const paletteAddBtn = document.getElementById("palette-add-btn");
  const paletteEditBtn = document.getElementById("palette-edit-btn");
  const paletteRemoveBtn = document.getElementById("palette-remove-btn");

  // Tool options controls
  const brushSizeInput = document.getElementById("brush-size-input");
  const pixelPerfectToggle = document.getElementById("pixel-perfect-toggle");
  const shapeModeSelect = document.getElementById("shape-mode-select");
  const fillConnectivitySelect = document.getElementById("fill-connectivity-select");

  // Selection, Symmetry & Bayer Dither controls
  const symmetrySelect = document.getElementById("symmetry-select");
  const ditherSelect = document.getElementById("dither-select");
  const selReadout = document.getElementById("sel-readout");
  const selAllBtn = document.getElementById("sel-all-btn");
  const selClearBtn = document.getElementById("sel-clear-btn");
  const selInvertBtn = document.getElementById("sel-invert-btn");
  const wandContiguousToggle = document.getElementById("wand-contiguous-toggle");
  const wandToleranceInput = document.getElementById("wand-tolerance-input");

  // Timeline dock DOM elements
  const timelinePrevBtn = document.getElementById("timeline-prev-btn");
  const timelinePlayBtn = document.getElementById("timeline-play-btn");
  const timelineStopBtn = document.getElementById("timeline-stop-btn");
  const timelineNextBtn = document.getElementById("timeline-next-btn");
  const timelineLoopBtn = document.getElementById("timeline-loop-btn");
  const timelineDirSelect = document.getElementById("timeline-dir-select");
  const timelineDelFrameBtn = document.getElementById("timeline-del-frame-btn");
  const timelineLinkBtn = document.getElementById("timeline-link-cel-btn");
  const timelineLinkSourceSelect = document.getElementById("timeline-link-source-select");
  const timelineDurationInput = document.getElementById("timeline-duration-input");
  const timelineFpsInput = document.getElementById("timeline-fps-input");
  const timelineTagSelect = document.getElementById("timeline-tag-select");
  const timelineEditTagBtn = document.getElementById("timeline-edit-tag-btn");
  const timelineDelTagBtn = document.getElementById("timeline-del-tag-btn");
  const timelineTagBars = document.getElementById("timeline-tag-bars");
  const timelineGrid = document.getElementById("timeline-grid");
  const onionSkinGroup = document.getElementById("onion-skin-group");
  const onionToggle = document.getElementById("onion-skin-toggle");
  const onionPrevInput = document.getElementById("onion-prev-input");
  const onionNextInput = document.getElementById("onion-next-input");
  const onionOpacityInput = document.getElementById("onion-opacity-input");
  const onionOpacityReadout = document.getElementById("onion-opacity-readout");

  // Animation tag CRUD dialog DOM elements
  const timelineTagDialog = document.getElementById("timeline-tag-dialog");
  const timelineTagDialogTitle = document.getElementById("timeline-tag-dialog-title");
  const timelineTagNameInput = document.getElementById("timeline-tag-name-input");
  const timelineTagFromInput = document.getElementById("timeline-tag-from-input");
  const timelineTagToInput = document.getElementById("timeline-tag-to-input");
  const timelineTagDirSelect = document.getElementById("timeline-tag-dir-select");
  const timelineTagStatus = document.getElementById("timeline-tag-status");
  const timelineTagSaveBtn = document.getElementById("timeline-tag-save-btn");
  const timelineTagDeleteBtn = document.getElementById("timeline-tag-delete-btn");

  // Procgen panel DOM elements
  const procgenToggle = document.getElementById("procgen-toggle");
  const procgenBody = document.getElementById("procgen-body");
  const procgenBiomeSelect = document.getElementById("procgen-biome-select");
  const procgenSeedInput = document.getElementById("procgen-seed-input");
  const procgenSeedSlider = document.getElementById("procgen-seed-slider");
  const procgenClutSelect = document.getElementById("procgen-clut-select");
  const procgenDitherSelect = document.getElementById("procgen-dither-select");
  const procgenStatus = document.getElementById("procgen-status");

  // Export dialog DOM elements
  const exportDialog = document.getElementById("export-dialog");
  const exportPresetSelect = document.getElementById("export-preset-select");
  const exportSizeSelect = document.getElementById("export-size-select");
  const exportSizeCanvasOpt = document.getElementById("export-size-canvas-opt");
  const exportClutSelect = document.getElementById("export-clut-select");
  const exportFormatSelect = document.getElementById("export-format-select");
  const exportPathInput = document.getElementById("export-path-input");
  const exportStatus = document.getElementById("export-status");

  // Canvas dimensions (New / Resize) dialog DOM elements
  const canvasSizeOpenBtn = document.getElementById("canvas-size-open-btn");
  const canvasSizeDialog = document.getElementById("canvas-size-dialog");
  const canvasModeSelect = document.getElementById("canvas-mode-select");
  const canvasPresetSelect = document.getElementById("canvas-preset-select");
  const canvasWidthInput = document.getElementById("canvas-width-input");
  const canvasHeightInput = document.getElementById("canvas-height-input");
  const canvasSizeStatus = document.getElementById("canvas-size-status");

  // Live agent painting & Instant Human Takeover Lock DOM elements
  const takeoverBanner = document.getElementById("takeover-banner");
  const takeoverBannerText = document.getElementById("takeover-banner-text");
  const takeoverReleaseBtn = document.getElementById("takeover-release-btn");
  const agentUndoBtn = document.getElementById("agent-undo-btn");
  const agentFeedToggle = document.getElementById("agent-feed-toggle");
  const agentFeedCount = document.getElementById("agent-feed-count");
  const agentFeedList = document.getElementById("agent-feed-list");

  function compositeActiveFrameToCanvas() {
    const vis = visibleLayerSet();
    const props = layerPropsMap();
    const composite = timeline.compositeFrame(timeline.activeFrameIndex, vis, props);
    renderer.applyPatch(
      { x: 0, y: 0, w: renderer.canvasWidth, h: renderer.canvasHeight },
      composite
    );
    renderer.setOnionOverlays(timeline.getOnionSkinGhosts(vis, props));
    renderer.scheduleRender();
  }

  let hasInitialViewportMount = false;

  function syncCanvasSize() {
    const rect = canvas.getBoundingClientRect();
    const hasLayout = Number.isFinite(rect.width) && rect.width > 0 && Number.isFinite(rect.height) && rect.height > 0;
    const w = Math.max(1, Math.floor(rect.width || 512));
    const h = Math.max(1, Math.floor(rect.height || 512));
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
      renderer.resizeViewport(w, h);
      if (!hasInitialViewportMount) {
        renderer.centerCanvas();
      }
    }
    if (hasLayout) {
      hasInitialViewportMount = true;
    }
    renderer.scheduleRender();
  }

  let embeddedStudio = null;

  function updateViewportHud() {
    if (zoomReadout) zoomReadout.textContent = `${renderer.zoom}×`;
    embeddedStudio?.syncZoom(renderer.zoom);
    if (gridBadge) gridBadge.textContent = shouldDrawPixelGrid(renderer.zoom) ? "Grid: ON" : "Grid: ≥8×";
    if (tileToggle) {
      tileToggle.setAttribute("aria-pressed", String(renderer.tileWrap));
      tileToggle.classList.toggle("pixel-btn-active", renderer.tileWrap);
    }
    if (hudCanvas) hudCanvas.textContent = `${renderer.canvasWidth}×${renderer.canvasHeight} · CLUT-${state.palette.length}`;
    if (canvasSizeOpenBtn) canvasSizeOpenBtn.textContent = `${renderer.canvasWidth}×${renderer.canvasHeight} ▾`;
    if (exportSizeCanvasOpt) exportSizeCanvasOpt.textContent = `Active Canvas (${renderer.canvasWidth}×${renderer.canvasHeight})`;
    if (hudFrame) {
      const cur = timeline.frames[timeline.activeFrameIndex];
      hudFrame.textContent = `Frame ${timeline.activeFrameIndex + 1}/${timeline.frames.length} · ${cur ? cur.durationMs : 100}ms`;
    }
    if (hudDirty) hudDirty.textContent = `Rev: ${state.revision} · Events: ${stream.eventsApplied}`;
    if (selReadout) selReadout.textContent = selection.hasSelection() ? `${selection.selectedCount}px` : "None";
    if (wandContiguousToggle) {
      wandContiguousToggle.textContent = state.wandContiguous ? "Wand: Contig" : "Wand: Global";
      wandContiguousToggle.setAttribute("aria-pressed", String(state.wandContiguous));
      wandContiguousToggle.classList.toggle("pixel-btn-active", state.wandContiguous);
    }
    if (pixelPerfectToggle) {
      pixelPerfectToggle.setAttribute("aria-pressed", String(state.pixelPerfect));
      pixelPerfectToggle.classList.toggle("pixel-btn-active", state.pixelPerfect);
    }
  }

  function renderTools() {
    if (canvas) canvas.dataset.tool = state.activeTool;
    embeddedStudio?.renderTools();
    if (!toolList) return;
    toolList.replaceChildren();
    for (const tool of TOOLS) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "pixel-tool-btn";
      btn.setAttribute("role", "radio");
      btn.setAttribute("aria-checked", String(state.activeTool === tool.id));
      btn.dataset.tool = tool.id;
      btn.title = `${tool.label} (${tool.key})`;

      const icon = createSvgIcon(tool.id, 16, "pixel-tool-icon");
      const name = document.createElement("span");
      name.className = "pixel-tool-label";
      name.textContent = tool.label;
      const key = document.createElement("kbd");
      key.className = "pixel-tool-key owo-mono";
      key.textContent = tool.key;
      btn.append(icon, name, key);

      btn.addEventListener("click", () => {
        if (state.drawing) {
          endPointerGesture(null);
        }
        state.activeTool = tool.id;
        renderTools();
      });
      toolList.appendChild(btn);
    }
  }

  function setLayerFeedback(message) {
    if (!layerFeedback) {
      return;
    }
    const text = typeof message === "string" ? message : "";
    layerFeedback.textContent = text;
    layerFeedback.hidden = text.length === 0;
  }

  function checkActiveLayerWritable(actionLabel = "edit") {
    const layer = getLayerById(state.activeLayerId);
    if (!layer) {
      const message = "No active layer selected";
      setLayerFeedback(message);
      return { ok: false, reason: "no_layer", message };
    }
    if (layer.locked) {
      const message = `Layer "${layer.name}" is locked — unlock to ${actionLabel}`;
      setLayerFeedback(message);
      return { ok: false, reason: "locked", message };
    }
    if (!layer.visible) {
      const message = `Layer "${layer.name}" is hidden — show layer to ${actionLabel}`;
      setLayerFeedback(message);
      return { ok: false, reason: "hidden", message };
    }
    setLayerFeedback("");
    return { ok: true, layer };
  }

  function addLayer(customName = null) {
    const nextId = state.nextLayerId;
    state.nextLayerId += 1;
    const name =
      typeof customName === "string" && customName.trim().length > 0
        ? customName.trim().slice(0, 256)
        : `Layer ${nextId}`;
    state.layers.unshift({
      id: nextId,
      name,
      visible: true,
      locked: false,
      opacity: 255,
      blendMode: "normal",
    });
    timeline.addLayer(nextId);
    state.activeLayerId = nextId;
    timeline.selectCell(nextId, timeline.activeFrameIndex);
    setLayerFeedback("");
    renderLayers();
    renderTimeline();
    compositeActiveFrameToCanvas();
    return { ok: true, id: nextId };
  }

  function deleteLayer(layerId) {
    const idx = state.layers.findIndex((l) => l.id === layerId);
    if (idx === -1) {
      return { ok: false, reason: "not_found" };
    }
    const layer = state.layers[idx];
    if (layer.locked) {
      const message = `Layer "${layer.name}" is locked — unlock to delete`;
      setLayerFeedback(message);
      return { ok: false, reason: "locked", message };
    }
    if (state.layers.length <= 1) {
      const message = "Cannot delete the last remaining layer";
      setLayerFeedback(message);
      return { ok: false, reason: "last_layer", message };
    }
    if (!timeline.removeLayer(layerId)) {
      return { ok: false, reason: "timeline_rejected" };
    }
    state.layers.splice(idx, 1);
    state.activeLayerId = timeline.activeLayerId;
    if (state.renamingLayerId === layerId) {
      state.renamingLayerId = null;
    }
    setLayerFeedback("");
    renderLayers();
    renderTimeline();
    compositeActiveFrameToCanvas();
    return { ok: true, activeLayerId: state.activeLayerId };
  }

  function moveLayer(layerId, delta) {
    const idx = state.layers.findIndex((l) => l.id === layerId);
    if (idx === -1 || !Number.isInteger(delta) || delta === 0) {
      return { ok: false, reason: "invalid_move" };
    }
    const target = idx + delta;
    if (target < 0 || target >= state.layers.length) {
      return { ok: false, reason: "out_of_bounds" };
    }
    if (!timeline.moveLayer(layerId, delta)) {
      return { ok: false, reason: "timeline_rejected" };
    }
    const [item] = state.layers.splice(idx, 1);
    state.layers.splice(target, 0, item);
    setLayerFeedback("");
    renderLayers();
    renderTimeline();
    compositeActiveFrameToCanvas();
    return { ok: true, index: target };
  }

  function setLayerLocked(layerId, locked) {
    const layer = getLayerById(layerId);
    if (!layer) {
      return { ok: false, reason: "not_found" };
    }
    layer.locked = Boolean(locked);
    if (layer.locked && state.renamingLayerId === layerId) {
      state.renamingLayerId = null;
    }
    setLayerFeedback("");
    renderLayers();
    return { ok: true, locked: layer.locked };
  }

  function setLayerVisible(layerId, visible) {
    const layer = getLayerById(layerId);
    if (!layer) {
      return { ok: false, reason: "not_found" };
    }
    layer.visible = Boolean(visible);
    setLayerFeedback("");
    renderLayers();
    compositeActiveFrameToCanvas();
    return { ok: true, visible: layer.visible };
  }

  function setLayerOpacity(layerId, rawOpacity) {
    const layer = getLayerById(layerId);
    if (!layer) {
      return { ok: false, reason: "not_found" };
    }
    if (
      rawOpacity === null ||
      rawOpacity === undefined ||
      typeof rawOpacity === "boolean" ||
      (typeof rawOpacity === "string" && rawOpacity.trim().length === 0)
    ) {
      return { ok: false, reason: "invalid_opacity" };
    }
    const n = Math.trunc(Number(rawOpacity));
    if (!Number.isFinite(n)) {
      return { ok: false, reason: "invalid_opacity" };
    }
    layer.opacity = Math.max(0, Math.min(255, n));
    syncActiveLayerControls();
    compositeActiveFrameToCanvas();
    return { ok: true, opacity: layer.opacity };
  }

  function setLayerBlendMode(layerId, blendMode) {
    const layer = getLayerById(layerId);
    if (!layer) {
      return { ok: false, reason: "not_found" };
    }
    if (typeof blendMode !== "string" || !BLEND_MODES.includes(blendMode)) {
      return { ok: false, reason: "invalid_blend_mode" };
    }
    layer.blendMode = blendMode;
    syncActiveLayerControls();
    compositeActiveFrameToCanvas();
    return { ok: true, blendMode: layer.blendMode };
  }

  const utf8Encoder = typeof TextEncoder === "function" ? new TextEncoder() : null;

  function renameLayer(layerId, rawName) {
    const layer = getLayerById(layerId);
    if (!layer) {
      return { ok: false, reason: "not_found" };
    }
    if (layer.locked) {
      const message = `Layer "${layer.name}" is locked — unlock to rename`;
      setLayerFeedback(message);
      return { ok: false, reason: "locked", message };
    }
    const trimmed = typeof rawName === "string" ? rawName.trim() : "";
    const byteLen = utf8Encoder ? utf8Encoder.encode(trimmed).length : trimmed.length;
    if (trimmed.length === 0 || byteLen > 256 || trimmed.includes("\0")) {
      const message = "Layer name must be 1..256 UTF-8 bytes";
      setLayerFeedback(message);
      return { ok: false, reason: "invalid_name", message };
    }
    layer.name = trimmed;
    state.renamingLayerId = null;
    setLayerFeedback("");
    renderLayers();
    renderTimeline();
    return { ok: true, name: layer.name };
  }

  function syncActiveLayerControls() {
    const activeIdx = state.layers.findIndex((l) => l.id === state.activeLayerId);
    const active = activeIdx >= 0 ? state.layers[activeIdx] : null;
    if (layerUpBtn instanceof HTMLButtonElement) {
      layerUpBtn.disabled = !active || activeIdx <= 0;
    }
    if (layerDownBtn instanceof HTMLButtonElement) {
      layerDownBtn.disabled = !active || activeIdx >= state.layers.length - 1;
    }
    if (layerDelBtn instanceof HTMLButtonElement) {
      layerDelBtn.disabled = !active || active.locked || state.layers.length <= 1;
    }
    if (layerBlendSelect instanceof HTMLSelectElement) {
      layerBlendSelect.value = active ? active.blendMode : "normal";
      layerBlendSelect.disabled = !active;
    }
    if (layerOpacityInput instanceof HTMLInputElement) {
      layerOpacityInput.value = active ? String(active.opacity) : "255";
      layerOpacityInput.disabled = !active;
    }
    if (layerOpacityReadout) {
      const pct = active ? Math.round((active.opacity * 100) / 255) : 100;
      layerOpacityReadout.textContent = `${pct}%`;
    }
  }

  function renderLayers() {
    syncActiveLayerControls();
    if (!layerList) {
      return;
    }
    layerList.replaceChildren();
    const total = state.layers.length;
    for (let idx = 0; idx < total; idx += 1) {
      const layer = state.layers[idx];
      const li = document.createElement("li");
      li.className = "pixel-layer-item";
      li.dataset.layerId = String(layer.id);
      li.dataset.active = String(layer.id === state.activeLayerId);
      li.dataset.locked = String(layer.locked);
      li.dataset.visible = String(layer.visible);

      if (state.renamingLayerId === layer.id && !layer.locked) {
        const input = document.createElement("input");
        input.type = "text";
        input.className = "pixel-layer-rename-input";
        input.maxLength = 256;
        input.value = layer.name;
        input.setAttribute("aria-label", `Rename ${layer.name}`);
        let settled = false;
        const commit = () => {
          if (settled) {
            return;
          }
          settled = true;
          const res = renameLayer(layer.id, input.value);
          if (!res.ok) {
            state.renamingLayerId = null;
            renderLayers();
          }
        };
        input.addEventListener("click", (ev) => ev.stopPropagation());
        input.addEventListener("keydown", (ev) => {
          ev.stopPropagation();
          if (ev.key === "Enter") {
            ev.preventDefault();
            commit();
          } else if (ev.key === "Escape") {
            ev.preventDefault();
            settled = true;
            state.renamingLayerId = null;
            renderLayers();
          }
        });
        input.addEventListener("blur", commit);
        li.appendChild(input);
      } else {
        const nameSpan = document.createElement("span");
        nameSpan.className = "pixel-layer-name";
        nameSpan.textContent = layer.name;
        nameSpan.title = "Double-click to rename";
        nameSpan.addEventListener("dblclick", (ev) => {
          ev.stopPropagation();
          if (layer.locked) {
            setLayerFeedback(`Layer "${layer.name}" is locked — unlock to rename`);
            return;
          }
          state.renamingLayerId = layer.id;
          renderLayers();
          const input = layerList.querySelector(".pixel-layer-rename-input");
          if (input instanceof HTMLInputElement) {
            input.focus();
            input.select();
          }
        });
        li.appendChild(nameSpan);
      }

      const actions = document.createElement("div");
      actions.className = "pixel-layer-actions";

      const lockBtn = document.createElement("button");
      lockBtn.type = "button";
      lockBtn.className = "pixel-layer-action-btn pixel-icon-btn";
      lockBtn.dataset.action = "lock";
      lockBtn.title = layer.locked ? "Unlock layer" : "Lock layer";
      lockBtn.setAttribute("aria-label", layer.locked ? `Unlock ${layer.name}` : `Lock ${layer.name}`);
      lockBtn.setAttribute("aria-pressed", String(layer.locked));
      lockBtn.appendChild(createSvgIcon(layer.locked ? "lock" : "unlock", 13));
      lockBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        setLayerLocked(layer.id, !layer.locked);
      });

      const visBtn = document.createElement("button");
      visBtn.type = "button";
      visBtn.className = "pixel-layer-vis pixel-icon-btn";
      visBtn.dataset.action = "vis";
      visBtn.title = layer.visible ? "Hide layer" : "Show layer";
      visBtn.setAttribute("aria-label", layer.visible ? `Hide ${layer.name}` : `Show ${layer.name}`);
      visBtn.setAttribute("aria-pressed", String(layer.visible));
      visBtn.appendChild(createSvgIcon(layer.visible ? "eye" : "eyeOff", 14));
      visBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        setLayerVisible(layer.id, !layer.visible);
      });

      actions.append(lockBtn, visBtn);

      li.addEventListener("click", () => {
        if (state.activeLayerId === layer.id) {
          return;
        }
        state.activeLayerId = layer.id;
        timeline.selectCell(layer.id, timeline.activeFrameIndex);
        setLayerFeedback("");
        // Update active markers in place so click 1 -> click 2 dblclick on nameSpan is never detached.
        for (const child of layerList.children) {
          if (child && child.dataset) {
            child.dataset.active = String(Number(child.dataset.layerId) === state.activeLayerId);
          }
        }
        syncActiveLayerControls();
        renderTimeline();
      });
      li.appendChild(actions);
      layerList.appendChild(li);
    }
  }

  function fillChipCanvas(el, rgba) {
    if (!(el instanceof HTMLCanvasElement)) {
      return;
    }
    const cctx = el.getContext("2d");
    if (cctx) {
      cctx.fillStyle = rgbaToHex(rgba);
      cctx.fillRect(0, 0, el.width, el.height);
    }
  }

  function renderPalette() {
    if (!paletteGrid) {
      return;
    }
    paletteGrid.dataset.dense = String(palette.palette.length > 16);
    paletteGrid.replaceChildren();
    palette.palette.forEach((rgba, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "pixel-swatch";
      btn.setAttribute("role", "option");
      btn.setAttribute("aria-selected", String(idx === palette.activeColorIndex));
      btn.dataset.secondary = String(idx === palette.secondaryColorIndex);
      btn.setAttribute("aria-label", `Color ${idx}: ${rgbaToHex(rgba)}`);

      const chip = document.createElement("canvas");
      chip.className = "pixel-swatch-chip";
      chip.width = 16;
      chip.height = 16;
      fillChipCanvas(chip, rgba);
      btn.appendChild(chip);

      btn.addEventListener("click", () => {
        palette.selectPrimary(idx);
      });
      btn.addEventListener("contextmenu", (ev) => {
        ev.preventDefault();
        palette.selectSecondary(idx);
      });
      paletteGrid.appendChild(btn);
    });

    const fg = palette.primaryColor();
    const bg = palette.secondaryColor();
    const fgHex = rgbaToHex(fg);
    fillChipCanvas(paletteFgChip, fg);
    fillChipCanvas(paletteBgChip, bg);

    if (paletteActiveHex) {
      paletteActiveHex.textContent = fgHex;
    }
    if (paletteColorInput instanceof HTMLInputElement) {
      paletteColorInput.value = fgHex.toLowerCase();
    }
    if (paletteHexInput instanceof HTMLInputElement && document.activeElement !== paletteHexInput) {
      paletteHexInput.value = fgHex;
    }
    if (paletteRemoveBtn instanceof HTMLButtonElement) {
      paletteRemoveBtn.disabled = palette.palette.length <= 1;
    }
    if (paletteAddBtn instanceof HTMLButtonElement) {
      paletteAddBtn.disabled = palette.palette.length >= palette.maxPaletteSize;
    }
  }

  function refreshTimelineView() {
    renderTimeline();
    compositeActiveFrameToCanvas();
    updateViewportHud();
  }

  function refreshTimelinePlayhead() {
    syncTimelinePlayheadInPlace();
    compositeActiveFrameToCanvas();
    updateViewportHud();
  }

  function cancelPlaybackLoop() {
    if (playbackRafId !== null && typeof globalThis.cancelAnimationFrame === "function") {
      globalThis.cancelAnimationFrame(playbackRafId);
    }
    playbackRafId = null;
    lastPlaybackNow = null;
  }

  function togglePlayback() {
    if (state.drawing) {
      endPointerGesture(null);
    }
    if (timeline.state === "playing") {
      timeline.pause();
      cancelPlaybackLoop();
      syncTimelinePlayheadInPlace();
    } else {
      timeline.play();
      ensurePlaybackLoop();
      refreshTimelinePlayhead();
    }
  }

  let nextTagNum = 1;
  let editingTagName = null;
  let lastRenderedPlaying = null;
  let lastLinkSourceKey = "";

  function celHasPixels(layerId, frameIndex) {
    const cel = timeline.getCel(layerId, frameIndex);
    if (!cel || !cel.rgba) {
      return false;
    }
    const buf = cel.rgba;
    for (let i = 3; i < buf.length; i += 4) {
      if (buf[i] > 0) {
        return true;
      }
    }
    return false;
  }

  function syncLinkSourceSelect() {
    const frameCount = timeline.frames.length;
    const activeIdx = timeline.activeFrameIndex;
    const linked = timeline.isLinkedCel(state.activeLayerId, activeIdx);
    const key = `${frameCount}:${activeIdx}`;
    if (timelineLinkSourceSelect instanceof HTMLSelectElement) {
      if (key !== lastLinkSourceKey && timeline.state !== "playing" && document.activeElement !== timelineLinkSourceSelect) {
        const prevVal = timelineLinkSourceSelect.value;
        timelineLinkSourceSelect.replaceChildren();
        if (frameCount <= 1) {
          const emptyOpt = document.createElement("option");
          emptyOpt.value = "";
          emptyOpt.textContent = "—";
          timelineLinkSourceSelect.appendChild(emptyOpt);
          timelineLinkSourceSelect.value = "";
        } else {
          const validValues = new Set();
          for (let i = 0; i < frameCount; i += 1) {
            if (i === activeIdx) {
              continue;
            }
            const opt = document.createElement("option");
            opt.value = String(i);
            opt.textContent = `← F${i + 1}`;
            timelineLinkSourceSelect.appendChild(opt);
            validValues.add(String(i));
          }
          const defaultVal = String(activeIdx > 0 ? activeIdx - 1 : 1);
          timelineLinkSourceSelect.value = validValues.has(prevVal) ? prevVal : defaultVal;
        }
        lastLinkSourceKey = key;
      }
      timelineLinkSourceSelect.disabled = frameCount <= 1 || linked;
    }
    if (timelineLinkBtn) {
      timelineLinkBtn.textContent = linked ? "Unlink Cel" : "Link Cel";
      timelineLinkBtn.setAttribute("aria-pressed", String(linked));
      timelineLinkBtn.classList.toggle("pixel-btn-active", linked);
      if (timelineLinkBtn instanceof HTMLButtonElement) {
        const hasSource = frameCount > 1;
        timelineLinkBtn.disabled = !linked && !hasSource;
        timelineLinkBtn.title = !hasSource
          ? "Add another frame to link cels"
          : linked
            ? "Unlink cel into an independent copy"
            : "Link cel to selected source frame";
      }
    }
  }

  function syncTimelineControls() {
    const frameCount = timeline.frames.length;
    if (timelinePlayBtn) {
      const playing = timeline.state === "playing";
      if (playing !== lastRenderedPlaying) {
        const label = document.createElement("span");
        label.textContent = playing ? "Pause" : "Play";
        timelinePlayBtn.replaceChildren(
          createSvgIcon(playing ? "pause" : "play", 13, "pixel-transport-icon"),
          label
        );
        lastRenderedPlaying = playing;
      }
      timelinePlayBtn.setAttribute("aria-pressed", String(playing));
      timelinePlayBtn.classList.toggle("pixel-btn-active", playing);
    }
    if (timelinePrevBtn instanceof HTMLButtonElement) {
      timelinePrevBtn.disabled = frameCount <= 1;
    }
    if (timelineNextBtn instanceof HTMLButtonElement) {
      timelineNextBtn.disabled = frameCount <= 1;
    }
    if (timelineStopBtn instanceof HTMLButtonElement) {
      timelineStopBtn.disabled = timeline.state === "stopped" && timeline.sequencePos === 0;
    }
    if (timelineDelFrameBtn instanceof HTMLButtonElement) {
      timelineDelFrameBtn.disabled = frameCount <= 1;
    }
    if (timelineLoopBtn) {
      timelineLoopBtn.setAttribute("aria-pressed", String(timeline.looping));
      timelineLoopBtn.classList.toggle("pixel-btn-active", timeline.looping);
    }
    if (timelineDirSelect instanceof HTMLSelectElement) {
      timelineDirSelect.value = timeline.effectiveDirection();
    }
    const frame = timeline.frames[timeline.activeFrameIndex];
    if (frame) {
      if (timelineDurationInput instanceof HTMLInputElement && document.activeElement !== timelineDurationInput) {
        timelineDurationInput.value = String(frame.durationMs);
      }
      if (timelineFpsInput instanceof HTMLInputElement && document.activeElement !== timelineFpsInput) {
        timelineFpsInput.value = String(durationMsToFps(frame.durationMs));
      }
    }
    syncLinkSourceSelect();
    if (timelineEditTagBtn instanceof HTMLButtonElement) {
      timelineEditTagBtn.disabled = timeline.activeTag === null;
    }
    if (timelineDelTagBtn instanceof HTMLButtonElement) {
      timelineDelTagBtn.disabled = timeline.activeTag === null;
    }
    if (onionToggle) {
      onionToggle.setAttribute("aria-pressed", String(timeline.onionSkin.enabled));
      onionToggle.classList.toggle("pixel-btn-active", timeline.onionSkin.enabled);
    }
    if (onionSkinGroup) {
      onionSkinGroup.dataset.enabled = String(timeline.onionSkin.enabled);
    }
    if (onionPrevInput instanceof HTMLInputElement) {
      onionPrevInput.disabled = !timeline.onionSkin.enabled;
    }
    if (onionNextInput instanceof HTMLInputElement) {
      onionNextInput.disabled = !timeline.onionSkin.enabled;
    }
    if (onionOpacityInput instanceof HTMLInputElement) {
      onionOpacityInput.disabled = !timeline.onionSkin.enabled;
      if (document.activeElement !== onionOpacityInput) {
        onionOpacityInput.value = String(timeline.onionSkin.opacity);
      }
    }
    if (onionOpacityReadout) {
      onionOpacityReadout.textContent = `${timeline.onionSkin.opacity}%`;
    }
  }

  /** Update active-frame and playhead markers in place without rebuilding timeline DOM nodes. */
  function syncTimelinePlayheadInPlace() {
    syncTimelineControls();
    if (timelineTagSelect instanceof HTMLSelectElement) {
      timelineTagSelect.value = timeline.activeTag ?? "";
    }
    if (timelineTagBars) {
      for (const chip of timelineTagBars.querySelectorAll(".pixel-tag-chip")) {
        if (chip && chip.dataset && chip.dataset.tagName !== undefined) {
          chip.dataset.active = String(timeline.activeTag === chip.dataset.tagName);
        }
      }
    }
    if (timelineGrid) {
      const activeIdx = timeline.activeFrameIndex;
      for (const tick of timelineGrid.querySelectorAll(".pixel-ruler-cell")) {
        if (tick && tick.dataset && tick.dataset.frameIndex !== undefined) {
          tick.dataset.active = String(Number(tick.dataset.frameIndex) === activeIdx);
        }
      }
      for (const cell of timelineGrid.querySelectorAll(".pixel-cel-cell")) {
        if (cell && cell.dataset && cell.dataset.frameIndex !== undefined) {
          const fIdx = Number(cell.dataset.frameIndex);
          const lId = Number(cell.dataset.layerId);
          cell.dataset.playhead = String(fIdx === activeIdx);
          cell.dataset.active = String(lId === state.activeLayerId && fIdx === activeIdx);
        }
      }
    }
  }

  function openTagDialog(tagName = null) {
    const existing = tagName ? timeline.tags.find((t) => t.name === tagName) || null : null;
    editingTagName = existing ? existing.name : null;
    if (timelineTagDialogTitle) {
      timelineTagDialogTitle.textContent = existing ? `Edit Tag · ${existing.name}` : "New Animation Tag";
    }
    if (timelineTagNameInput instanceof HTMLInputElement) {
      if (!existing) {
        while (timeline.tags.some((t) => t.name === `tag_${nextTagNum}`)) {
          nextTagNum += 1;
        }
      }
      timelineTagNameInput.value = existing ? existing.name : `tag_${nextTagNum}`;
    }
    if (timelineTagFromInput instanceof HTMLInputElement) {
      timelineTagFromInput.max = String(timeline.frames.length);
      timelineTagFromInput.value = String(existing ? existing.from + 1 : timeline.activeFrameIndex + 1);
    }
    if (timelineTagToInput instanceof HTMLInputElement) {
      timelineTagToInput.max = String(timeline.frames.length);
      timelineTagToInput.value = String(existing ? existing.to + 1 : timeline.frames.length);
    }
    if (timelineTagDirSelect instanceof HTMLSelectElement) {
      timelineTagDirSelect.value = existing ? existing.direction : timeline.effectiveDirection();
    }
    if (timelineTagDeleteBtn) {
      timelineTagDeleteBtn.hidden = !existing;
    }
    if (timelineTagSaveBtn) {
      timelineTagSaveBtn.textContent = existing ? "Save Tag" : "Create Tag";
    }
    if (timelineTagStatus) {
      timelineTagStatus.textContent = `Valid range: 1..${timeline.frames.length}`;
      timelineTagStatus.dataset.tone = "neutral";
    }
    if (timelineTagDialog instanceof HTMLDialogElement && typeof timelineTagDialog.showModal === "function") {
      timelineTagDialog.showModal();
    }
  }

  function closeTagDialog() {
    editingTagName = null;
    if (timelineTagDialog instanceof HTMLDialogElement && timelineTagDialog.open) {
      timelineTagDialog.close();
    }
  }

  function renderTimeline() {
    syncTimelineControls();
    if (timelineTagSelect instanceof HTMLSelectElement) {
      timelineTagSelect.replaceChildren();
      const allOpt = document.createElement("option");
      allOpt.value = "";
      allOpt.textContent = "All Frames";
      timelineTagSelect.appendChild(allOpt);
      for (const tag of timeline.tags) {
        const opt = document.createElement("option");
        opt.value = tag.name;
        opt.textContent = `${tag.name} (${tag.from + 1}..${tag.to + 1} · ${tag.direction})`;
        timelineTagSelect.appendChild(opt);
      }
      timelineTagSelect.value = timeline.activeTag ?? "";
    }
    if (timelineTagBars) {
      timelineTagBars.replaceChildren();
      for (const tag of timeline.tags) {
        const item = document.createElement("div");
        item.className = "pixel-tag-item";

        const chip = document.createElement("button");
        chip.type = "button";
        chip.className = "pixel-tag-chip owo-mono";
        chip.dataset.tagName = tag.name;
        chip.dataset.active = String(timeline.activeTag === tag.name);
        chip.textContent = `${tag.name} [${tag.from + 1}-${tag.to + 1}]`;
        chip.addEventListener("click", () => {
          timeline.setActiveTag(timeline.activeTag === tag.name ? null : tag.name);
          refreshTimelineView();
        });

        const editBtn = document.createElement("button");
        editBtn.type = "button";
        editBtn.className = "pixel-tag-action-btn owo-mono";
        editBtn.dataset.action = "edit-tag";
        editBtn.textContent = "✎";
        editBtn.title = `Edit tag ${tag.name}`;
        editBtn.setAttribute("aria-label", `Edit tag ${tag.name}`);
        editBtn.addEventListener("click", () => openTagDialog(tag.name));

        const delBtn = document.createElement("button");
        delBtn.type = "button";
        delBtn.className = "pixel-tag-action-btn owo-mono";
        delBtn.dataset.action = "delete-tag";
        delBtn.textContent = "×";
        delBtn.title = `Delete tag ${tag.name}`;
        delBtn.setAttribute("aria-label", `Delete tag ${tag.name}`);
        delBtn.addEventListener("click", () => {
          if (timeline.deleteTag(tag.name)) {
            refreshTimelineView();
          }
        });

        item.append(chip, editBtn, delBtn);
        timelineTagBars.appendChild(item);
      }
    }
    if (timelineGrid) {
      timelineGrid.replaceChildren();

      // Frame ruler / playhead header row
      const ruler = document.createElement("div");
      ruler.className = "pixel-timeline-ruler";
      ruler.setAttribute("role", "row");
      const corner = document.createElement("span");
      corner.className = "pixel-timeline-row-label pixel-timeline-ruler-corner owo-mono";
      corner.textContent = "Layer / Frame";
      ruler.appendChild(corner);

      timeline.frames.forEach((frame, fIdx) => {
        const tick = document.createElement("button");
        tick.type = "button";
        tick.className = "pixel-ruler-cell owo-mono";
        tick.dataset.frameIndex = String(fIdx);
        tick.dataset.active = String(fIdx === timeline.activeFrameIndex);
        tick.textContent = String(fIdx + 1);
        tick.title = `Jump or drag-scrub to Frame ${fIdx + 1} (${frame.durationMs}ms)`;
        tick.addEventListener("click", (ev) => {
          if (ev && ev.detail !== 0) {
            return;
          }
          timeline.seekFrame(fIdx);
          refreshTimelinePlayhead();
        });
        ruler.appendChild(tick);
      });
      timelineGrid.appendChild(ruler);

      for (const layer of state.layers) {
        const row = document.createElement("div");
        row.className = "pixel-timeline-row";
        row.setAttribute("role", "row");

        const label = document.createElement("span");
        label.className = "pixel-timeline-row-label";
        label.textContent = layer.name;
        row.appendChild(label);

        timeline.frames.forEach((frame, fIdx) => {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "pixel-cel-cell owo-mono";
          btn.setAttribute("role", "gridcell");
          const isActive = layer.id === state.activeLayerId && fIdx === timeline.activeFrameIndex;
          const isLinked = timeline.isLinkedCel(layer.id, fIdx);
          const hasContent = celHasPixels(layer.id, fIdx);
          btn.dataset.frameIndex = String(fIdx);
          btn.dataset.layerId = String(layer.id);
          btn.dataset.active = String(isActive);
          btn.dataset.linked = String(isLinked);
          btn.dataset.hasContent = String(hasContent);
          btn.dataset.playhead = String(fIdx === timeline.activeFrameIndex);
          const dot = document.createElement("span");
          dot.className = "pixel-cel-dot";
          dot.setAttribute("aria-hidden", "true");
          const text = document.createElement("span");
          text.textContent = isLinked ? `F${fIdx + 1}∞` : `F${fIdx + 1}`;
          btn.append(dot, text);
          btn.title = `Frame ${fIdx + 1} (${frame.durationMs}ms)${hasContent ? " · Has pixels" : " · Empty"}${isLinked ? " · Linked cel" : ""}`;
          btn.addEventListener("click", (ev) => {
            if (ev && ev.detail !== 0) {
              return;
            }
            state.activeLayerId = layer.id;
            timeline.selectCell(layer.id, fIdx);
            renderLayers();
            refreshTimelinePlayhead();
          });
          row.appendChild(btn);
        });
        timelineGrid.appendChild(row);
      }
    }
  }

  // Deterministic integer-millisecond playback rAF loop (incremental DOM updates, zero rebuilds)
  let playbackRafId = null;
  let lastPlaybackNow = null;

  function stepPlaybackLoop(now) {
    if (timeline.state !== "playing") {
      playbackRafId = null;
      lastPlaybackNow = null;
      return;
    }
    const nowInt = Math.trunc(now);
    if (lastPlaybackNow === null) {
      lastPlaybackNow = nowInt;
    }
    const deltaMs = Math.max(0, nowInt - lastPlaybackNow);
    lastPlaybackNow = nowInt;
    const tick = timeline.advanceMs(deltaMs);
    if (tick.frameChanged || timeline.state !== "playing") {
      refreshTimelinePlayhead();
    }
    if (timeline.state === "playing" && typeof globalThis.requestAnimationFrame === "function") {
      playbackRafId = globalThis.requestAnimationFrame(stepPlaybackLoop);
    } else {
      playbackRafId = null;
      lastPlaybackNow = null;
    }
  }

  function ensurePlaybackLoop() {
    if (timeline.state === "playing" && playbackRafId === null && typeof globalThis.requestAnimationFrame === "function") {
      lastPlaybackNow = null;
      playbackRafId = globalThis.requestAnimationFrame(stepPlaybackLoop);
    }
  }

  // Live-watchable agent painting controller, takeover lock & atomic Cmd+Z batch undo
  let agentOverlayRafId = null;
  let agentCursorHideTimer = null;

  function setPillState(el, pillState) {
    if (!el) {
      return;
    }
    el.classList.remove("owo-pill--idle", "owo-pill--thinking", "owo-pill--working", "owo-pill--happy", "owo-pill--alert", "owo-pill--sleeping");
    el.classList.add(`owo-pill--${pillState}`);
  }

  function renderTakeoverUi() {
    const snap = liveAgent.takeover.snapshot();
    state.takeoverActive = snap.active;
    if (lockBadge) {
      lockBadge.textContent = snap.active ? "Takeover Lock" : "Lock: Ready";
      setPillState(lockBadge, snap.active ? "working" : "idle");
    }
    if (takeoverBanner) takeoverBanner.hidden = !snap.active;
    if (takeoverBannerText && snap.active) {
      takeoverBannerText.textContent = `Human Takeover Active (${snap.reason || "human"}) · Agent writes blocked`;
    }
    embeddedStudio?.syncTakeover(snap.active);
  }

  function renderAgentFeed() {
    if (agentFeedCount) {
      agentFeedCount.textContent = `${liveAgent.feed.length} ops`;
    }
    if (!agentFeedList) {
      return;
    }
    agentFeedList.replaceChildren();
    if (liveAgent.feed.length === 0) {
      const empty = document.createElement("li");
      empty.className = "pixel-feed-empty";
      empty.textContent = "No agent operations yet · Live MCP strokes appear here";
      agentFeedList.appendChild(empty);
      return;
    }
    const recent = liveAgent.feed.slice(-40).reverse();
    for (const item of recent) {
      const li = document.createElement("li");
      li.className = "pixel-feed-item";
      li.dataset.kind = item.kind;
      li.dataset.undone = String(Boolean(item.undone));

      const title = document.createElement("span");
      const batchTag = item.batchId !== null && item.batchId >= 0 ? ` #${item.batchId}` : "";
      title.textContent = `${item.actor}${batchTag} · ${item.label}`;

      const meta = document.createElement("span");
      meta.className = "pixel-feed-meta";
      const diffSpan = document.createElement("span");
      diffSpan.textContent = `${item.pixelDiffCount}px`;
      const tsSpan = document.createElement("span");
      tsSpan.textContent = `${item.timestampMs}ms`;
      meta.append(diffSpan, tsSpan);

      li.append(title, meta);
      agentFeedList.appendChild(li);
    }
  }

  function stepAgentOverlayAnimation() {
    agentOverlayRafId = null;
    ensureAgentOverlayAnimation();
  }

  function ensureAgentOverlayAnimation() {
    if (agentCursorHideTimer !== null) {
      clearTimeout(agentCursorHideTimer);
      agentCursorHideTimer = null;
    }
    const overlay = liveAgent.getOverlayState();
    renderer.setAgentOverlay(overlay);
    renderer.scheduleRender();
    if (
      overlay.hasActiveAnimations &&
      agentOverlayRafId === null &&
      typeof globalThis.requestAnimationFrame === "function"
    ) {
      agentOverlayRafId = globalThis.requestAnimationFrame(stepAgentOverlayAnimation);
    } else if (overlay.cursor && !overlay.hasActiveAnimations) {
      const remaining = Math.max(16, CURSOR_IDLE_HIDE_MS - (liveAgent.nowMs() - liveAgent.cursor.updatedAtMs) + 16);
      agentCursorHideTimer = setTimeout(() => {
        agentCursorHideTimer = null;
        ensureAgentOverlayAnimation();
      }, remaining);
    }
  }

  function reportRpcError(context, message) {
    const text = `${context}: ${message || "daemon error"}`;
    state.lastRpcError = { context, message: String(message || "daemon error") };
    if (rpcErrorText) {
      rpcErrorText.textContent = text;
    }
    if (rpcErrorBanner) {
      rpcErrorBanner.hidden = false;
    }
    const owo = typeof globalThis.OwOUI === "object" ? globalThis.OwOUI : null;
    if (owo && typeof owo.toast === "function") {
      owo.toast(text, "error");
    }
  }

  function clearRpcError() {
    state.lastRpcError = null;
    if (rpcErrorBanner) {
      rpcErrorBanner.hidden = true;
    }
  }

  rpcErrorDismissBtn?.addEventListener("click", clearRpcError);

  function setDirty(flag) {
    state.dirty = Boolean(flag);
    if (fileSaveBtn) {
      fileSaveBtn.dataset.dirty = String(state.dirty);
      fileSaveBtn.textContent = state.dirty ? "Save*" : "Save";
    }
  }

  function updateConnectionBadge(streamStatus = null) {
    if (!streamBadge) {
      return;
    }
    if (state.connectionMode === "connected" && state.docId) {
      const degraded = Boolean(streamStatus && streamStatus !== "live");
      streamBadge.textContent = degraded ? `Daemon (${streamStatus}): ${state.docId}` : `Daemon: ${state.docId}`;
      setPillState(streamBadge, degraded ? "alert" : "happy");
    } else if (state.connectionMode === "error") {
      streamBadge.textContent = "Daemon: Error";
      setPillState(streamBadge, "alert");
    } else if (state.connectionMode === "connecting") {
      streamBadge.textContent = "Daemon: Connecting…";
      setPillState(streamBadge, "working");
    } else {
      streamBadge.textContent = "Standalone";
      setPillState(streamBadge, "idle");
    }
  }

  function setActiveDocId(docId) {
    const normalized = typeof docId === "string" && docId.trim() ? docId.trim() : null;
    state.docId = normalized;
    palette.docId = normalized || "";
    procgen.docId = normalized || "";
    exporter.docId = normalized || "";
    liveAgent.docId = normalized;
    updateConnectionBadge();
  }

  function resolveDaemonCaller() {
    const owo = typeof globalThis.OwOUI === "object" ? globalThis.OwOUI : null;
    if (owo && typeof owo.transport === "function" && owo.transport() !== "offline" && typeof owo.call === "function") {
      return (endpoint, body) => owo.call(endpoint, body);
    }
    return null;
  }

  async function callDaemonRpc(method, params) {
    const caller = resolveDaemonCaller();
    if (!caller) {
      return { ok: true, mode: "standalone" };
    }
    try {
      const response = await caller("/api/pixel/rpc", { method, params });
      if (response && response.ok === false) {
        const msg =
          typeof response.error === "string"
            ? response.error
            : response.error?.message || `daemon rejected ${method}`;
        reportRpcError(method, msg);
        return { ok: false, mode: "daemon_error", error: msg, response };
      }
      return { ok: true, mode: "daemon", response, output: response?.output || response?.result || response };
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      reportRpcError(method, msg);
      return { ok: false, mode: "daemon_error", error: msg };
    }
  }

  async function syncHumanEditsToDaemon(deltas, layerId, frameId, label = "human_stroke") {
    if (state.connectionMode !== "connected" || !state.docId || !(deltas instanceof Map) || deltas.size === 0) {
      return { ok: true, mode: "standalone" };
    }
    const w = renderer.canvasWidth;
    const edits = [];
    for (const [off, pair] of deltas) {
      const pxIndex = off >> 2;
      const x = pxIndex % w;
      const y = (pxIndex - x) / w;
      edits.push({ x, y, rgba: [pair[4], pair[5], pair[6], pair[7]] });
    }
    const MAX_CHUNK = 4096;
    let lastRes = { ok: true, mode: "daemon" };
    for (let i = 0; i < edits.length; i += MAX_CHUNK) {
      const chunk = edits.slice(i, i + MAX_CHUNK);
      lastRes = await callDaemonRpc("pixel.paint_batch", {
        doc_id: state.docId,
        actor: "human",
        label,
        layer_id: layerId,
        frame_id: frameId,
        edits: chunk,
      });
      if (!lastRes.ok) {
        return lastRes;
      }
    }
    return lastRes;
  }

  function captureDocumentSnapshot() {
    const cels = [];
    for (const layer of state.layers) {
      for (let fIdx = 0; fIdx < timeline.frames.length; fIdx += 1) {
        const cel = timeline.getCel(layer.id, fIdx);
        if (cel && cel.rgba) {
          cels.push({
            layerId: layer.id,
            frameIndex: fIdx,
            rgba: new Uint8ClampedArray(cel.rgba),
          });
        }
      }
    }
    return {
      width: renderer.canvasWidth,
      height: renderer.canvasHeight,
      palette: palette.palette.map((c) => c.slice()),
      layers: state.layers.map((l) => ({ ...l })),
      activeLayerId: state.activeLayerId,
      nextLayerId: state.nextLayerId,
      frames: timeline.frames.map((f) => ({ id: f.id, durationMs: f.durationMs })),
      activeFrameIndex: timeline.activeFrameIndex,
      tags: timeline.tags.map((t) => ({ ...t })),
      activeTag: timeline.activeTag,
      cels,
    };
  }

  function restoreDocumentSnapshot(snap) {
    if (!snap || !Number.isInteger(snap.width) || !Number.isInteger(snap.height)) {
      return false;
    }
    const dimCheck = validateCanvasDimensions(snap.width, snap.height, {
      maxWidth: MAX_CANVAS_DIM,
      maxHeight: MAX_CANVAS_DIM,
    });
    if (!dimCheck.ok) {
      return false;
    }
    if (snap.width > state.maxCanvasWidth || snap.height > state.maxCanvasHeight) {
      setCanvasDimensionLimits(
        Math.max(state.maxCanvasWidth, snap.width),
        Math.max(state.maxCanvasHeight, snap.height)
      );
    }
    if (snap.width !== renderer.canvasWidth || snap.height !== renderer.canvasHeight) {
      const limits = { maxWidth: state.maxCanvasWidth, maxHeight: state.maxCanvasHeight };
      const tlRes = timeline.resizeCanvas(snap.width, snap.height, { ...limits, preservePixels: false });
      const renRes = renderer.resizeCanvas(snap.width, snap.height, { ...limits, preservePixels: false, fit: true });
      if (!tlRes.ok || !renRes.ok) {
        return false;
      }
      selection.resize(snap.width, snap.height);
      renderer.setSelectionMask(selection);
      procgen.setDimensions(snap.width, snap.height, limits);
      exporter.setDimensions(snap.width, snap.height, limits);
    }
    if (Array.isArray(snap.palette) && snap.palette.length > 0) {
      palette.replacePalette(snap.palette);
    }
    state.layers = snap.layers.map((l) => ({ ...l }));
    state.nextLayerId = Number.isInteger(snap.nextLayerId)
      ? snap.nextLayerId
      : Math.max(1, ...state.layers.map((l) => l.id)) + 1;
    state.activeLayerId = snap.activeLayerId ?? state.layers[0]?.id ?? 1;

    // Rebuild timeline layers/frames cleanly to match snapshot
    timeline.layerIds = state.layers.map((l) => l.id);
    timeline.activeLayerId = state.activeLayerId;
    timeline.frames = [];
    timeline._cels.clear();
    timeline._celRefs.clear();
    timeline._nextFrameId = 1;
    timeline._nextCelId = 1;
    for (const f of snap.frames) {
      const created = timeline.addFrame(f.durationMs ?? 100);
      if (Number.isInteger(f.id)) {
        // Keep stable frame IDs when restoring snapshots
        for (const lid of timeline.layerIds) {
          const cid = timeline._celRefs.get(`${lid}:${created.id}`);
          if (cid !== undefined) {
            timeline._celRefs.delete(`${lid}:${created.id}`);
            timeline._celRefs.set(`${lid}:${f.id}`, cid);
          }
        }
        created.id = f.id;
        timeline._nextFrameId = Math.max(timeline._nextFrameId, f.id + 1);
      }
    }
    if (timeline.frames.length === 0) {
      timeline.addFrame(100);
    }
    timeline.tags = Array.isArray(snap.tags) ? snap.tags.map((t) => ({ ...t })) : [];
    timeline.activeTag = snap.activeTag ?? null;
    timeline.seekFrame(Math.max(0, Math.min(timeline.frames.length - 1, snap.activeFrameIndex ?? 0)));

    if (Array.isArray(snap.cels)) {
      for (const c of snap.cels) {
        const cel = timeline.getCel(c.layerId, c.frameIndex);
        if (cel && c.rgba && cel.rgba.length === c.rgba.length) {
          cel.rgba.set(c.rgba);
        }
      }
    }

    if (procgenStatus) {
      procgenStatus.textContent = `${snap.width}×${snap.height} · ${procgen.state.clutBits}-bit`;
    }
    renderLayers();
    renderTimeline();
    compositeActiveFrameToCanvas();
    updateViewportHud();
    return true;
  }

  function syncHistoryButtons() {
    const canUndo = history.canUndo();
    const canRedo = history.canRedo();
    if (undoBtn instanceof HTMLButtonElement) undoBtn.disabled = !canUndo;
    if (redoBtn instanceof HTMLButtonElement) redoBtn.disabled = !canRedo;
    embeddedStudio?.syncHistory(canUndo, canRedo);
  }

  const history = new UnifiedHistoryStack({
    onChange: syncHistoryButtons,
  });

  function beginHumanPixelOp(label = "human_stroke") {
    const activeFrame = timeline.frames[timeline.activeFrameIndex];
    state.activeHumanDelta = {
      layerId: state.activeLayerId,
      frameIndex: timeline.activeFrameIndex,
      frameId: activeFrame ? activeFrame.id : 1,
      label,
      dirtyRect: null,
      deltas: new Map(),
    };
  }

  let daemonRpcQueue = Promise.resolve();

  function enqueueDaemonRpc(task) {
    const next = daemonRpcQueue.then(task, task);
    daemonRpcQueue = next.catch((err) => { reportRpcError("daemon_rpc_queue", err instanceof Error ? err.message : String(err)); updateConnectionBadge("error"); });
    return next;
  }

  function commitHumanPixelOp({ syncDaemon = true } = {}) {
    const pending = state.activeHumanDelta;
    state.activeHumanDelta = null;
    if (!pending || pending.deltas.size === 0) {
      return null;
    }
    const daemonBatchCount = syncDaemon ? Math.max(1, Math.ceil(pending.deltas.size / 4096)) : 1;
    const entry = history.pushCelDelta({
      actor: "human",
      batchId: null,
      label: pending.label,
      layerId: pending.layerId,
      frameIndex: pending.frameIndex,
      frameId: pending.frameId,
      canvasWidth: renderer.canvasWidth,
      canvasHeight: renderer.canvasHeight,
      dirtyRect: pending.dirtyRect,
      daemonBatchCount,
      deltas: pending.deltas,
    });
    setDirty(true);
    if (syncDaemon) {
      enqueueDaemonRpc(() =>
        syncHumanEditsToDaemon(pending.deltas, pending.layerId, pending.frameId, pending.label)
      );
    }
    return entry;
  }

  async function applyHistoryStep(direction) {
    const isRedo = direction === "redo";
    const entry = isRedo ? history.popRedo() : history.popUndo();
    if (!entry) {
      return { ok: false, error: isRedo ? "nothing_to_redo" : "nothing_to_undo" };
    }
    if (entry.kind === "cel_delta") {
      const cel = timeline.getCel(entry.layerId, entry.frameIndex);
      if (cel) {
        applyCelDelta(cel.rgba, entry.deltas, direction);
      }
      if (typeof entry.actor === "string" && entry.actor.startsWith("agent:")) {
        liveAgent.markFeedBatchUndone(entry.batchId, entry.actor, !isRedo);
        for (let i = liveAgent.undoStack.length - 1; i >= 0; i -= 1) {
          const item = liveAgent.undoStack[i];
          if (item.undone === isRedo && item.batchId === entry.batchId && item.actor === entry.actor) {
            item.undone = !isRedo;
            break;
          }
        }
      }
      state.revision += 1;
      compositeActiveFrameToCanvas();
      updateViewportHud();
      setDirty(true);
    } else if (entry.kind === "doc_state") {
      restoreDocumentSnapshot(isRedo ? entry.afterState : entry.beforeState);
      state.revision += 1;
      updateViewportHud();
      setDirty(true);
    } else {
      return { ok: false, error: "unsupported_history_entry" };
    }

    if (state.connectionMode === "connected" && state.docId) {
      const rpcMethod = isRedo ? "pixel.redo" : "pixel.undo";
      const steps =
        entry.kind === "cel_delta" && Number.isInteger(entry.daemonBatchCount) && entry.daemonBatchCount > 1
          ? entry.daemonBatchCount
          : 1;
      const rpc = await enqueueDaemonRpc(async () => {
        let last = { ok: true, mode: "daemon" };
        for (let i = 0; i < steps; i += 1) {
          const params = {
            doc_id: state.docId,
            actor: "human",
            ...(!isRedo && steps === 1 && Number.isInteger(entry.batchId) && entry.batchId >= 0
              ? { batch_id: entry.batchId }
              : {}),
          };
          last = await callDaemonRpc(rpcMethod, params);
          if (!last.ok) {
            return last;
          }
        }
        return last;
      });
      if (!rpc.ok) {
        return { ok: false, localApplied: true, mode: "daemon_error", error: rpc.error, entry };
      }
      return { ok: true, mode: "daemon", entry, response: rpc.response };
    }
    return { ok: true, mode: "local", entry };
  }

  const undoUnified = () => applyHistoryStep("undo");
  const redoUnified = () => applyHistoryStep("redo");

  const liveAgent = new LiveAgentController({
    docId: state.docId,
    renderer,
    onApplyPatch: (dirtyRect, rgba, meta) => {
      const targetLayerId =
        Number.isInteger(meta.layerId) && state.layers.some((l) => l.id === meta.layerId)
          ? meta.layerId
          : state.activeLayerId;
      let targetFrameIndex = timeline.activeFrameIndex;
      if (Number.isInteger(meta.frameId)) {
        const foundIdx = timeline.frames.findIndex((f) => f.id === meta.frameId);
        if (foundIdx >= 0) {
          targetFrameIndex = foundIdx;
        }
      }
      const cel = timeline.getCel(targetLayerId, targetFrameIndex);
      const cw = renderer.canvasWidth;
      const ch = renderer.canvasHeight;
      const deltas = new Map();
      let patched = 0;
      if (cel && cel.rgba) {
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
            const br = cel.rgba[dstOff];
            const bg = cel.rgba[dstOff + 1];
            const bb = cel.rgba[dstOff + 2];
            const ba = cel.rgba[dstOff + 3];
            if (br !== ar || bg !== ag || bb !== ab || ba !== aa) {
              deltas.set(dstOff, [br, bg, bb, ba, ar, ag, ab, aa]);
              cel.rgba[dstOff] = ar;
              cel.rgba[dstOff + 1] = ag;
              cel.rgba[dstOff + 2] = ab;
              cel.rgba[dstOff + 3] = aa;
            }
            patched += 1;
          }
        }
        if (deltas.size > 0) {
          const frameObj = timeline.frames[targetFrameIndex];
          history.pushCelDelta(
            {
              actor: meta.actor,
              batchId: meta.batchId,
              label: meta.label,
              layerId: targetLayerId,
              frameIndex: targetFrameIndex,
              frameId: frameObj ? frameObj.id : 1,
              canvasWidth: cw,
              canvasHeight: ch,
              dirtyRect,
              deltas,
            },
            true
          );
          setDirty(true);
        }
        compositeActiveFrameToCanvas();
      } else {
        patched = renderer.applyPatch(dirtyRect, rgba);
      }
      return { deltas, patched, layerId: targetLayerId, frameIndex: targetFrameIndex };
    },
    onApplyUndoDelta: (target) => {
      const extracted = history.extractAgentBatchUndo(target.batchId);
      if (
        extracted &&
        (extracted.entry.canvasWidth !== renderer.canvasWidth ||
          extracted.entry.canvasHeight !== renderer.canvasHeight)
      ) {
        return;
      }
      const layerId = extracted ? extracted.entry.layerId : target.layerId ?? state.activeLayerId;
      const frameIndex = extracted ? extracted.entry.frameIndex : target.frameIndex ?? timeline.activeFrameIndex;
      const deltasToApply = extracted ? extracted.safeDeltas : target.deltas;
      const cel = timeline.getCel(layerId, frameIndex);
      if (cel && deltasToApply instanceof Map) {
        applyCelDelta(cel.rgba, deltasToApply, "undo");
        compositeActiveFrameToCanvas();
      }
      state.revision += 1;
      updateViewportHud();
      setDirty(true);
    },
    onResolvePaletteColor: (idx) => palette.palette[idx] || [0, 0, 0, 0],
    onRpcError: (method, msg) => reportRpcError(method, msg),
    onChange: () => {
      renderTakeoverUi();
      renderAgentFeed();
      ensureAgentOverlayAnimation();
    },
  });

  // DirtyRect stream subscription to owo-pixeld
  const stream = new DirtyRectStreamClient({
    onDirtyRect: (ev) => {
      state.revision = Math.max(state.revision, ev.revision);
      const res = liveAgent.handlePixelEvent(ev);
      if (res && res.hydrationPromise) {
        res.hydrationPromise.then(() => updateViewportHud());
      }
      updateViewportHud();
      if (
        (ev.label === "palette_set" && ev.actor !== "human") ||
        (typeof ev.label === "string" && ev.label.startsWith("noise:")) ||
        ev.kind === "undone" ||
        ev.kind === "redone"
      ) {
        palette.syncFromDaemon().catch((err) => reportRpcError("pixel.palette_get", err?.message || err));
      }
    },
    onDocChanged: (ev) => {
      state.revision = Math.max(state.revision, ev.revision);
      if (typeof ev.doc_id === "string" && ev.doc_id && !state.docId) {
        setActiveDocId(ev.doc_id);
      }
      updateViewportHud();
      palette.syncFromDaemon().catch((err) => reportRpcError("pixel.palette_get", err?.message || err));
    },
    onLockChanged: (ev) => {
      liveAgent.syncLockFromDaemon(ev);
    },
    onStatus: (status) => {
      if (status === "standalone") { state.connectionMode = "standalone"; }
      else if (status === "error" || status === "unauthorized" || status === "rejected") { state.connectionMode = "error"; }
      updateConnectionBadge(status);
    },
    onError: (err) => reportRpcError(`stream.${err.kind || "error"}`, err.message),
    // shortcut: stream onResync refreshes palette only; upgrade when full frame+lock resync endpoint lands.
    onResync: () => { if (state.connectionMode === "connected") palette.syncFromDaemon().catch((err) => reportRpcError("pixel.palette_get", err?.message || err)); },
  });

  const procgen = new ProcgenPanelController({
    docId: state.docId || "",
    width: renderer.canvasWidth,
    height: renderer.canvasHeight,
    onPreview: (dirtyRect, rgba) => {
      renderer.applyPatch(dirtyRect, rgba);
      renderer.scheduleRender();
    },
  });

  const exporter = new ExportDialogController({
    docId: state.docId || "",
    width: renderer.canvasWidth,
    height: renderer.canvasHeight,
    localExporter: (params) =>
      exportStandaloneBrowser(params, {
        getFrames: (reqParams) => {
          let indices = timeline.frames.map((_, i) => i);
          if (typeof reqParams.tag === "string" && reqParams.tag) {
            const found = timeline.tags.find((t) => t.name === reqParams.tag);
            if (!found) {
              return { ok: false, error: `animation tag '${reqParams.tag}' not found` };
            }
            indices = buildRangeSequence(found.from, found.to, found.direction);
          }
          const frames = indices.map((fIdx) => ({
            rgba: timeline.compositeFrame(fIdx, state.layers),
            durationMs: timeline.frames[fIdx]?.durationMs || 100,
          }));
          return {
            width: renderer.canvasWidth,
            height: renderer.canvasHeight,
            frames,
          };
        },
      }),
  });

  function setCanvasDimensionLimits(maxWidth, maxHeight) {
    const limits = normalizeCanvasLimits({ maxWidth, maxHeight });
    state.maxCanvasWidth = limits.maxWidth;
    state.maxCanvasHeight = limits.maxHeight;
    renderer.setCanvasDimensionLimits(limits.maxWidth, limits.maxHeight);
    timeline.setDimensionLimits(limits.maxWidth, limits.maxHeight);
    procgen.setDimensionLimits(limits.maxWidth, limits.maxHeight);
    exporter.setDimensionLimits(limits.maxWidth, limits.maxHeight);
    syncCanvasSizeDialogInputs();
    return limits;
  }

  function resizeDocument(width, height, options = {}) {
    const opts = options && typeof options === "object" ? options : {};
    const limits = {
      maxWidth: opts.maxWidth ?? state.maxCanvasWidth,
      maxHeight: opts.maxHeight ?? state.maxCanvasHeight,
    };
    const check = validateCanvasDimensions(width, height, limits);
    if (!check.ok) {
      return check;
    }
    const mode = opts.mode === "new" ? "new" : "resize";
    const preservePixels = mode !== "new";
    if (state.drawing) {
      endPointerGesture(null);
    }

    let beforeState = null;
    if (mode === "new") {
      timeline.stop();
      cancelPlaybackLoop();
      state.layers = [
        { id: 1, name: "Layer 1", visible: true, locked: false, opacity: 255, blendMode: "normal" },
      ];
      state.nextLayerId = 2;
      state.activeLayerId = 1;
      state.renamingLayerId = null;
      state.lastSavePath = "project.opix";
      timeline.resetDocument(check.width, check.height, { ...limits, layerIds: [1] });
      history.clear();
    } else {
      beforeState = captureDocumentSnapshot();
      timeline.resizeCanvas(check.width, check.height, { ...limits, preservePixels });
    }

    renderer.resizeCanvas(check.width, check.height, { ...limits, preservePixels: false, fit: true });
    selection.resize(check.width, check.height);
    if (mode === "new") {
      selection.clear();
    }
    renderer.setSelectionMask(selection);
    renderer.setSelectionPreview(null);
    renderer.clearToolPreview();
    procgen.setDimensions(check.width, check.height, limits);
    exporter.setDimensions(check.width, check.height, limits);
    liveAgent.clearUndoHistory();

    state.revision += 1;
    if (procgenStatus) {
      procgenStatus.textContent = `${check.width}×${check.height} · ${procgen.state.clutBits}-bit`;
    }
    if (mode === "new") {
      renderLayers();
      renderTimeline();
    }
    compositeActiveFrameToCanvas();
    updateViewportHud();

    if (mode === "new") {
      setDirty(false);
    } else {
      const afterState = captureDocumentSnapshot();
      if (!opts.skipHistory) {
        history.pushDocState({
          actor: "human",
          label: "resize_canvas",
          beforeState,
          afterState,
        });
      }
      setDirty(true);
    }

    if (state.connectionMode === "connected") {
      if (mode === "new") {
        enqueueDaemonRpc(async () => {
          const created = await callDaemonRpc("pixel.doc_create", {
            width: check.width,
            height: check.height,
            color_mode: "rgba32",
            actor: "human",
          });
          if (created.ok && created.output?.doc_id) {
            setActiveDocId(created.output.doc_id);
          }
          return created;
        });
      } else if (state.docId) {
        enqueueDaemonRpc(() =>
          callDaemonRpc("pixel.doc_resize", {
            doc_id: state.docId,
            width: check.width,
            height: check.height,
            preserve_pixels: preservePixels,
            actor: "human",
          })
        );
      }
    }
    return { ok: true, width: check.width, height: check.height, mode };
  }

  async function saveProject(path = null) {
    const targetPath = (typeof path === "string" && path.trim()) || state.lastSavePath || "project.opix";
    if (state.connectionMode === "connected" && state.docId) {
      const res = await enqueueDaemonRpc(() =>
        callDaemonRpc("pixel.doc_save", {
          doc_id: state.docId,
          actor: "human",
          path: targetPath,
        })
      );
      if (res.ok) {
        state.lastSavePath = targetPath;
        setDirty(false);
        return { ok: true, mode: "daemon", path: res.output?.path || targetPath, output: res.output };
      }
      return res;
    }
    // Standalone browser .opix download
    const bytes = encodeStandaloneOpix(captureDocumentSnapshot());
    const filename = targetPath.endsWith(".opix") ? targetPath.split("/").pop() : `${targetPath.split("/").pop()}.opix`;
    if (typeof Blob === "function" && typeof URL !== "undefined" && typeof URL.createObjectURL === "function") {
      const blob = new Blob([bytes], { type: "application/octet-stream" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = filename || "project.opix";
      document.body?.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    }
    state.lastSavePath = filename || "project.opix";
    setDirty(false);
    return { ok: true, mode: "browser_download", filename: state.lastSavePath, bytes: bytes.length };
  }

  async function openProjectFromBytes(rawBytes) {
    const decoded = decodeStandaloneOpix(rawBytes);
    if (!decoded.ok) {
      reportRpcError("open .opix", decoded.error);
      return decoded;
    }
    if (!restoreDocumentSnapshot(decoded.doc)) {
      const err = `invalid .opix canvas dimensions (${decoded.doc.width}×${decoded.doc.height})`;
      reportRpcError("open .opix", err);
      return { ok: false, error: err };
    }
    history.clear();
    liveAgent.clearUndoHistory();
    state.revision += 1;
    setDirty(false);
    updateViewportHud();
    return { ok: true, mode: "standalone", width: decoded.doc.width, height: decoded.doc.height };
  }

  async function openProjectFromPath(path) {
    if (state.connectionMode !== "connected") {
      return { ok: false, error: "daemon not connected; use browser file picker in standalone mode" };
    }
    const res = await callDaemonRpc("pixel.doc_open", { actor: "human", path });
    if (!res.ok || !res.output) {
      return res;
    }
    const out = res.output;
    setActiveDocId(out.doc_id);
    const w = out.width;
    const h = out.height;
    const layers =
      Array.isArray(out.layers) && out.layers.length > 0
        ? out.layers.map((l) => ({
            id: l.id,
            name: l.name,
            visible: Boolean(l.visible),
            locked: Boolean(l.locked),
            opacity: l.opacity ?? 255,
            blendMode: l.blend_mode || "normal",
          }))
        : [{ id: 1, name: "Layer 1", visible: true, locked: false, opacity: 255, blendMode: "normal" }];
    const frames =
      Array.isArray(out.frames) && out.frames.length > 0
        ? out.frames.map((f) => ({ id: f.id, durationMs: f.duration_ms ?? 100 }))
        : [{ id: 1, durationMs: 100 }];

    // Hydrate cel pixels from daemon via shared chunked pixel.read_region helper
    const caller = resolveDaemonCaller();
    const cels = [];
    for (const layer of layers) {
      for (let fIdx = 0; fIdx < frames.length; fIdx += 1) {
        try {
          const fetched = await fetchRegionRgba(caller, {
            docId: out.doc_id,
            layerId: layer.id,
            frameId: frames[fIdx].id,
            rect: { x: 0, y: 0, w, h },
            resolvePaletteColor: (idx) => (Array.isArray(out.palette) && out.palette[idx]) || [0, 0, 0, 0],
          });
          if (!fetched.ok) {
            return { ok: false, error: fetched.error || "failed to hydrate opened document pixels" };
          }
          cels.push({ layerId: layer.id, frameIndex: fIdx, rgba: fetched.rgba });
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          reportRpcError("pixel.read_region", msg);
          return { ok: false, error: msg };
        }
      }
    }

    if (
      !restoreDocumentSnapshot({
        width: w,
        height: h,
        palette: Array.isArray(out.palette) ? out.palette : palette.palette,
        layers,
        activeLayerId: layers[0].id,
        nextLayerId: Math.max(...layers.map((l) => l.id)) + 1,
        frames,
        activeFrameIndex: 0,
        tags: Array.isArray(out.tags) ? out.tags : [],
        activeTag: null,
        cels,
      })
    ) {
      const err = `failed to restore opened document dimensions (${w}×${h})`;
      reportRpcError("pixel.doc_open", err);
      return { ok: false, error: err };
    }
    history.clear();
    liveAgent.clearUndoHistory();
    state.lastSavePath = path;
    setDirty(false);
    return { ok: true, mode: "daemon", docId: out.doc_id, width: w, height: h };
  }

  async function bootstrapDaemonSession() {
    const caller = resolveDaemonCaller();
    if (!caller) {
      state.connectionMode = "standalone";
      setActiveDocId(null);
      return { ok: true, mode: "standalone" };
    }
    state.connectionMode = "connecting";
    updateConnectionBadge();
    const res = await callDaemonRpc("pixel.doc_create", {
      width: renderer.canvasWidth,
      height: renderer.canvasHeight,
      color_mode: "rgba32",
      actor: "human",
    });
    if (!res.ok || !res.output?.doc_id) {
      state.connectionMode = "error";
      updateConnectionBadge();
      return { ok: false, mode: "daemon_error", error: res.error || "failed to create daemon document" };
    }
    state.connectionMode = "connected";
    setActiveDocId(res.output.doc_id);
    if (Number.isFinite(res.output.max_width) || Number.isFinite(res.output.max_height)) {
      setCanvasDimensionLimits(res.output.max_width, res.output.max_height);
    }
    clearRpcError();
    stream.connect();
    palette.syncFromDaemon().catch((err) => reportRpcError("pixel.palette_get", err?.message || err));
    return { ok: true, mode: "daemon", docId: res.output.doc_id };
  }

  let lastProcgenClutKey = null;

  function runProcgenPreview() {
    const preset = procgenBiomeSelect instanceof HTMLSelectElement ? procgenBiomeSelect.value : "rock";
    const seed = normalizeSeed(procgenSeedInput instanceof HTMLInputElement ? procgenSeedInput.value : 1337);
    const clutBits = procgenClutSelect instanceof HTMLSelectElement && procgenClutSelect.value === "8" ? 8 : 4;
    const dither = procgenDitherSelect instanceof HTMLSelectElement ? procgenDitherSelect.value : "bayer4x4";
    const res = procgen.preview({ preset, seed, clutBits, dither });
    if (res.ok && res.clut) {
      const clutKey = `${res.params.preset}:${res.params.clut_bits}`;
      if (clutKey !== lastProcgenClutKey) {
        lastProcgenClutKey = clutKey;
        palette.replacePalette(res.clut);
      }
    }
    if (res.ok && procgenStatus) {
      procgenStatus.textContent = `.${res.params.preset} #${res.params.seed} · ${res.params.clut_bits}b`;
    }
    return res;
  }

  // Theme switcher across all 9 OwO themes (including external OwOUI.applyTheme events)
  function syncColorSchemeMeta(themeId) {
    const scheme = themeId === "slate_light" || themeId === "monochrome_light" ? "light" : "dark";
    const meta = document.querySelector('meta[name="color-scheme"]');
    if (meta) {
      meta.setAttribute("content", scheme);
    }
  }

  if (themeSelect instanceof HTMLSelectElement) {
    themeSelect.addEventListener("change", () => {
      const owo = globalThis.OwOUI;
      if (owo && typeof owo.applyTheme === "function") {
        owo.applyTheme(themeSelect.value);
      } else {
        document.documentElement.dataset.owoTheme = themeSelect.value;
        syncColorSchemeMeta(themeSelect.value);
        renderer.refreshThemePalette();
        renderer.scheduleRender();
      }
    });
  }
  document.documentElement?.addEventListener?.("owo:theme-change", (ev) => {
    const nextTheme = ev?.detail?.preset || ev?.detail?.theme || document.documentElement?.dataset?.owoTheme;
    if (themeSelect instanceof HTMLSelectElement && typeof nextTheme === "string" && nextTheme) {
      themeSelect.value = nextTheme;
    }
    if (typeof nextTheme === "string" && nextTheme) {
      syncColorSchemeMeta(nextTheme);
    }
    renderer.refreshThemePalette();
    renderer.scheduleRender();
  });

  function zoomAtViewportCenter(delta) {
    renderer.setZoom(
      stepZoom(renderer.zoom, delta),
      Math.floor(renderer.viewportWidth / 2),
      Math.floor(renderer.viewportHeight / 2)
    );
    updateViewportHud();
    renderer.scheduleRender();
  }

  document.getElementById("zoom-in-btn")?.addEventListener("click", () => {
    zoomAtViewportCenter(1);
  });
  document.getElementById("zoom-out-btn")?.addEventListener("click", () => {
    zoomAtViewportCenter(-1);
  });
  document.getElementById("zoom-fit-btn")?.addEventListener("click", () => {
    renderer.centerCanvas();
    updateViewportHud();
    renderer.scheduleRender();
  });
  tileToggle?.addEventListener("click", () => {
    renderer.setTileWrap(!renderer.tileWrap);
    updateViewportHud();
    renderer.scheduleRender();
  });
  document.getElementById("layer-add-btn")?.addEventListener("click", () => {
    addLayer();
  });
  layerDelBtn?.addEventListener("click", () => {
    deleteLayer(state.activeLayerId);
  });
  layerUpBtn?.addEventListener("click", () => {
    moveLayer(state.activeLayerId, -1);
  });
  layerDownBtn?.addEventListener("click", () => {
    moveLayer(state.activeLayerId, 1);
  });
  if (layerBlendSelect instanceof HTMLSelectElement) {
    layerBlendSelect.addEventListener("change", () => {
      setLayerBlendMode(state.activeLayerId, layerBlendSelect.value);
    });
  }
  if (layerOpacityInput instanceof HTMLInputElement) {
    layerOpacityInput.addEventListener("input", () => {
      setLayerOpacity(state.activeLayerId, layerOpacityInput.value);
    });
  }

  // Palette dock custom color picker, FG/BG swap, and swatch CRUD listeners
  paletteSwapBtn?.addEventListener("click", () => {
    palette.swapColors();
  });
  if (paletteColorInput instanceof HTMLInputElement) {
    paletteColorInput.addEventListener("input", () => {
      if (paletteHexInput instanceof HTMLInputElement) {
        paletteHexInput.value = paletteColorInput.value.toUpperCase();
      }
    });
  }
  if (paletteHexInput instanceof HTMLInputElement) {
    paletteHexInput.addEventListener("input", () => {
      const parsed = parseHexColor(paletteHexInput.value);
      if (parsed && paletteColorInput instanceof HTMLInputElement) {
        paletteColorInput.value = rgbaToHex(parsed).toLowerCase();
      }
    });
    paletteHexInput.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        palette.editSwatch(palette.activeColorIndex, paletteHexInput.value);
      }
    });
  }
  paletteAddBtn?.addEventListener("click", () => {
    const raw = paletteHexInput instanceof HTMLInputElement ? paletteHexInput.value : paletteColorInput?.value;
    palette.addSwatch(raw);
  });
  paletteEditBtn?.addEventListener("click", () => {
    const raw = paletteHexInput instanceof HTMLInputElement ? paletteHexInput.value : paletteColorInput?.value;
    palette.editSwatch(palette.activeColorIndex, raw);
  });
  paletteRemoveBtn?.addEventListener("click", () => {
    palette.removeSwatch(palette.activeColorIndex);
  });

  // Timeline dock event listeners
  function insertTimelineFrame(durationMs, cloneFromIndex = null) {
    if (timeline.activeTag !== null) {
      const targetIdx = timeline.activeFrameIndex + 1;
      timeline.insertFrame(targetIdx, durationMs, cloneFromIndex);
      timeline.seekFrame(targetIdx);
    } else {
      timeline.addFrame(durationMs, cloneFromIndex);
      timeline.seekFrame(timeline.frames.length - 1);
    }
    refreshTimelineView();
  }

  timelinePlayBtn?.addEventListener("click", togglePlayback);
  document.getElementById("timeline-stop-btn")?.addEventListener("click", () => {
    timeline.stop();
    cancelPlaybackLoop();
    refreshTimelinePlayhead();
  });
  document.getElementById("timeline-prev-btn")?.addEventListener("click", () => {
    timeline.stepPrev();
    refreshTimelinePlayhead();
  });
  document.getElementById("timeline-next-btn")?.addEventListener("click", () => {
    timeline.stepNext();
    refreshTimelinePlayhead();
  });
  timelineLoopBtn?.addEventListener("click", () => {
    timeline.setLooping(!timeline.looping);
    syncTimelineControls();
  });
  if (timelineDirSelect instanceof HTMLSelectElement) {
    timelineDirSelect.addEventListener("change", () => {
      timeline.setDirection(timelineDirSelect.value);
      refreshTimelineView();
    });
  }
  document.getElementById("timeline-add-frame-btn")?.addEventListener("click", () => {
    insertTimelineFrame(100);
  });
  document.getElementById("timeline-dup-frame-btn")?.addEventListener("click", () => {
    const cur = timeline.frames[timeline.activeFrameIndex];
    insertTimelineFrame(cur ? cur.durationMs : 100, timeline.activeFrameIndex);
  });
  document.getElementById("timeline-del-frame-btn")?.addEventListener("click", () => {
    if (timeline.deleteFrame(timeline.activeFrameIndex)) {
      refreshTimelineView();
    }
  });
  timelineLinkBtn?.addEventListener("click", () => {
    if (!checkActiveLayerWritable("link/unlink cel").ok) {
      return;
    }
    const fIdx = timeline.activeFrameIndex;
    if (timeline.isLinkedCel(state.activeLayerId, fIdx)) {
      timeline.unlinkCel(state.activeLayerId, fIdx);
    } else {
      let srcIdx = -1;
      if (timelineLinkSourceSelect instanceof HTMLSelectElement && timelineLinkSourceSelect.value !== "") {
        const parsed = Number(timelineLinkSourceSelect.value);
        if (Number.isInteger(parsed)) {
          srcIdx = parsed;
        }
      } else if (fIdx > 0) {
        srcIdx = fIdx - 1;
      }
      if (srcIdx >= 0 && srcIdx !== fIdx && srcIdx < timeline.frames.length) {
        timeline.linkCel(state.activeLayerId, fIdx, srcIdx);
      }
    }
    renderTimeline();
    compositeActiveFrameToCanvas();
  });
  if (timelineDurationInput instanceof HTMLInputElement) {
    timelineDurationInput.addEventListener("change", () => {
      const fIdx = timeline.activeFrameIndex;
      const ok = timeline.setFrameDuration(fIdx, timelineDurationInput.value);
      const cur = timeline.frames[fIdx];
      if (cur) {
        timelineDurationInput.value = String(cur.durationMs);
        if (timelineFpsInput instanceof HTMLInputElement && document.activeElement !== timelineFpsInput) {
          timelineFpsInput.value = String(durationMsToFps(cur.durationMs));
        }
      }
      if (ok) {
        syncTimelinePlayheadInPlace();
        updateViewportHud();
      }
    });
  }
  if (timelineFpsInput instanceof HTMLInputElement) {
    timelineFpsInput.addEventListener("change", () => {
      const fIdx = timeline.activeFrameIndex;
      const parsed = fpsToDurationMs(timelineFpsInput.value);
      const ok = parsed.ok && timeline.setFrameDuration(fIdx, parsed.durationMs);
      const cur = timeline.frames[fIdx];
      if (cur) {
        timelineFpsInput.value = String(durationMsToFps(cur.durationMs));
        if (timelineDurationInput instanceof HTMLInputElement && document.activeElement !== timelineDurationInput) {
          timelineDurationInput.value = String(cur.durationMs);
        }
      }
      if (ok) {
        syncTimelinePlayheadInPlace();
        updateViewportHud();
      }
    });
  }
  if (timelineTagSelect instanceof HTMLSelectElement) {
    timelineTagSelect.addEventListener("change", () => {
      timeline.setActiveTag(timelineTagSelect.value || null);
      refreshTimelineView();
    });
  }
  document.getElementById("timeline-add-tag-btn")?.addEventListener("click", () => {
    openTagDialog(null);
  });
  timelineEditTagBtn?.addEventListener("click", () => {
    if (timeline.activeTag) {
      openTagDialog(timeline.activeTag);
    }
  });
  timelineDelTagBtn?.addEventListener("click", () => {
    if (timeline.activeTag && timeline.deleteTag(timeline.activeTag)) {
      refreshTimelineView();
    }
  });
  document.getElementById("timeline-tag-close-btn")?.addEventListener("click", closeTagDialog);
  document.getElementById("timeline-tag-cancel-btn")?.addEventListener("click", closeTagDialog);
  timelineTagSaveBtn?.addEventListener("click", () => {
    const rawName = timelineTagNameInput instanceof HTMLInputElement ? timelineTagNameInput.value.trim() : "";
    const rawFrom = parseStrictDimInput(timelineTagFromInput instanceof HTMLInputElement ? timelineTagFromInput.value : "");
    const rawTo = parseStrictDimInput(timelineTagToInput instanceof HTMLInputElement ? timelineTagToInput.value : "");
    const dir = timelineTagDirSelect instanceof HTMLSelectElement ? timelineTagDirSelect.value : "forward";
    const spec = { name: rawName, from: rawFrom - 1, to: rawTo - 1, direction: dir };
    if (!editingTagName && timeline.tags.some((t) => t.name === rawName)) {
      if (timelineTagStatus) {
        timelineTagStatus.textContent = `Rejected: tag already exists: ${rawName}`;
        timelineTagStatus.dataset.tone = "error";
      }
      return;
    }
    const res = editingTagName ? timeline.updateTag(editingTagName, spec) : timeline.addTag(spec);
    if (!res.ok) {
      if (timelineTagStatus) {
        timelineTagStatus.textContent = `Rejected: ${res.error}`;
        timelineTagStatus.dataset.tone = "error";
      }
      return;
    }
    if (!editingTagName && rawName === `tag_${nextTagNum}`) {
      nextTagNum += 1;
    }
    closeTagDialog();
    refreshTimelineView();
  });
  timelineTagDeleteBtn?.addEventListener("click", () => {
    if (editingTagName && timeline.deleteTag(editingTagName)) {
      closeTagDialog();
      refreshTimelineView();
    }
  });

  // Pointer drag-scrubbing across the timeline ruler and cel cells
  let scrubbingTimeline = false;

  function resolveScrubTarget(ev) {
    const direct = ev.target && typeof ev.target.closest === "function" ? ev.target.closest("[data-frame-index]") : null;
    if (direct && direct.dataset && direct.dataset.frameIndex !== undefined) {
      return direct;
    }
    if (
      typeof document.elementFromPoint === "function" &&
      Number.isFinite(ev.clientX) &&
      Number.isFinite(ev.clientY)
    ) {
      const hit = document.elementFromPoint(ev.clientX, ev.clientY);
      const cell = hit && typeof hit.closest === "function" ? hit.closest("[data-frame-index]") : null;
      if (cell && cell.dataset && cell.dataset.frameIndex !== undefined) {
        return cell;
      }
    }
    return null;
  }

  function applyTimelineScrub(cell, allowLayerSwitch) {
    const fIdx = Number(cell.dataset.frameIndex);
    if (!Number.isInteger(fIdx) || fIdx < 0 || fIdx >= timeline.frames.length) {
      return;
    }
    const lId = cell.dataset.layerId !== undefined ? Number(cell.dataset.layerId) : null;
    if (allowLayerSwitch && Number.isInteger(lId) && lId !== state.activeLayerId) {
      state.activeLayerId = lId;
      timeline.selectCell(lId, fIdx);
      renderLayers();
    } else if (fIdx !== timeline.activeFrameIndex) {
      timeline.seekFrame(fIdx);
    } else {
      return;
    }
    refreshTimelinePlayhead();
  }

  if (timelineGrid) {
    timelineGrid.addEventListener("pointerdown", (ev) => {
      if (ev.button !== undefined && ev.button !== 0) {
        return;
      }
      const cell = resolveScrubTarget(ev);
      if (!cell) {
        return;
      }
      scrubbingTimeline = true;
      try {
        timelineGrid.setPointerCapture?.(ev.pointerId);
      } catch {
        // Synthetic/inactive pointer IDs cannot be captured; scrubbing still works.
      }
      applyTimelineScrub(cell, true);
    });
    timelineGrid.addEventListener("pointermove", (ev) => {
      if (!scrubbingTimeline) {
        return;
      }
      const cell = resolveScrubTarget(ev);
      if (cell) {
        applyTimelineScrub(cell, false);
      }
    });
    const endTimelineScrub = () => {
      scrubbingTimeline = false;
    };
    timelineGrid.addEventListener("pointerup", endTimelineScrub);
    timelineGrid.addEventListener("pointercancel", endTimelineScrub);
    timelineGrid.addEventListener("lostpointercapture", endTimelineScrub);
  }

  onionToggle?.addEventListener("click", () => {
    timeline.setOnionSkin({ enabled: !timeline.onionSkin.enabled });
    syncTimelineControls();
    compositeActiveFrameToCanvas();
  });
  if (onionPrevInput instanceof HTMLInputElement) {
    onionPrevInput.addEventListener("change", () => {
      timeline.setOnionSkin({ prevFrames: Number(onionPrevInput.value) });
      onionPrevInput.value = String(timeline.onionSkin.prevFrames);
      compositeActiveFrameToCanvas();
    });
  }
  if (onionNextInput instanceof HTMLInputElement) {
    onionNextInput.addEventListener("change", () => {
      timeline.setOnionSkin({ nextFrames: Number(onionNextInput.value) });
      onionNextInput.value = String(timeline.onionSkin.nextFrames);
      compositeActiveFrameToCanvas();
    });
  }
  if (onionOpacityInput instanceof HTMLInputElement) {
    const onOpacityChange = () => {
      timeline.setOnionSkin({ opacity: Number(onionOpacityInput.value) });
      onionOpacityInput.value = String(timeline.onionSkin.opacity);
      if (onionOpacityReadout) {
        onionOpacityReadout.textContent = `${timeline.onionSkin.opacity}%`;
      }
      compositeActiveFrameToCanvas();
    };
    onionOpacityInput.addEventListener("input", onOpacityChange);
    onionOpacityInput.addEventListener("change", onOpacityChange);
  }

  // Procgen panel event listeners
  procgenBiomeSelect?.addEventListener("change", runProcgenPreview);
  procgenClutSelect?.addEventListener("change", runProcgenPreview);
  procgenDitherSelect?.addEventListener("change", runProcgenPreview);
  if (procgenSeedInput instanceof HTMLInputElement) {
    procgenSeedInput.addEventListener("input", () => {
      const s = normalizeSeed(procgenSeedInput.value);
      if (procgenSeedSlider instanceof HTMLInputElement) {
        procgenSeedSlider.value = String(Math.min(4096, s));
      }
      runProcgenPreview();
    });
  }
  if (procgenSeedSlider instanceof HTMLInputElement) {
    procgenSeedSlider.addEventListener("input", () => {
      if (procgenSeedInput instanceof HTMLInputElement) {
        procgenSeedInput.value = procgenSeedSlider.value;
      }
      runProcgenPreview();
    });
  }
  document.getElementById("procgen-seed-step-btn")?.addEventListener("click", () => {
    const next = normalizeSeed(procgen.state.seed + 1);
    if (procgenSeedInput instanceof HTMLInputElement) {
      procgenSeedInput.value = String(next);
    }
    if (procgenSeedSlider instanceof HTMLInputElement) {
      procgenSeedSlider.value = String(Math.min(4096, next));
    }
    runProcgenPreview();
  });
  document.getElementById("procgen-preview-btn")?.addEventListener("click", runProcgenPreview);
  document.getElementById("procgen-apply-btn")?.addEventListener("click", async () => {
    const writable = checkActiveLayerWritable("apply procgen");
    if (!writable.ok) {
      if (procgenStatus) {
        procgenStatus.textContent = writable.message;
      }
      return;
    }
    const previewRes = runProcgenPreview();
    if (!previewRes.ok) {
      return;
    }
    const cel = timeline.getCel(state.activeLayerId, timeline.activeFrameIndex);
    if (cel && cel.rgba.length === previewRes.rgba.length) {
      beginHumanPixelOp(`procgen:${previewRes.params.preset}`);
      const w = renderer.canvasWidth;
      const h = renderer.canvasHeight;
      for (let y = 0; y < h; y += 1) {
        for (let x = 0; x < w; x += 1) {
          if (selection.hasSelection() && !selection.contains(x, y)) {
            continue;
          }
          const off = (y * w + x) * 4;
          writeCelPixel(state.activeLayerId, timeline.activeFrameIndex, x, y, [
            previewRes.rgba[off],
            previewRes.rgba[off + 1],
            previewRes.rgba[off + 2],
            previewRes.rgba[off + 3],
          ]);
        }
      }
      // Record in unified history without sending duplicate paint_batch (procgen.applyToDaemon sends noise_generate)
      commitHumanPixelOp({ syncDaemon: false });
      state.revision += 1;
      compositeActiveFrameToCanvas();
      updateViewportHud();
    }
    const activeFrame = timeline.frames[timeline.activeFrameIndex];
    const res = await procgen.applyToDaemon({
      layerId: state.activeLayerId,
      frameId: activeFrame ? activeFrame.id : 1,
    });
    if (procgenStatus) {
      procgenStatus.textContent = res.ok ? `Applied (${res.mode})` : `Err: ${res.error}`;
    }
    if (res.ok && res.mode === "daemon") {
      palette.syncFromDaemon().catch((err) => reportRpcError("pixel.palette_get", err?.message || err));
    } else if (!res.ok) {
      reportRpcError("pixel.noise_generate", res.error);
    }
  });

  // New / Resize Canvas dialog wiring
  function syncCanvasSizeDialogInputs() {
    if (canvasWidthInput instanceof HTMLInputElement) {
      canvasWidthInput.min = String(MIN_CANVAS_DIM);
      canvasWidthInput.max = String(state.maxCanvasWidth);
      canvasWidthInput.value = String(renderer.canvasWidth);
    }
    if (canvasHeightInput instanceof HTMLInputElement) {
      canvasHeightInput.min = String(MIN_CANVAS_DIM);
      canvasHeightInput.max = String(state.maxCanvasHeight);
      canvasHeightInput.value = String(renderer.canvasHeight);
    }
    if (canvasPresetSelect instanceof HTMLSelectElement) {
      const matched = CANVAS_PRESETS.find(
        (p) => p.width === renderer.canvasWidth && p.height === renderer.canvasHeight
      );
      canvasPresetSelect.value = matched ? matched.id : "custom";
    }
    if (canvasSizeStatus) {
      canvasSizeStatus.textContent = `Current: ${renderer.canvasWidth}×${renderer.canvasHeight} · Valid: ${MIN_CANVAS_DIM}..${state.maxCanvasWidth} × ${MIN_CANVAS_DIM}..${state.maxCanvasHeight}`;
      canvasSizeStatus.dataset.tone = "neutral";
    }
    syncCanvasModeButton();
  }

  function syncCanvasModeButton() {
    const applyBtn = document.getElementById("canvas-size-apply-btn");
    if (!applyBtn) {
      return;
    }
    const isNew = canvasModeSelect instanceof HTMLSelectElement && canvasModeSelect.value === "new";
    applyBtn.classList.toggle("owo-btn-danger", isNew);
    applyBtn.classList.toggle("owo-btn-primary", !isNew);
    applyBtn.textContent = isNew ? "Create & Clear" : "Apply";
  }

  function parseStrictDimInput(raw) {
    if (typeof raw !== "string" || !/^\d+$/.test(raw.trim())) {
      return NaN;
    }
    return Number(raw.trim());
  }

  canvasSizeOpenBtn?.addEventListener("click", () => {
    syncCanvasSizeDialogInputs();
    if (canvasSizeDialog instanceof HTMLDialogElement && typeof canvasSizeDialog.showModal === "function") {
      canvasSizeDialog.showModal();
    }
  });
  const closeCanvasSizeDialog = () => {
    if (canvasSizeDialog instanceof HTMLDialogElement && canvasSizeDialog.open) {
      canvasSizeDialog.close();
    }
  };
  document.getElementById("canvas-size-close-btn")?.addEventListener("click", closeCanvasSizeDialog);
  document.getElementById("canvas-size-cancel-btn")?.addEventListener("click", closeCanvasSizeDialog);
  if (canvasPresetSelect instanceof HTMLSelectElement) {
    canvasPresetSelect.addEventListener("change", () => {
      const preset = CANVAS_PRESETS.find((p) => p.id === canvasPresetSelect.value);
      if (preset && preset.width !== null && preset.height !== null) {
        if (canvasWidthInput instanceof HTMLInputElement) {
          canvasWidthInput.value = String(preset.width);
        }
        if (canvasHeightInput instanceof HTMLInputElement) {
          canvasHeightInput.value = String(preset.height);
        }
      }
    });
  }
  const markCustomPreset = () => {
    if (canvasPresetSelect instanceof HTMLSelectElement) {
      canvasPresetSelect.value = "custom";
    }
  };
  canvasModeSelect?.addEventListener("change", syncCanvasModeButton);
  canvasWidthInput?.addEventListener("input", markCustomPreset);
  canvasHeightInput?.addEventListener("input", markCustomPreset);
  document.getElementById("canvas-size-apply-btn")?.addEventListener("click", () => {
    const w = parseStrictDimInput(canvasWidthInput instanceof HTMLInputElement ? canvasWidthInput.value : "");
    const h = parseStrictDimInput(canvasHeightInput instanceof HTMLInputElement ? canvasHeightInput.value : "");
    const mode = canvasModeSelect instanceof HTMLSelectElement ? canvasModeSelect.value : "resize";
    const res = resizeDocument(w, h, { mode });
    if (!res.ok) {
      if (canvasSizeStatus) {
        canvasSizeStatus.textContent = `Rejected: ${res.error}`;
        canvasSizeStatus.dataset.tone = "error";
      }
      return;
    }
    if (canvasSizeStatus) {
      canvasSizeStatus.textContent = `Applied (${res.mode}): ${res.width}×${res.height}`;
      canvasSizeStatus.dataset.tone = "ok";
    }
    closeCanvasSizeDialog();
  });

  // Export dialog wiring
  let exportPathCustomized = false;

  function syncExportControlsForPreset() {
    if (!(exportPresetSelect instanceof HTMLSelectElement)) {
      return;
    }
    const presetId = exportPresetSelect.value;
    if (exportSizeSelect instanceof HTMLSelectElement) {
      if (presetId === "owo_engine_clut") {
        exportSizeSelect.disabled = false;
        if (exportSizeSelect.value !== "64" && exportSizeSelect.value !== "128") {
          exportSizeSelect.value = "64";
        }
      } else {
        exportSizeSelect.value = "canvas";
        exportSizeSelect.disabled = true;
      }
    }
    if (exportClutSelect instanceof HTMLSelectElement) {
      exportClutSelect.disabled = presetId !== "owo_engine_clut";
    }
    if (exportFormatSelect instanceof HTMLSelectElement) {
      exportFormatSelect.disabled = presetId !== "sprite_sheet";
    }
  }

  function syncExportDefaultPath(forceReset = false) {
    if (!(exportPresetSelect instanceof HTMLSelectElement) || !(exportPathInput instanceof HTMLInputElement)) {
      return;
    }
    if (forceReset) {
      exportPathCustomized = false;
    }
    if (!exportPathCustomized) {
      const size = exportSizeSelect instanceof HTMLSelectElement ? exportSizeSelect.value : "64";
      const format = exportFormatSelect instanceof HTMLSelectElement ? exportFormatSelect.value : "png";
      exportPathInput.value = defaultExportPathForPreset(exportPresetSelect.value, { size, format });
    }
  }

  function syncExportPresetDefaults() {
    syncExportControlsForPreset();
    syncExportDefaultPath(true);
  }

  document.getElementById("export-open-btn")?.addEventListener("click", () => {
    syncExportControlsForPreset();
    syncExportDefaultPath(false);
    if (exportDialog instanceof HTMLDialogElement && typeof exportDialog.showModal === "function") {
      exportDialog.showModal();
    }
  });
  const closeExportDialog = () => {
    if (exportDialog instanceof HTMLDialogElement && exportDialog.open) {
      exportDialog.close();
    }
  };
  document.getElementById("export-close-btn")?.addEventListener("click", closeExportDialog);
  document.getElementById("export-cancel-btn")?.addEventListener("click", closeExportDialog);
  exportPresetSelect?.addEventListener("change", syncExportPresetDefaults);
  exportSizeSelect?.addEventListener("change", () => syncExportDefaultPath(false));
  exportFormatSelect?.addEventListener("change", () => syncExportDefaultPath(false));
  exportPathInput?.addEventListener("input", () => {
    exportPathCustomized = true;
  });
  syncExportControlsForPreset();
  document.getElementById("export-run-btn")?.addEventListener("click", async () => {
    const presetId = exportPresetSelect instanceof HTMLSelectElement ? exportPresetSelect.value : "owo_engine_clut";
    const size =
      presetId === "owo_engine_clut" && exportSizeSelect instanceof HTMLSelectElement
        ? Number(exportSizeSelect.value)
        : undefined;
    const clutBits =
      presetId === "owo_engine_clut" && exportClutSelect instanceof HTMLSelectElement
        ? Number(exportClutSelect.value)
        : undefined;
    const format = exportFormatSelect instanceof HTMLSelectElement ? exportFormatSelect.value : "png";
    const path = exportPathInput instanceof HTMLInputElement ? exportPathInput.value : "";

    if (exportStatus) {
      exportStatus.textContent = "Exporting…";
      exportStatus.dataset.tone = "neutral";
    }
    const res = await exporter.export({
      presetId,
      ...(size !== undefined ? { size } : {}),
      ...(clutBits !== undefined ? { clutBits } : {}),
      format,
      path,
      tag: timeline.activeTag ?? undefined,
    });
    if (exportStatus) {
      if (res.ok && res.mode === "browser_download") {
        const names = Array.isArray(res.filenames) && res.filenames.length > 0
          ? res.filenames.join(", ")
          : res.rpc.params.path;
        exportStatus.textContent = `Downloaded: ${names}`;
      } else if (res.ok) {
        exportStatus.textContent = `Exported (${res.mode}): ${res.rpc.params.path}`;
      } else {
        exportStatus.textContent = `Rejected: ${res.error}`;
      }
      exportStatus.dataset.tone = res.ok ? "ok" : "error";
    }
  });

  // Tool options controls
  if (brushSizeInput instanceof HTMLInputElement) {
    brushSizeInput.addEventListener("change", () => {
      state.brushSize = normalizeBrushSize(brushSizeInput.value);
      brushSizeInput.value = String(state.brushSize);
    });
  }
  pixelPerfectToggle?.addEventListener("click", () => {
    state.pixelPerfect = !state.pixelPerfect;
    updateViewportHud();
  });
  if (shapeModeSelect instanceof HTMLSelectElement) {
    shapeModeSelect.addEventListener("change", () => {
      state.shapeMode = normalizeShapeMode(shapeModeSelect.value);
    });
  }
  if (fillConnectivitySelect instanceof HTMLSelectElement) {
    fillConnectivitySelect.addEventListener("change", () => {
      state.fillConnectivity = normalizeFillConnectivity(fillConnectivitySelect.value);
    });
  }

  // Symmetry, Bayer Dither & Selection controls
  if (symmetrySelect instanceof HTMLSelectElement) {
    symmetrySelect.addEventListener("change", () => {
      state.mirrorMode = normalizeMirrorMode(symmetrySelect.value);
      renderer.setMirrorMode(state.mirrorMode);
      renderer.scheduleRender();
    });
  }
  if (ditherSelect instanceof HTMLSelectElement) {
    ditherSelect.addEventListener("change", () => {
      state.ditherMode = normalizeDitherMode(ditherSelect.value);
    });
  }
  const runSelectAll = () => {
    selection.selectAll();
    renderer.setSelectionPreview(null);
    updateViewportHud();
    renderer.scheduleRender();
  };
  const runClearSelection = () => {
    selection.clear();
    renderer.setSelectionPreview(null);
    updateViewportHud();
    renderer.scheduleRender();
  };
  const runInvertSelection = () => {
    selection.invert();
    renderer.setSelectionPreview(null);
    updateViewportHud();
    renderer.scheduleRender();
  };
  selAllBtn?.addEventListener("click", runSelectAll);
  selClearBtn?.addEventListener("click", runClearSelection);
  selInvertBtn?.addEventListener("click", runInvertSelection);
  wandContiguousToggle?.addEventListener("click", () => {
    state.wandContiguous = !state.wandContiguous;
    updateViewportHud();
  });
  if (wandToleranceInput instanceof HTMLInputElement) {
    wandToleranceInput.addEventListener("change", () => {
      const n = Math.trunc(Number(wandToleranceInput.value));
      state.wandTolerance = Number.isFinite(n) ? Math.max(0, Math.min(255, n)) : 0;
      wandToleranceInput.value = String(state.wandTolerance);
    });
  }

  function plotToolPixel(x, y, options = {}) {
    const isEraser = Boolean(options.isEraser);
    const useSecondary = Boolean(options.useSecondary);
    const brushSize = normalizeBrushSize(options.brushSize ?? 1);
    const primary = useSecondary ? palette.secondaryColor() : palette.primaryColor();
    const secondary = useSecondary ? palette.primaryColor() : palette.secondaryColor();
    const footprint = stampBrush(x, y, brushSize);
    let wrote = 0;
    for (const [bx, by] of footprint) {
      const pts = expandMirrorPoints(
        bx,
        by,
        renderer.canvasWidth,
        renderer.canvasHeight,
        state.mirrorMode,
        renderer.tileWrap
      );
      for (const [px, py] of pts) {
        if (selection.hasSelection() && !selection.contains(px, py)) {
          continue;
        }
        const color = isEraser
          ? [0, 0, 0, 0]
          : sampleDitherColor(px, py, state.ditherMode, primary, secondary, 128);
        if (writeCelPixel(state.activeLayerId, timeline.activeFrameIndex, px, py, color)) {
          wrote += 1;
        }
      }
    }
    return wrote;
  }

  function rasterizeShapeTool(tool, x0, y0, x1, y1) {
    if (tool === "line") {
      return rasterizeLine(x0, y0, x1, y1);
    }
    if (tool === "rect") {
      return rasterizeRect(x0, y0, x1, y1, state.shapeMode);
    }
    if (tool === "ellipse") {
      return rasterizeEllipse(x0, y0, x1, y1, state.shapeMode);
    }
    return [];
  }

  function buildToolPreview(rawPts, useSecondary = false) {
    const primary = useSecondary ? palette.secondaryColor() : palette.primaryColor();
    const secondary = useSecondary ? palette.primaryColor() : palette.secondaryColor();
    const seen = new Set();
    const pixels = [];
    for (const [rx, ry] of rawPts) {
      const expanded = expandMirrorPoints(
        rx,
        ry,
        renderer.canvasWidth,
        renderer.canvasHeight,
        state.mirrorMode,
        renderer.tileWrap
      );
      for (const [px, py] of expanded) {
        if (selection.hasSelection() && !selection.contains(px, py)) {
          continue;
        }
        const key = py * renderer.canvasWidth + px;
        if (seen.has(key)) {
          continue;
        }
        seen.add(key);
        const rgba = sampleDitherColor(px, py, state.ditherMode, primary, secondary, 128);
        pixels.push({ x: px, y: py, rgba });
      }
    }
    return { pixels };
  }

  function applyPointerToolAt(pt, useSecondary = false, phase = "down") {
    if (hudCoords) {
      hudCoords.textContent = pt.inBounds ? `X: ${pt.x} Y: ${pt.y}` : "X: — Y: —";
    }
    if (!pt.inBounds) {
      return;
    }
    if (state.activeTool === "eraser" || state.activeTool === "pencil") {
      if (!checkActiveLayerWritable(state.activeTool === "eraser" ? "erase" : "draw").ok) {
        return;
      }
      const isEraser = state.activeTool === "eraser";
      const prev = phase === "move" ? state.lastCanvasPt : null;
      if (phase === "move" && prev && prev.x === pt.x && prev.y === pt.y) {
        return;
      }
      let wrote = 0;
      if (state.pixelPerfect) {
        const cel = timeline.getCel(state.activeLayerId, timeline.activeFrameIndex);
        if (!cel) {
          return;
        }
        const sx = renderer.tileWrap && Number.isInteger(pt.rawX) ? pt.rawX : pt.x;
        const sy = renderer.tileWrap && Number.isInteger(pt.rawY) ? pt.rawY : pt.y;
        const sameTarget =
          state.strokeTarget &&
          state.strokeTarget.layerId === state.activeLayerId &&
          state.strokeTarget.frameIndex === timeline.activeFrameIndex;
        if (phase === "down" || !state.strokeSavedPixels || !sameTarget) {
          state.strokeSavedPixels = new Map();
          state.strokeTarget = { layerId: state.activeLayerId, frameIndex: timeline.activeFrameIndex };
          state.strokePoints = [[sx, sy]];
        } else if (state.strokePoints.length < MAX_LASSO_VERTICES) {
          state.strokePoints.push([sx, sy]);
        }
        // Snapshot only touched pixels before restoring so pixel-perfect stays O(stroke), never O(canvas).
        const beforeTouched = new Map();
        for (const [off, orig] of state.strokeSavedPixels) {
          beforeTouched.set(off, [cel.rgba[off], cel.rgba[off + 1], cel.rgba[off + 2], cel.rgba[off + 3]]);
          cel.rgba[off] = orig[0];
          cel.rgba[off + 1] = orig[1];
          cel.rgba[off + 2] = orig[2];
          cel.rgba[off + 3] = orig[3];
        }
        const filtered = pixelPerfectStroke(state.strokePoints);
        const primary = useSecondary ? palette.secondaryColor() : palette.primaryColor();
        const secondary = useSecondary ? palette.primaryColor() : palette.secondaryColor();
        for (const [fx, fy] of filtered) {
          for (const [bx, by] of stampBrush(fx, fy, state.brushSize)) {
            const expanded = expandMirrorPoints(
              bx,
              by,
              renderer.canvasWidth,
              renderer.canvasHeight,
              state.mirrorMode,
              renderer.tileWrap
            );
            for (const [px, py] of expanded) {
              if (selection.hasSelection() && !selection.contains(px, py)) {
                continue;
              }
              const off = (py * renderer.canvasWidth + px) * 4;
              if (!state.strokeSavedPixels.has(off)) {
                const orig = [cel.rgba[off], cel.rgba[off + 1], cel.rgba[off + 2], cel.rgba[off + 3]];
                state.strokeSavedPixels.set(off, orig);
                beforeTouched.set(off, orig);
              }
              const color = isEraser
                ? [0, 0, 0, 0]
                : sampleDitherColor(px, py, state.ditherMode, primary, secondary, 128);
              writeCelPixel(state.activeLayerId, timeline.activeFrameIndex, px, py, color);
            }
          }
        }
        for (const [off, prevRgba] of beforeTouched) {
          if (
            cel.rgba[off] !== prevRgba[0] ||
            cel.rgba[off + 1] !== prevRgba[1] ||
            cel.rgba[off + 2] !== prevRgba[2] ||
            cel.rgba[off + 3] !== prevRgba[3]
          ) {
            wrote += 1;
          }
        }
      } else {
        const canInterpolate =
          prev &&
          Math.abs(pt.x - prev.x) <= Math.max(1, renderer.canvasWidth >> 1) &&
          Math.abs(pt.y - prev.y) <= Math.max(1, renderer.canvasHeight >> 1);
        const pts = canInterpolate ? rasterizeLine(prev.x, prev.y, pt.x, pt.y) : [[pt.x, pt.y]];
        for (let i = canInterpolate ? 1 : 0; i < pts.length; i += 1) {
          const [px, py] = pts[i];
          wrote += plotToolPixel(px, py, { isEraser, useSecondary, brushSize: state.brushSize });
        }
      }
      state.lastCanvasPt = { x: pt.x, y: pt.y };
      if (wrote > 0) {
        state.revision += 1;
        compositeActiveFrameToCanvas();
        updateViewportHud();
      }
    } else if (state.activeTool === "eyedropper") {
      const px = renderer.getPixel(pt.x, pt.y);
      if (px && px[3] > 0) {
        palette.pickColor(px, useSecondary ? "secondary" : "primary");
      }
    } else if (state.activeTool === "fill" && phase === "down") {
      if (!checkActiveLayerWritable("fill").ok) {
        return;
      }
      const cel = timeline.getCel(state.activeLayerId, timeline.activeFrameIndex);
      if (!cel) {
        return;
      }
      const coords = floodFillCoords(cel.rgba, renderer.canvasWidth, renderer.canvasHeight, pt.x, pt.y, {
        connectivity: state.fillConnectivity,
        tolerance: state.wandTolerance,
        wrap: renderer.tileWrap,
        selection,
      });
      beginHumanPixelOp("fill");
      let wrote = 0;
      for (const [fx, fy] of coords) {
        wrote += plotToolPixel(fx, fy, { isEraser: false, useSecondary });
      }
      commitHumanPixelOp();
      if (wrote > 0) {
        state.revision += 1;
        compositeActiveFrameToCanvas();
        updateViewportHud();
      }
    } else if (state.activeTool === "line" || state.activeTool === "rect" || state.activeTool === "ellipse") {
      if (!checkActiveLayerWritable(`draw ${state.activeTool}`).ok) {
        state.dragOrigin = null;
        renderer.clearToolPreview();
        renderer.scheduleRender();
        return;
      }
      const dx = renderer.tileWrap && Number.isInteger(pt.rawX) ? pt.rawX : pt.x;
      const dy = renderer.tileWrap && Number.isInteger(pt.rawY) ? pt.rawY : pt.y;
      if (phase === "down") {
        state.dragOrigin = { x: dx, y: dy };
        state.lastShapeEnd = { x: dx, y: dy };
        const pts = rasterizeShapeTool(state.activeTool, dx, dy, dx, dy);
        renderer.setToolPreview(buildToolPreview(pts, useSecondary));
        renderer.scheduleRender();
      } else if (phase === "move" && state.dragOrigin) {
        if (state.lastShapeEnd && state.lastShapeEnd.x === dx && state.lastShapeEnd.y === dy) {
          return;
        }
        state.lastShapeEnd = { x: dx, y: dy };
        const pts = rasterizeShapeTool(state.activeTool, state.dragOrigin.x, state.dragOrigin.y, dx, dy);
        renderer.setToolPreview(buildToolPreview(pts, useSecondary));
        renderer.scheduleRender();
      } else if (phase === "up" && state.dragOrigin) {
        const pts = rasterizeShapeTool(state.activeTool, state.dragOrigin.x, state.dragOrigin.y, dx, dy);
        beginHumanPixelOp(state.activeTool);
        let wrote = 0;
        for (const [px, py] of pts) {
          wrote += plotToolPixel(px, py, { isEraser: false, useSecondary });
        }
        commitHumanPixelOp();
        state.dragOrigin = null;
        state.lastShapeEnd = null;
        renderer.clearToolPreview();
        if (wrote > 0) {
          state.revision += 1;
          compositeActiveFrameToCanvas();
          updateViewportHud();
        } else {
          renderer.scheduleRender();
        }
      }
    } else if (state.activeTool === "select") {
      const dx = renderer.tileWrap && Number.isInteger(pt.rawX) ? pt.rawX : pt.x;
      const dy = renderer.tileWrap && Number.isInteger(pt.rawY) ? pt.rawY : pt.y;
      if (phase === "down") {
        state.dragOrigin = { x: dx, y: dy };
        renderer.setSelectionPreview({ kind: "rect", x0: dx, y0: dy, x1: dx, y1: dy });
        renderer.scheduleRender();
      } else if (phase === "move" && state.dragOrigin) {
        renderer.setSelectionPreview({
          kind: "rect",
          x0: state.dragOrigin.x,
          y0: state.dragOrigin.y,
          x1: dx,
          y1: dy,
        });
        renderer.scheduleRender();
      } else if (phase === "up" && state.dragOrigin) {
        selection.setRect(state.dragOrigin.x, state.dragOrigin.y, dx, dy, {
          wrap: renderer.tileWrap,
        });
        state.dragOrigin = null;
        renderer.setSelectionPreview(null);
        updateViewportHud();
        renderer.scheduleRender();
      }
    } else if (state.activeTool === "lasso") {
      const dx = renderer.tileWrap && Number.isInteger(pt.rawX) ? pt.rawX : pt.x;
      const dy = renderer.tileWrap && Number.isInteger(pt.rawY) ? pt.rawY : pt.y;
      if (phase === "down") {
        state.lassoPoints = [[dx, dy]];
        renderer.setSelectionPreview({ kind: "lasso", vertices: state.lassoPoints });
        renderer.scheduleRender();
      } else if (phase === "move") {
        const last = state.lassoPoints[state.lassoPoints.length - 1];
        if ((!last || last[0] !== dx || last[1] !== dy) && state.lassoPoints.length < MAX_LASSO_VERTICES) {
          state.lassoPoints.push([dx, dy]);
          renderer.setSelectionPreview({ kind: "lasso", vertices: state.lassoPoints });
          renderer.scheduleRender();
        }
      } else if (phase === "up") {
        if (state.lassoPoints.length >= 3) {
          selection.setLasso(state.lassoPoints, { wrap: renderer.tileWrap });
        }
        state.lassoPoints = [];
        renderer.setSelectionPreview(null);
        updateViewportHud();
        renderer.scheduleRender();
      }
    } else if (state.activeTool === "wand" && phase === "down") {
      const cel = timeline.getCel(state.activeLayerId, timeline.activeFrameIndex);
      if (cel) {
        selection.setMagicWand(cel.rgba, pt.x, pt.y, {
          contiguous: state.wandContiguous,
          tolerance: state.wandTolerance,
          wrap: renderer.tileWrap,
        });
        renderer.setSelectionPreview(null);
        updateViewportHud();
        renderer.scheduleRender();
      }
    }
  }

  function canvasPointFromEvent(ev) {
    const rect = canvas.getBoundingClientRect();
    const vp = renderer.viewportState();
    const sx = ev.clientX - rect.left;
    const sy = ev.clientY - rect.top;
    const pt = screenToCanvas(sx, sy, vp);
    const rawX = Math.floor((sx - vp.panX) / vp.zoom);
    const rawY = Math.floor((sy - vp.panY) / vp.zoom);
    return { ...pt, rawX, rawY };
  }

  function endPointerGesture(ev) {
    if (
      state.drawing &&
      ev &&
      (state.activeTool === "select" ||
        state.activeTool === "lasso" ||
        state.activeTool === "line" ||
        state.activeTool === "rect" ||
        state.activeTool === "ellipse")
    ) {
      const pt = canvasPointFromEvent(ev);
      if (pt.inBounds) {
        applyPointerToolAt(pt, state.drawingSecondary, "up");
      } else if (state.activeTool === "lasso" && state.lassoPoints.length >= 3) {
        selection.setLasso(state.lassoPoints, { wrap: renderer.tileWrap });
        updateViewportHud();
      } else if (state.dragOrigin) {
        const minX = renderer.tileWrap ? -renderer.canvasWidth : 0;
        const maxX = renderer.tileWrap ? renderer.canvasWidth * 2 - 1 : renderer.canvasWidth - 1;
        const minY = renderer.tileWrap ? -renderer.canvasHeight : 0;
        const maxY = renderer.tileWrap ? renderer.canvasHeight * 2 - 1 : renderer.canvasHeight - 1;
        const clampedX = Math.max(minX, Math.min(maxX, pt.rawX));
        const clampedY = Math.max(minY, Math.min(maxY, pt.rawY));
        applyPointerToolAt({ x: clampedX, y: clampedY, rawX: clampedX, rawY: clampedY, inBounds: true }, state.drawingSecondary, "up");
      }
    }
    if (state.activeHumanDelta) {
      commitHumanPixelOp();
    }
    const hadPreview = renderer.selectionPreview !== null || renderer.toolPreview !== null;
    renderer.setSelectionPreview(null);
    renderer.clearToolPreview();
    if (hadPreview) {
      renderer.scheduleRender();
    }
    state.drawing = false;
    state.drawingSecondary = false;
    state.panning = false;
    delete canvas.dataset.panning;
    state.lastPointer = null;
    state.lastCanvasPt = null;
    state.dragOrigin = null;
    state.lastShapeEnd = null;
    state.lassoPoints = [];
    state.strokePoints = [];
    state.strokeSavedPixels = null;
    state.strokeTarget = null;
  }

  // Toolbar Undo/Redo & .opix Save/Open controls
  undoBtn?.addEventListener("click", () => {
    undoUnified();
  });
  redoBtn?.addEventListener("click", () => {
    redoUnified();
  });

  let fileDialogMode = "save";

  function openFileDialog(mode) {
    fileDialogMode = mode === "open" ? "open" : "save";
    if (state.connectionMode !== "connected") {
      if (fileDialogMode === "save") {
        saveProject(state.lastSavePath).catch((err) => reportRpcError("save .opix", err?.message || err));
      } else if (fileOpenInput instanceof HTMLInputElement) {
        fileOpenInput.value = "";
        fileOpenInput.click();
      }
      return;
    }
    if (fileDialogTitle) {
      fileDialogTitle.textContent = fileDialogMode === "open" ? "Open .opix Project" : "Save .opix Project";
    }
    if (fileDialogSubmitBtn) {
      fileDialogSubmitBtn.textContent = fileDialogMode === "open" ? "Open" : "Save";
    }
    if (filePathInput instanceof HTMLInputElement) {
      filePathInput.value = state.lastSavePath || "project.opix";
    }
    if (fileDialogStatus) {
      fileDialogStatus.textContent = "Confined to workspace root";
      fileDialogStatus.dataset.tone = "neutral";
    }
    if (fileDialog instanceof HTMLDialogElement && typeof fileDialog.showModal === "function") {
      fileDialog.showModal();
    }
  }

  const closeFileDialog = () => {
    if (fileDialog instanceof HTMLDialogElement && fileDialog.open) {
      fileDialog.close();
    }
  };

  fileOpenBtn?.addEventListener("click", () => openFileDialog("open"));
  fileSaveBtn?.addEventListener("click", () => openFileDialog("save"));
  document.getElementById("file-dialog-close-btn")?.addEventListener("click", closeFileDialog);
  document.getElementById("file-dialog-cancel-btn")?.addEventListener("click", closeFileDialog);
  fileDialogSubmitBtn?.addEventListener("click", async () => {
    const path = filePathInput instanceof HTMLInputElement ? filePathInput.value.trim() : "";
    if (!path) {
      if (fileDialogStatus) {
        fileDialogStatus.textContent = "Rejected: path cannot be empty";
        fileDialogStatus.dataset.tone = "error";
      }
      return;
    }
    const res = fileDialogMode === "open" ? await openProjectFromPath(path) : await saveProject(path);
    if (!res.ok) {
      if (fileDialogStatus) {
        fileDialogStatus.textContent = `Rejected: ${res.error}`;
        fileDialogStatus.dataset.tone = "error";
      }
      return;
    }
    if (fileDialogStatus) {
      fileDialogStatus.textContent = fileDialogMode === "open" ? `Opened: ${path}` : `Saved: ${path}`;
      fileDialogStatus.dataset.tone = "ok";
    }
    closeFileDialog();
  });

  if (fileOpenInput instanceof HTMLInputElement) {
    fileOpenInput.addEventListener("change", async () => {
      const file = fileOpenInput.files && fileOpenInput.files[0];
      if (!file) {
        return;
      }
      try {
        const buf = new Uint8Array(await file.arrayBuffer());
        await openProjectFromBytes(buf);
      } catch (err) {
        reportRpcError("open .opix", err instanceof Error ? err.message : String(err));
      }
    });
  }

  // Unsaved-changes guard on page unload
  window.addEventListener("beforeunload", (ev) => {
    if (state.dirty) {
      ev.preventDefault();
      ev.returnValue = "";
    }
  });

  // Instant Human Takeover Lock release, atomic Cmd+Z undo button & collapsible live feed
  takeoverReleaseBtn?.addEventListener("click", () => {
    liveAgent.releaseTakeover("human");
  });
  agentUndoBtn?.addEventListener("click", () => {
    liveAgent.undoLatestAgentBatch();
  });
  procgenToggle?.addEventListener("click", () => {
    if (!procgenBody) {
      return;
    }
    const nextHidden = !procgenBody.hidden;
    procgenBody.hidden = nextHidden;
    procgenToggle.setAttribute("aria-expanded", String(!nextHidden));
  });
  agentFeedToggle?.addEventListener("click", () => {
    if (!agentFeedList) {
      return;
    }
    const nextHidden = !agentFeedList.hidden;
    agentFeedList.hidden = nextHidden;
    agentFeedToggle.setAttribute("aria-expanded", String(!nextHidden));
  });

  canvas.addEventListener("contextmenu", (ev) => {
    ev.preventDefault();
  });

  canvas.addEventListener("pointerdown", (ev) => {
    if (ev.button === 1 || (ev.button === 0 && (state.activeTool === "pan" || state.spacePanHeld))) {
      canvas.setPointerCapture?.(ev.pointerId);
      state.panning = true;
      canvas.dataset.panning = "true";
      state.lastPointer = {
        x: Number.isFinite(ev.clientX) ? ev.clientX : 0,
        y: Number.isFinite(ev.clientY) ? ev.clientY : 0,
      };
      renderer.resetPanRemainder();
      if (state.spacePanHeld) {
        state.spacePanDragged = true;
      }
      return;
    }
    if (ev.button !== 0 && ev.button !== 2) {
      return;
    }
    const useSecondary = ev.button === 2;
    // Capture pointer coordinate BEFORE showing #takeover-banner so layout shift cannot offset the stroke.
    const pt = canvasPointFromEvent(ev);
    liveAgent.engageTakeover("pointer_down");
    canvas.setPointerCapture?.(ev.pointerId);
    state.drawing = state.activeTool !== "eyedropper" && state.activeTool !== "wand" && state.activeTool !== "fill";
    state.drawingSecondary = useSecondary;
    if (state.activeTool === "pencil" || state.activeTool === "eraser") {
      beginHumanPixelOp(state.activeTool);
    }
    applyPointerToolAt(pt, useSecondary, "down");
  });

  canvas.addEventListener("pointermove", (ev) => {
    if (state.panning && state.lastPointer) {
      if (Number.isFinite(ev.clientX) && Number.isFinite(ev.clientY)) {
        renderer.panBy(ev.clientX - state.lastPointer.x, ev.clientY - state.lastPointer.y);
        state.lastPointer = { x: ev.clientX, y: ev.clientY };
        renderer.scheduleRender();
      }
      return;
    }
    const pt = canvasPointFromEvent(ev);
    if (state.drawing) {
      applyPointerToolAt(pt, state.drawingSecondary, "move");
    } else if (hudCoords) {
      hudCoords.textContent = pt.inBounds ? `X: ${pt.x} Y: ${pt.y}` : "X: — Y: —";
    }
  });

  canvas.addEventListener("pointerup", (ev) => endPointerGesture(ev));
  canvas.addEventListener("pointercancel", () => endPointerGesture(null));
  canvas.addEventListener("lostpointercapture", () => endPointerGesture(null));

  canvas.addEventListener("wheel", (ev) => {
    if (!Number.isFinite(ev.deltaY) || ev.deltaY === 0) {
      return;
    }
    ev.preventDefault();
    const rect = canvas.getBoundingClientRect();
    const delta = ev.deltaY < 0 ? 1 : -1;
    renderer.setZoom(stepZoom(renderer.zoom, delta), ev.clientX - rect.left, ev.clientY - rect.top);
    updateViewportHud();
    renderer.scheduleRender();
  }, { passive: false });

  function isAnyDialogOpen() {
    return (
      (exportDialog instanceof HTMLDialogElement && exportDialog.open) ||
      (canvasSizeDialog instanceof HTMLDialogElement && canvasSizeDialog.open) ||
      (timelineTagDialog instanceof HTMLDialogElement && timelineTagDialog.open) ||
      (fileDialog instanceof HTMLDialogElement && fileDialog.open)
    );
  }

  function releaseSpacePan() {
    if (!state.spacePanHeld) {
      return;
    }
    const prevTool = state.spacePanPrevTool;
    state.spacePanHeld = false;
    state.spacePanDragged = false;
    state.spacePanPrevTool = null;
    if (state.panning) {
      state.panning = false;
      delete canvas.dataset.panning;
      state.lastPointer = null;
    }
    if (typeof prevTool === "string" && prevTool) {
      state.activeTool = prevTool;
      renderTools();
    }
  }

  document.addEventListener("keydown", (ev) => {
    const anyDialogOpen = isAnyDialogOpen();

    // Pillar 4/5 safety guarantee: Escape ALWAYS engages Instant Human Takeover Lock immediately,
    // even when focus is inside <input>, <select>, or <textarea>.
    if (ev.key === "Escape" && !ev.metaKey && !ev.ctrlKey && !ev.altKey) {
      releaseSpacePan();
      endPointerGesture(null);
      liveAgent.engageTakeover("escape_key");
      if (!anyDialogOpen) {
        ev.preventDefault();
      }
      return;
    }

    // Unified Human + Agent Undo / Redo & File Save/Open shortcuts
    if ((ev.metaKey || ev.ctrlKey) && !ev.altKey) {
      const lower = ev.key.toLowerCase();
      if (!anyDialogOpen && !(ev.target instanceof HTMLInputElement || ev.target instanceof HTMLTextAreaElement)) {
        if (!ev.shiftKey && lower === "z") {
          ev.preventDefault();
          undoUnified();
          return;
        }
        if ((ev.shiftKey && lower === "z") || (!ev.shiftKey && lower === "y")) {
          ev.preventDefault();
          redoUnified();
          return;
        }
      }
      if (!ev.shiftKey && lower === "s") {
        ev.preventDefault();
        openFileDialog("save");
        return;
      }
      if (!ev.shiftKey && lower === "o") {
        ev.preventDefault();
        openFileDialog("open");
        return;
      }
      if (anyDialogOpen) {
        return;
      }
      if (
        ev.target instanceof HTMLInputElement ||
        ev.target instanceof HTMLTextAreaElement ||
        ev.target instanceof HTMLSelectElement
      ) {
        return;
      }
      if (!ev.shiftKey && lower === "a") {
        ev.preventDefault();
        runSelectAll();
        return;
      }
      if (!ev.shiftKey && lower === "d") {
        ev.preventDefault();
        runClearSelection();
        return;
      }
      if (ev.shiftKey && lower === "i") {
        ev.preventDefault();
        runInvertSelection();
        return;
      }
    }
    if (ev.metaKey || ev.ctrlKey || ev.altKey) {
      return;
    }
    if (anyDialogOpen) {
      return;
    }
    if (
      ev.target instanceof HTMLSelectElement ||
      ev.target instanceof HTMLInputElement ||
      ev.target instanceof HTMLTextAreaElement
    ) {
      return;
    }
    const upper = ev.key.toUpperCase();
    const matched = TOOLS.find((t) => t.key === upper);
    if (matched) {
      if (state.spacePanHeld) {
        return;
      }
      if (state.drawing) {
        endPointerGesture(null);
      }
      state.activeTool = matched.id;
      renderTools();
      return;
    }
    if (upper === "X") {
      palette.swapColors();
    } else if (ev.key === "=" || ev.key === "+") {
      zoomAtViewportCenter(1);
    } else if (ev.key === "-") {
      zoomAtViewportCenter(-1);
    } else if (upper === "T") {
      renderer.setTileWrap(!renderer.tileWrap);
      updateViewportHud();
      renderer.scheduleRender();
    } else if (ev.key === " " && !(ev.target instanceof HTMLButtonElement)) {
      ev.preventDefault();
      if (ev.repeat || state.spacePanHeld || state.drawing || state.panning) {
        return;
      }
      state.spacePanHeld = true;
      state.spacePanDragged = false;
      state.spacePanPrevTool = state.activeTool;
      state.activeTool = "pan";
      renderTools();
    } else if (ev.key === "ArrowLeft" || ev.key === ",") {
      ev.preventDefault();
      if (state.drawing) {
        endPointerGesture(null);
      }
      timeline.stepPrev();
      refreshTimelinePlayhead();
    } else if (ev.key === "ArrowRight" || ev.key === ".") {
      ev.preventDefault();
      if (state.drawing) {
        endPointerGesture(null);
      }
      timeline.stepNext();
      refreshTimelinePlayhead();
    }
  });

  document.addEventListener("keyup", (ev) => {
    if (ev.key !== " " || !state.spacePanHeld) {
      return;
    }
    const dragged = state.spacePanDragged;
    releaseSpacePan();
    if (!dragged && !isAnyDialogOpen()) {
      togglePlayback();
    }
  });
  window.addEventListener("blur", releaseSpacePan);

  if (typeof globalThis.ResizeObserver === "function") {
    const ro = new globalThis.ResizeObserver(() => syncCanvasSize());
    ro.observe(canvas);
  }
  window.addEventListener("resize", syncCanvasSize);

  embeddedStudio = mountEmbeddedStudio({
    doc: document, tools: TOOLS, createIcon: createSvgIcon,
    getActiveTool: () => state.activeTool,
    onSelectTool: (id) => { if (state.drawing) endPointerGesture(null); state.activeTool = id; renderTools(); },
    onZoomStep: (delta) => zoomAtViewportCenter(delta),
    onZoomFit: () => { renderer.centerCanvas(); updateViewportHud(); renderer.scheduleRender(); },
    onUndo: () => { undoUnified(); },
    onRedo: () => { redoUnified(); },
    onToggleTakeover: () => (liveAgent.takeover.snapshot().active ? liveAgent.releaseTakeover("human") : liveAgent.engageTakeover("manual_lock")),
    onEmbeddedChange: () => syncCanvasSize(),
  });
  renderer.refreshThemePalette();
  renderTools();
  renderLayers();
  renderPalette();
  renderTimeline();
  renderTakeoverUi();
  renderAgentFeed();
  compositeActiveFrameToCanvas();
  syncCanvasSize();
  syncHistoryButtons();
  updateViewportHud();
  bootstrapDaemonSession().catch((err) => reportRpcError("bootstrap", err?.message || err));

  // Expose shell handle for PIX-14/PIX-15/PIX-34/PIX-40 hooks and deterministic verification
  globalThis.__owoPixelShell = Object.freeze({
    renderer,
    stream,
    state,
    palette,
    selection,
    timeline,
    procgen,
    exporter,
    liveAgent,
    history,
    resizeDocument,
    setCanvasDimensionLimits,
    undoUnified,
    redoUnified,
    saveProject,
    openProjectFromPath,
    openProjectFromBytes,
    bootstrapDaemonSession,
    setActiveDocId,
    timelineOps: Object.freeze({
      refreshTimelineView,
    }),
    layerOps: Object.freeze({
      addLayer,
      deleteLayer,
      moveLayer,
      setLayerLocked,
      setLayerVisible,
      setLayerOpacity,
      setLayerBlendMode,
      renameLayer,
      checkActiveLayerWritable,
      applyPointerToolAt,
      compositeActiveFrameToCanvas,
    }),
  });
}

if (typeof document !== "undefined") {
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", initEditorShell);
  } else {
    initEditorShell();
  }
}
