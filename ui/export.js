// One-click export dialogs, fail-closed path confinement validator, and zero-WASM standalone
// browser exporter for owo ui pixel.
// Supports OwO Engine (64x64/128x128 4/8-bit CLUT), 16x16 OwO Spec Buddy, OwO Mux Ambient (160x18),
// PNG/GIF/JSON sheets, .aseprite, and native .opix.

import { MIN_CANVAS_DIM, normalizeCanvasLimits, validateCanvasDimensions } from "./viewport.js";

export const AMBIENT_DEFAULT_WIDTH = 160;
export const AMBIENT_DEFAULT_HEIGHT = 18;
export const AMBIENT_MIN_WIDTH = 1;
export const AMBIENT_MIN_HEIGHT = 1;
export const AMBIENT_MAX_WIDTH = 256;
export const AMBIENT_MAX_HEIGHT = 64;
export const AMBIENT_DEFAULT_FPS = 24;
export const AMBIENT_DEFAULT_FRAME_DURATION_MS = 41;
export const AMBIENT_MIN_FPS = 1;
export const AMBIENT_MAX_FPS = 60;

/** Fail-closed OwO Mux ambient sliver dimension validator (1..=256 x 1..=64). */
export function validateAmbientDimensions(width, height) {
  if (!Number.isInteger(width) || !Number.isInteger(height)) {
    return { ok: false, error: "ambient dimensions must be integers" };
  }
  if (
    width < AMBIENT_MIN_WIDTH ||
    width > AMBIENT_MAX_WIDTH ||
    height < AMBIENT_MIN_HEIGHT ||
    height > AMBIENT_MAX_HEIGHT
  ) {
    return {
      ok: false,
      error: `ambient dimensions must be ${AMBIENT_MIN_WIDTH}..=${AMBIENT_MAX_WIDTH} x ${AMBIENT_MIN_HEIGHT}..=${AMBIENT_MAX_HEIGHT}`,
    };
  }
  return { ok: true, width, height };
}

export const EXPORT_PRESETS = Object.freeze({
  owo_engine_clut: Object.freeze({
    id: "owo_engine_clut",
    label: "OwO Engine CLUT",
    defaultPath: "exports/owo_engine_64.png",
    allowedSizes: Object.freeze([64, 128]),
    allowedClutBits: Object.freeze([4, 8]),
    format: "png",
  }),
  owo_buddy: Object.freeze({
    id: "owo_buddy",
    label: "16x16 OwO Spec Buddy",
    defaultPath: "exports/owo_buddy_16x16.png",
    width: 16,
    height: 16,
    maxOpaqueColors: 2,
    poses: 4,
    framesPerPose: 8,
    format: "png",
  }),
  owo_mux_ambient: Object.freeze({
    id: "owo_mux_ambient",
    label: "OwO Mux Ambient (160×18 · 24 FPS)",
    defaultPath: "exports/custom_ambient.json",
    defaultWidth: AMBIENT_DEFAULT_WIDTH,
    defaultHeight: AMBIENT_DEFAULT_HEIGHT,
    maxWidth: AMBIENT_MAX_WIDTH,
    maxHeight: AMBIENT_MAX_HEIGHT,
    defaultFps: AMBIENT_DEFAULT_FPS,
    defaultFrameDurationMs: AMBIENT_DEFAULT_FRAME_DURATION_MS,
    format: "owo_mux_ambient",
  }),
  sprite_sheet: Object.freeze({
    id: "sprite_sheet",
    label: "Sprite Sheet (PNG / GIF / JSON)",
    defaultPath: "exports/spritesheet.png",
    allowedFormats: Object.freeze(["png", "gif", "json"]),
  }),
  aseprite: Object.freeze({
    id: "aseprite",
    label: "Aseprite (.aseprite)",
    defaultPath: "exports/project.aseprite",
    format: "aseprite",
  }),
  opix: Object.freeze({
    id: "opix",
    label: "OwO Pixel Project (.opix)",
    defaultPath: "exports/project.opix",
    format: "opix",
  }),
});

/** Compute the canonical default workspace-relative path for a preset + size/format selection. */
export function defaultExportPathForPreset(presetId, options = {}) {
  const opts = options && typeof options === "object" ? options : {};
  if (presetId === "owo_engine_clut") {
    const size = opts.size === 128 || opts.size === "128" ? 128 : 64;
    return `exports/owo_engine_${size}.png`;
  }
  if (presetId === "sprite_sheet") {
    const rawFmt = typeof opts.format === "string" ? opts.format.toLowerCase() : "png";
    const fmt = EXPORT_PRESETS.sprite_sheet.allowedFormats.includes(rawFmt) ? rawFmt : "png";
    return `exports/spritesheet.${fmt}`;
  }
  const preset = Object.prototype.hasOwnProperty.call(EXPORT_PRESETS, presetId)
    ? EXPORT_PRESETS[presetId]
    : null;
  return preset ? preset.defaultPath : "exports/project.opix";
}

