// One-click export dialogs & fail-closed path confinement validator for owo ui pixel.
// Supports OwO Engine (64x64/128x128 4/8-bit CLUT), 16x16 OwO Spec Buddy, OwO Mux Ambient (160x18),
// PNG/GIF/JSON sheets, and .aseprite.

import { MAX_CANVAS_DIM, MIN_CANVAS_DIM, validateCanvasDimensions } from "./viewport.js";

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
});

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

/** Validate and construct a pixel.export_workspace RPC request for any of the 5 export presets. */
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
    const size = opts.size === 128 ? 128 : 64;
    const clutBits = opts.clutBits === 8 ? 8 : 4;
    params.format = "png";
    params.width = size;
    params.height = size;
    params.clut_bits = clutBits;
    params.emit_clut_json = true;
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
  } else if (preset.id === "sprite_sheet" || preset.id === "aseprite") {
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
      params.format = "aseprite";
    }
    if (opts.width !== undefined || opts.height !== undefined) {
      const dim = validateCanvasDimensions(opts.width, opts.height);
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

/** Concurrency-safe export dialog controller backed by owo-pixeld transport. */
export class ExportDialogController {
  constructor(options) {
    const opts = options && typeof options === "object" ? options : {};
    this.docId = typeof opts.docId === "string" ? opts.docId : "doc-active";
    const rawW = Number.isFinite(opts.width) ? Math.trunc(opts.width) : 64;
    const rawH = Number.isFinite(opts.height) ? Math.trunc(opts.height) : 64;
    this.width = Math.max(MIN_CANVAS_DIM, Math.min(MAX_CANVAS_DIM, rawW));
    this.height = Math.max(MIN_CANVAS_DIM, Math.min(MAX_CANVAS_DIM, rawH));
    this.transport = typeof opts.transport === "function" ? opts.transport : null;
    this.inFlight = false;
  }

  /** Update active document dimensions targeted by non-square exports (fail closed). */
  setDimensions(width, height) {
    const check = validateCanvasDimensions(width, height);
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
    const req = buildExportRequest({ docId: this.docId, width: this.width, height: this.height, ...options });
    if (!req.ok) {
      return req;
    }

    this.inFlight = true;
    try {
      const caller = this._resolveTransport();
      if (!caller) {
        return { ok: true, mode: "local", rpc: req.rpc };
      }
      const response = await caller("/api/pixel/rpc", req.rpc);
      if (response && (response.ok === false || typeof response.error === "string")) {
        return { ok: false, error: response.error || "daemon rejected export_workspace", response };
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