/** Fail-closed workspace export path validator (rejects traversal, NUL, control chars, absolute paths). */
export function validateWorkspaceExportPath(rawPath) {
  if (typeof rawPath !== "string") {
    return { ok: false, error: "export path must be a string" };
  }
  const trimmed = rawPath.trim();
  if (!trimmed || trimmed.length > 256) {
    return { ok: false, error: "export path must be 1..256 characters" };
  }
  if (/[\x00-\x1f\x7f]/.test(trimmed)) {
    return { ok: false, error: "export path contains disallowed control or NUL characters" };
  }
  if (trimmed.startsWith("/") || trimmed.startsWith("\\") || /^[a-zA-Z]:/.test(trimmed)) {
    return { ok: false, error: "workspace export path must be relative to workspace root" };
  }
  if (trimmed.endsWith("/") || trimmed.endsWith("\\")) {
    return { ok: false, error: "export path must name a file, not a directory" };
  }
  const segments = trimmed.split(/[\\/]+/);
  for (const seg of segments) {
    if (seg === ".." || seg === "." || seg === "") {
      return { ok: false, error: "export path must not contain '.' or '..' traversal segments" };
    }
  }
  return { ok: true, path: trimmed };
}

/** Extract a human-readable error string from any daemon JSON-RPC response, or null on success. */
export function extractDaemonError(response) {
  if (!response || typeof response !== "object" || Array.isArray(response)) {
    return "invalid daemon response";
  }
  if (response.error !== undefined && response.error !== null) {
    if (typeof response.error === "string") {
      return response.error.trim() || "daemon rejected export_workspace";
    }
    if (typeof response.error === "object") {
      const code = typeof response.error.code === "string" ? response.error.code.trim() : "";
      const message = typeof response.error.message === "string" ? response.error.message.trim() : "";
      if (code && message) {
        return `${code}: ${message}`;
      }
      if (message || code) {
        return message || code;
      }
      return "daemon rejected export_workspace";
    }
    return String(response.error);
  }
  if (response.ok === false) {
    return "daemon rejected export_workspace";
  }
  return null;
}

/** Validate and construct a pixel.export_workspace RPC request for any of the 6 export presets. */
export function buildExportRequest(options) {
  const opts = options && typeof options === "object" ? options : {};
  const presetId = typeof opts.presetId === "string" ? opts.presetId : "";
  const preset = Object.prototype.hasOwnProperty.call(EXPORT_PRESETS, presetId)
    ? EXPORT_PRESETS[presetId]
    : null;
  if (!preset) {
    return { ok: false, error: `unknown export preset: ${presetId}` };
  }

  const pathCheck = validateWorkspaceExportPath(opts.path ?? preset.defaultPath);
  if (!pathCheck.ok) {
    return pathCheck;
  }

  const docId = typeof opts.docId === "string" && opts.docId.trim() ? opts.docId.trim() : "doc-active";
  const params = {
    doc_id: docId,
    actor: "human",
    preset: preset.id,
    path: pathCheck.path,
  };

  if (preset.id === "owo_engine_clut") {
    const size = opts.size === undefined ? 64 : opts.size;
    if (!Number.isInteger(size) || !preset.allowedSizes.includes(size)) {
      return { ok: false, error: "owo_engine_clut size must be 64 or 128" };
    }
    const clutBits = opts.clutBits === undefined ? 4 : opts.clutBits;
    if (!Number.isInteger(clutBits) || !preset.allowedClutBits.includes(clutBits)) {
      return { ok: false, error: "owo_engine_clut clutBits must be 4 or 8" };
    }
    params.format = "png";
    params.width = size;
    params.height = size;
    params.clut_bits = clutBits;
    params.emit_clut_json = opts.emitClutJson !== false;
  } else if (preset.id === "owo_buddy") {
    params.format = "png";
    params.width = 16;
    params.height = 16;
    params.max_opaque_colors = 2;
    params.poses = 4;
    params.frames_per_pose = 8;
  } else if (preset.id === "owo_mux_ambient") {
    const lowerPath = pathCheck.path.toLowerCase();
    if (!lowerPath.endsWith(".json") && !lowerPath.endsWith(".png")) {
      return { ok: false, error: "owo_mux_ambient export path must end with '.json' or '.png'" };
    }
    const w = opts.width !== undefined ? opts.width : AMBIENT_DEFAULT_WIDTH;
    const h = opts.height !== undefined ? opts.height : AMBIENT_DEFAULT_HEIGHT;
    const dim = validateAmbientDimensions(w, h);
    if (!dim.ok) {
      return dim;
    }
    const fps = opts.fps !== undefined ? opts.fps : AMBIENT_DEFAULT_FPS;
    if (!Number.isInteger(fps) || fps < AMBIENT_MIN_FPS || fps > AMBIENT_MAX_FPS) {
      return {
        ok: false,
        error: `ambient fps must be an integer in ${AMBIENT_MIN_FPS}..=${AMBIENT_MAX_FPS}`,
      };
    }
    if (opts.id !== undefined) {
      if (typeof opts.id !== "string" || !/^[a-z0-9][a-z0-9_-]{0,63}$/.test(opts.id.trim())) {
        return { ok: false, error: "ambient id must be 1..=64 ASCII [a-z0-9_-] starting with [a-z0-9]" };
      }
      params.id = opts.id.trim();
    }
    if (opts.label !== undefined) {
      if (
        typeof opts.label !== "string" ||
        !opts.label.trim() ||
        opts.label.trim().length > 128 ||
        /[\x00-\x1f\x7f]/.test(opts.label)
      ) {
        return { ok: false, error: "ambient label must be 1..=128 printable characters" };
      }
      params.label = opts.label.trim();
    }
    params.format = "owo_mux_ambient";
    params.fps = fps;
    params.loop = opts.loop !== false;
    params.gif_preview = Boolean(opts.gifPreview);
    params.width = dim.width;
    params.height = dim.height;
    if (typeof opts.tag === "string" && opts.tag.trim()) {
      params.tag = opts.tag.trim();
    }
  } else if (preset.id === "sprite_sheet" || preset.id === "aseprite" || preset.id === "opix") {
    if (preset.id === "sprite_sheet") {
      const fmt = typeof opts.format === "string" ? opts.format.toLowerCase() : "png";
      if (!preset.allowedFormats.includes(fmt)) {
        return { ok: false, error: `unsupported sprite sheet format: ${fmt}` };
      }
      params.format = fmt;
      if (typeof opts.tag === "string" && opts.tag.trim()) {
        params.tag = opts.tag.trim();
      }
    } else {
      params.format = preset.format;
    }
    if (opts.width !== undefined || opts.height !== undefined) {
      const dim = validateCanvasDimensions(opts.width, opts.height, {
        maxWidth: opts.maxWidth,
        maxHeight: opts.maxHeight,
      });
      if (!dim.ok) {
        return dim;
      }
      params.width = dim.width;
      params.height = dim.height;
    }
  }

  return {
    ok: true,
    rpc: {
      method: "pixel.export_workspace",
      params,
    },
  };
}

function basenameOfPath(rawPath) {
  const parts = String(rawPath || "").split(/[\\/]+/).filter(Boolean);
  return parts.length > 0 ? parts[parts.length - 1] : "export.png";
}

function replaceExtension(filename, nextExt) {
  const idx = filename.lastIndexOf(".");
  const stem = idx > 0 ? filename.slice(0, idx) : filename;
  return `${stem}.${nextExt}`;
}

/** Trigger a real browser file download using Blob + URL.createObjectURL + <a download>. */
export function triggerBrowserDownload(blob, filename, env = {}) {
  const doc = env.document || (typeof globalThis.document === "object" ? globalThis.document : null);
  const urlApi = env.URL || (typeof globalThis.URL === "function" || typeof globalThis.URL === "object" ? globalThis.URL : null);
  if (!doc || typeof doc.createElement !== "function" || !urlApi || typeof urlApi.createObjectURL !== "function") {
    return { ok: false, error: "browser download API unavailable in this environment" };
  }
  const objectUrl = urlApi.createObjectURL(blob);
  const anchor = doc.createElement("a");
  anchor.href = objectUrl;
  anchor.download = filename;
  if (doc.body && typeof doc.body.appendChild === "function") {
    doc.body.appendChild(anchor);
  }
  if (typeof anchor.click === "function") {
    anchor.click();
  }
  if (anchor.parentNode && typeof anchor.parentNode.removeChild === "function") {
    anchor.parentNode.removeChild(anchor);
  }
  if (typeof urlApi.revokeObjectURL === "function") {
    const revoke = () => urlApi.revokeObjectURL(objectUrl);
    if (typeof env.scheduleRevoke === "function") {
      env.scheduleRevoke(revoke);
    } else if (typeof globalThis.setTimeout === "function") {
      globalThis.setTimeout(revoke, 1000);
    } else {
      revoke();
    }
  }
  return { ok: true, filename, objectUrl };
}

async function renderStripToPngBlob(frames, width, height, env = {}) {
  const doc = env.document || (typeof globalThis.document === "object" ? globalThis.document : null);
  if (!doc || typeof doc.createElement !== "function") {
    throw new Error("Canvas2D document unavailable for standalone PNG export");
  }
  const count = frames.length;
  const sheetW = width * count;
  const sheetH = height;
  const canvas = doc.createElement("canvas");
  canvas.width = sheetW;
  canvas.height = sheetH;
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    throw new Error("Canvas2D 2d context unavailable");
  }
  ctx.imageSmoothingEnabled = false;
  for (let i = 0; i < count; i += 1) {
    const rgba = frames[i].rgba;
    const imgData =
      typeof ctx.createImageData === "function"
        ? ctx.createImageData(width, height)
        : new ImageData(width, height);
    imgData.data.set(rgba);
    ctx.putImageData(imgData, i * width, 0);
  }
  return new Promise((resolve, reject) => {
    if (typeof canvas.toBlob !== "function") {
      reject(new Error("Canvas2D toBlob unavailable"));
      return;
    }
    canvas.toBlob((blob) => {
      if (!blob) {
        reject(new Error("Canvas2D toBlob returned null"));
        return;
      }
      resolve(blob);
    }, "image/png");
  });
}

/**
 * Perform a real standalone browser export (zero WASM, strict CSP) using Canvas2D toBlob +
 * URL.createObjectURL + <a download> for browser-supported formats (PNG strip, JSON atlas,
 * OwO Mux Ambient JSON+PNG), or return an honest daemon-required error for daemon-only binary
 * formats (.opix, .aseprite, .gif, owo_engine_clut, owo_buddy).
 */
export async function exportStandaloneBrowser(params, hooks = {}) {
  const preset = params.preset || "";
  const format = params.format || "";
  const isBrowserPng = format === "png" && preset !== "owo_engine_clut" && preset !== "owo_buddy";
  const isBrowserJson = format === "json";
  const isBrowserAmbient = format === "owo_mux_ambient";

  if (!isBrowserPng && !isBrowserJson && !isBrowserAmbient) {
    const label = preset && preset !== format ? `${preset} (${format})` : format || preset || "unknown";
    return {
      ok: false,
      daemonRequired: true,
      error: `${label} export requires the owo-pixeld daemon (launch via 'owo ui pixel')`,
    };
  }
  if (isBrowserAmbient && params.gif_preview) {
    return {
      ok: false,
      daemonRequired: true,
      error: "owo_mux_ambient gif_preview requires the owo-pixeld daemon (launch via 'owo ui pixel')",
    };
  }

  const getFrames = typeof hooks.getFrames === "function" ? hooks.getFrames : null;
  if (!getFrames) {
    return {
      ok: false,
      error: "standalone browser exporter missing frame source",
    };
  }
  const source = getFrames(params);
  if (source && source.ok === false) {
    return { ok: false, error: source.error || "failed to resolve export frames" };
  }
  if (!source || !Array.isArray(source.frames) || source.frames.length === 0) {
    return { ok: false, error: "no frames available to export" };
  }
  const { width, height, frames } = source;
  const baseName = basenameOfPath(params.path);
  const BlobCtor = hooks.Blob || globalThis.Blob;
  const downloader = typeof hooks.download === "function" ? hooks.download : (b, f) => triggerBrowserDownload(b, f, hooks);

  try {
    // Render PNG strip before triggering any download so a render failure never leaves orphaned JSON.
    const pngBlob = await renderStripToPngBlob(frames, width, height, hooks);
    const downloaded = [];
    if (isBrowserPng) {
      const pngName = baseName.toLowerCase().endsWith(".png") ? baseName : replaceExtension(baseName, "png");
      const dl = downloader(pngBlob, pngName);
      if (!dl.ok) {
        return dl;
      }
      downloaded.push(pngName);
    } else {
      const jsonName = baseName.toLowerCase().endsWith(".json") ? baseName : replaceExtension(baseName, "json");
      const pngName = replaceExtension(jsonName, "png");
      const stem = jsonName.replace(/\.json$/i, "");
      const payload = isBrowserJson
        ? {
            frames: frames.map((f, idx) => ({
              filename: `${stem} ${idx}.opix`,
              frame: { x: idx * width, y: 0, w: width, h: height },
              rotated: false,
              trimmed: false,
              spriteSourceSize: { x: 0, y: 0, w: width, h: height },
              sourceSize: { w: width, h: height },
              duration: f.durationMs || 100,
            })),
            meta: {
              app: "owo-pixel",
              image: pngName,
              format: "RGBA8888",
              size: { w: width * frames.length, h: height },
              scale: "1",
            },
          }
        : {
            schema_version: 1,
            id: params.id || stem.toLowerCase(),
            label: params.label || params.id || stem.toLowerCase(),
            width,
            height,
            sheet_width: width * frames.length,
            sheet_height: height,
            fps: params.fps || AMBIENT_DEFAULT_FPS,
            frame_count: frames.length,
            frame_durations_ms: frames.map((f) => f.durationMs || AMBIENT_DEFAULT_FRAME_DURATION_MS),
            loop: params.loop !== false,
            sheet_png: pngName,
          };
      const jsonBlob = new BlobCtor([JSON.stringify(payload, null, 2)], { type: "application/json" });
      const dlJson = downloader(jsonBlob, jsonName);
      if (!dlJson.ok) {
        return dlJson;
      }
      downloaded.push(jsonName);
      const dlPng = downloader(pngBlob, pngName);
      if (!dlPng.ok) {
        return dlPng;
      }
      downloaded.push(pngName);
    }
    return {
      ok: true,
      mode: "browser_download",
      filenames: downloaded,
      rpc: { method: "pixel.export_workspace", params },
    };
  } catch (err) {
    return { ok: false, error: err instanceof Error ? err.message : String(err) };
  }
}

/** Concurrency-safe export dialog controller backed by owo-pixeld transport or standalone browser download. */
export class ExportDialogController {
  constructor(options) {
    const opts = options && typeof options === "object" ? options : {};
    this.docId = typeof opts.docId === "string" ? opts.docId : "doc-active";
    const limits = normalizeCanvasLimits(opts);
    this.maxWidth = limits.maxWidth;
    this.maxHeight = limits.maxHeight;
    const rawW = Number.isFinite(opts.width) ? Math.trunc(opts.width) : 64;
    const rawH = Number.isFinite(opts.height) ? Math.trunc(opts.height) : 64;
    this.width = Math.max(MIN_CANVAS_DIM, Math.min(this.maxWidth, rawW));
    this.height = Math.max(MIN_CANVAS_DIM, Math.min(this.maxHeight, rawH));
    this.transport = typeof opts.transport === "function" ? opts.transport : null;
    this.localExporter = typeof opts.localExporter === "function" ? opts.localExporter : null;
    this.inFlight = false;
  }

  setDimensionLimits(maxWidth, maxHeight) {
    const limits = normalizeCanvasLimits({ maxWidth, maxHeight });
    this.maxWidth = limits.maxWidth;
    this.maxHeight = limits.maxHeight;
    return limits;
  }

  /** Update active document dimensions targeted by non-square exports (fail closed). */
  setDimensions(width, height, limits = null) {
    const check = validateCanvasDimensions(width, height, {
      maxWidth: limits?.maxWidth ?? this.maxWidth,
      maxHeight: limits?.maxHeight ?? this.maxHeight,
    });
    if (!check.ok) {
      return check;
    }
    this.width = check.width;
    this.height = check.height;
    return { ok: true, width: this.width, height: this.height };
  }

  async export(options) {
    if (this.inFlight) {
      return { ok: false, busy: true, error: "export already in progress" };
    }
    const req = buildExportRequest({
      docId: this.docId,
      width: this.width,
      height: this.height,
      maxWidth: this.maxWidth,
      maxHeight: this.maxHeight,
      ...options,
    });
    if (!req.ok) {
      return req;
    }

    this.inFlight = true;
    try {
      const caller = this._resolveTransport();
      if (!caller) {
        if (this.localExporter) {
          return await this.localExporter(req.rpc.params, req.rpc);
        }
        if (typeof globalThis.document === "object" && globalThis.document !== null) {
          return {
            ok: false,
            daemonRequired: true,
            error: "Export requires the owo-pixeld daemon or a configured standalone browser exporter",
          };
        }
        return { ok: true, mode: "dry_run", rpc: req.rpc };
      }
      const response = await caller("/api/pixel/rpc", req.rpc);
      const daemonError = extractDaemonError(response);
      if (daemonError !== null) {
        return { ok: false, error: daemonError, response };
      }
      return { ok: true, mode: "daemon", rpc: req.rpc, response };
    } catch (err) {
      return { ok: false, error: err instanceof Error ? err.message : String(err) };
    } finally {
      this.inFlight = false;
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
}
