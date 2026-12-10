// Seeded pure-integer toroidal noise & 8-biome CLUT generator panel controller.
// Mirrors crates/owo-pixel-procgen/src/presets.rs (.rock .. .foliage) with live DirtyRect previews.

import { MAX_CANVAS_DIM, MIN_CANVAS_DIM, normalizeCanvasLimits, validateCanvasDimensions } from "./viewport.js";

export const BIOME_PRESETS = Object.freeze([
  {
    id: "rock",
    dotId: ".rock",
    label: "Rock (.rock)",
    alias: "red_rock_canyon",
    freq: 4,
    clut16: [
      [34, 21, 18], [50, 29, 23], [66, 37, 28], [82, 46, 33],
      [99, 55, 38], [116, 65, 44], [134, 76, 51], [150, 88, 58],
      [166, 100, 67], [181, 113, 77], [195, 127, 89], [207, 142, 103],
      [218, 158, 118], [228, 174, 136], [237, 192, 156], [246, 212, 180],
    ],
  },
  {
    id: "sand",
    dotId: ".sand",
    label: "Sand (.sand)",
    alias: "desert_dunes",
    freq: 4,
    clut16: [
      [92, 68, 38], [110, 83, 46], [128, 98, 55], [145, 113, 65],
      [161, 128, 76], [176, 142, 87], [190, 156, 98], [203, 169, 110],
      [214, 181, 123], [224, 193, 136], [232, 204, 150], [239, 214, 164],
      [244, 223, 178], [248, 232, 194], [252, 240, 210], [255, 248, 228],
    ],
  },
  {
    id: "mud",
    dotId: ".mud",
    label: "Mud (.mud)",
    alias: "alpine_mud_forest",
    freq: 8,
    clut16: [
      [24, 20, 14], [35, 28, 19], [47, 37, 24], [60, 46, 30],
      [72, 56, 36], [84, 65, 42], [96, 75, 48], [108, 85, 55],
      [118, 95, 62], [124, 105, 66], [112, 110, 62], [96, 112, 58],
      [84, 118, 56], [98, 132, 66], [122, 148, 82], [150, 168, 106],
    ],
  },
  {
    id: "snow",
    dotId: ".snow",
    label: "Snow (.snow)",
    alias: "glacier_ridge",
    freq: 4,
    clut16: [
      [108, 126, 154], [122, 140, 168], [136, 154, 180], [150, 168, 192],
      [164, 180, 204], [178, 192, 214], [190, 204, 224], [202, 214, 232],
      [213, 224, 238], [223, 232, 244], [231, 239, 248], [238, 244, 251],
      [244, 248, 253], [248, 251, 254], [252, 253, 255], [255, 255, 255],
    ],
  },
  {
    id: "ice",
    dotId: ".ice",
    label: "Ice (.ice)",
    alias: "ice",
    freq: 8,
    clut16: [
      [18, 42, 68], [26, 56, 88], [36, 72, 108], [46, 90, 128],
      [58, 108, 148], [72, 126, 166], [88, 144, 184], [106, 162, 200],
      [126, 178, 214], [146, 194, 226], [168, 208, 236], [188, 222, 244],
      [208, 234, 250], [226, 244, 253], [240, 250, 255], [250, 254, 255],
    ],
  },
  {
    id: "wood",
    dotId: ".wood",
    label: "Wood (.wood)",
    alias: "weathered_wood",
    freq: 4,
    clut16: [
      [34, 22, 14], [46, 30, 18], [58, 38, 23], [72, 47, 28],
      [86, 56, 34], [100, 66, 40], [114, 76, 46], [128, 86, 53],
      [142, 97, 60], [156, 108, 68], [168, 120, 76], [180, 132, 86],
      [192, 145, 97], [204, 158, 109], [216, 172, 123], [228, 188, 140],
    ],
  },
  {
    id: "brick",
    dotId: ".brick",
    label: "Brick (.brick)",
    alias: "cobblestone_masonry",
    freq: 8,
    clut16: [
      [42, 34, 32], [58, 46, 42], [74, 58, 52], [90, 62, 50],
      [108, 64, 48], [126, 68, 48], [142, 74, 50], [156, 82, 54],
      [168, 92, 60], [178, 104, 68], [186, 118, 78], [192, 134, 94],
      [198, 152, 114], [204, 170, 136], [212, 188, 160], [224, 208, 186],
    ],
  },
  {
    id: "foliage",
    dotId: ".foliage",
    label: "Foliage (.foliage)",
    alias: "retro_foliage",
    freq: 8,
    clut16: [
      [14, 28, 16], [20, 40, 22], [26, 54, 26], [34, 68, 30],
      [42, 84, 34], [52, 100, 38], [62, 116, 42], [74, 132, 46],
      [88, 148, 52], [104, 162, 58], [120, 176, 64], [138, 190, 72],
      [158, 204, 82], [178, 216, 96], [198, 228, 114], [218, 240, 138],
    ],
  },
]);

const BAYER_4X4 = Object.freeze([
  0, 8, 2, 10,
  12, 4, 14, 6,
  3, 11, 1, 9,
  15, 7, 13, 5,
]);

const PRESET_LOOKUP = new Map();
for (const p of BIOME_PRESETS) {
  PRESET_LOOKUP.set(p.id, p);
  PRESET_LOOKUP.set(p.dotId, p);
  PRESET_LOOKUP.set(p.alias, p);
}

/** Normalize a biome name (".rock", "rock", "red_rock_canyon") to canonical ID or null. */
export function normalizeBiomePreset(raw) {
  if (typeof raw !== "string") {
    return null;
  }
  const key = raw.trim().toLowerCase();
  const found = PRESET_LOOKUP.get(key);
  return found ? found.id : null;
}

/** Clamp a seed value to an unsigned 32-bit integer >= 0. */
export function normalizeSeed(raw) {
  const num = typeof raw === "string" ? Number(raw.trim()) : raw;
  if (typeof num !== "number" || !Number.isFinite(num) || num < 0) {
    return 0;
  }
  return Math.trunc(num) >>> 0;
}

/** Serialize and validate procgen parameters into a pixel.noise_generate RPC payload. */
export function serializeProcgenParams(input) {
  const opts = input && typeof input === "object" ? input : {};
  const preset = normalizeBiomePreset(opts.preset);
  if (!preset) {
    return { ok: false, error: `unknown biome preset: ${String(opts.preset)}` };
  }
  const seed = normalizeSeed(opts.seed);
  const clutBits = opts.clutBits === 8 || opts.clut_bits === 8 ? 8 : 4;
  const dither = opts.dither === "none" ? "none" : "bayer4x4";
  const width = Number.isInteger(opts.width) && opts.width >= MIN_CANVAS_DIM && opts.width <= MAX_CANVAS_DIM ? opts.width : 64;
  const height = Number.isInteger(opts.height) && opts.height >= MIN_CANVAS_DIM && opts.height <= MAX_CANVAS_DIM ? opts.height : 64;
  const docId = typeof opts.docId === "string" && opts.docId.trim() ? opts.docId.trim() : "doc-active";
  const layerId = Number.isInteger(opts.layerId) && opts.layerId >= 1 ? opts.layerId : 1;
  const frameId = Number.isInteger(opts.frameId) && opts.frameId >= 1 ? opts.frameId : 1;

  const params = {
    doc_id: docId,
    actor: "human",
    layer_id: layerId,
    frame_id: frameId,
    preset,
    seed,
    clut_bits: clutBits,
    dither,
    width,
    height,
  };
  return {
    ok: true,
    params,
    rpc: {
      method: "pixel.noise_generate",
      params,
    },
  };
}

function hashLattice2D(gx, gy, seed) {
  let h = (Math.imul(gx | 0, 0x27d4eb2d) ^ Math.imul(gy | 0, 0x165667b1) ^ (seed >>> 0)) >>> 0;
  h ^= h >>> 15;
  h = Math.imul(h, 0x85ebca6b) >>> 0;
  h ^= h >>> 13;
  h = Math.imul(h, 0xc2b2ae35) >>> 0;
  h ^= h >>> 16;
  return h & 0xff;
}

/** Pure-integer toroidal bilinear value noise in [0, 255]. */
function toroidalValueNoise(x, y, width, height, periodX, periodY, seed) {
  const scaledX = (x * periodX) << 8;
  const scaledY = (y * periodY) << 8;
  const fx = ((scaledX / width) | 0);
  const fy = ((scaledY / height) | 0);
  const x0 = (fx >> 8) % periodX;
  const y0 = (fy >> 8) % periodY;
  const x1 = (x0 + 1) % periodX;
  const y1 = (y0 + 1) % periodY;
  const tx = fx & 0xff;
  const ty = fy & 0xff;

  const v00 = hashLattice2D(x0, y0, seed);
  const v10 = hashLattice2D(x1, y0, seed);
  const v01 = hashLattice2D(x0, y1, seed);
  const v11 = hashLattice2D(x1, y1, seed);

  const top = (v00 * (256 - tx) + v10 * tx) >> 8;
  const bot = (v01 * (256 - tx) + v11 * tx) >> 8;
  return (top * (256 - ty) + bot * ty) >> 8;
}

/** Build a deterministic 16-color (4-bit) or 256-color (8-bit) RGBA CLUT for a biome preset. */
export function buildBiomeClut(rawPreset, clutBits = 4) {
  const preset = normalizeBiomePreset(rawPreset);
  if (!preset) {
    throw new Error(`unknown biome preset: ${String(rawPreset)}`);
  }
  const spec = PRESET_LOOKUP.get(preset);
  const stops = spec.clut16;
  if (clutBits !== 8) {
    return stops.map((c) => [c[0], c[1], c[2], 255]);
  }
  const clut = [];
  for (let v = 0; v < 256; v += 1) {
    const scaled = v * 15;
    const lo = Math.min(14, (scaled / 255) | 0);
    const frac = scaled - lo * 255;
    const c0 = stops[lo];
    const c1 = stops[lo + 1];
    clut.push([
      (c0[0] + (((c1[0] - c0[0]) * frac) / 255)) | 0,
      (c0[1] + (((c1[1] - c0[1]) * frac) / 255)) | 0,
      (c0[2] + (((c1[2] - c0[2]) * frac) / 255)) | 0,
      255,
    ]);
  }
  return clut;
}

/** Generate a deterministic pure-integer toroidal biome RGBA preview buffer. */
export function generateToroidalPreview(input) {
  const ser = serializeProcgenParams(input);
  if (!ser.ok) {
    throw new Error(ser.error);
  }
  const { preset, seed, clut_bits: clutBits, dither, width, height } = ser.params;
  const spec = PRESET_LOOKUP.get(preset);
  const clut = buildBiomeClut(preset, clutBits);
  const rgba = new Uint8ClampedArray(width * height * 4);
  const basePeriodX = Math.max(1, Math.min(spec.freq, width));
  const basePeriodY = Math.max(1, Math.min(spec.freq, height));
  const detailPeriodX = Math.max(1, Math.min(basePeriodX * 2, width));
  const detailPeriodY = Math.max(1, Math.min(basePeriodY * 2, height));

  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      let n1 = toroidalValueNoise(x, y, width, height, basePeriodX, basePeriodY, seed);
      let n2 = toroidalValueNoise(x, y, width, height, detailPeriodX, detailPeriodY, (seed ^ 0x9e3779b9) >>> 0);
      let v = ((n1 * 3 + n2) >> 2) & 0xff;

      // Subtle biome-specific structural patterns using pure integer ops
      if (preset === "brick") {
        const row = (y >> 3) & 1;
        const mortarY = (y & 7) === 0;
        const mortarX = (((x + (row << 3)) & 15) === 0);
        if (mortarY || mortarX) {
          v = (v >> 2);
        }
      } else if (preset === "wood") {
        const grain = toroidalValueNoise(x, y, width, height, Math.min(2, width), detailPeriodY * 2, (seed ^ 0x517cc1b7) >>> 0);
        v = ((v + grain * 2) / 3) | 0;
      } else if (preset === "rock") {
        const strata = toroidalValueNoise(x, y, width, height, Math.min(2, width), basePeriodY * 2, (seed ^ 0x1337beef) >>> 0);
        v = ((v + strata) >> 1);
      }

      if (dither === "bayer4x4") {
        const b = BAYER_4X4[((y & 3) << 2) | (x & 3)];
        const bias = clutBits === 4 ? (b - 8) : ((b - 8) >> 2);
        v = Math.max(0, Math.min(255, v + bias));
      }

      const off = (y * width + x) * 4;
      const c = clutBits === 4 ? clut[(v >> 4) & 0x0f] : clut[v & 0xff];
      rgba[off] = c[0];
      rgba[off + 1] = c[1];
      rgba[off + 2] = c[2];
      rgba[off + 3] = 255;
    }
  }

  return { rgba, clut, width, height, preset, seed, clutBits, dither };
}

/** Stateful procgen panel controller emitting live DirtyRect previews and daemon RPCs. */
export class ProcgenPanelController {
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
    this.onPreview = typeof opts.onPreview === "function" ? opts.onPreview : null;
    this.transport = typeof opts.transport === "function" ? opts.transport : null;

    this.state = {
      preset: "rock",
      seed: 1337,
      clutBits: 4,
      dither: "bayer4x4",
    };
    this.inFlight = false;
  }

  setDimensionLimits(maxWidth, maxHeight) {
    const limits = normalizeCanvasLimits({ maxWidth, maxHeight });
    this.maxWidth = limits.maxWidth;
    this.maxHeight = limits.maxHeight;
    return limits;
  }

  /** Update target canvas dimensions in 8..=activeMax (fail closed). */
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

  preview(partial) {
    const merged = {
      docId: this.docId,
      width: this.width,
      height: this.height,
      ...this.state,
      ...(partial && typeof partial === "object" ? partial : {}),
    };
    const ser = serializeProcgenParams(merged);
    if (!ser.ok) {
      return { ok: false, error: ser.error };
    }
    this.state.preset = ser.params.preset;
    this.state.seed = ser.params.seed;
    this.state.clutBits = ser.params.clut_bits;
    this.state.dither = ser.params.dither;

    const generated = generateToroidalPreview({
      preset: this.state.preset,
      seed: this.state.seed,
      clutBits: this.state.clutBits,
      dither: this.state.dither,
      width: this.width,
      height: this.height,
    });
    const dirtyRect = { x: 0, y: 0, w: this.width, h: this.height };

    // Deliver local preview directly without advancing daemon DirtyRectStreamClient.lastSeq.
    if (this.onPreview) {
      this.onPreview(dirtyRect, generated.rgba, ser.params);
    }

    return {
      ok: true,
      params: ser.params,
      dirtyRect,
      rgba: generated.rgba,
      clut: generated.clut,
    };
  }

  async applyToDaemon(target = {}) {
    if (this.inFlight) {
      return { ok: false, busy: true, error: "noise generation already in progress" };
    }
    const ser = serializeProcgenParams({
      docId: this.docId,
      width: this.width,
      height: this.height,
      layerId: target.layerId,
      frameId: target.frameId,
      ...this.state,
    });
    if (!ser.ok) {
      return { ok: false, error: ser.error };
    }
    this.inFlight = true;
    try {
      const caller = this._resolveTransport();
      if (!caller) {
        return { ok: true, mode: "local", rpc: ser.rpc };
      }
      const response = await caller("/api/pixel/rpc", ser.rpc);
      if (response && (response.ok === false || typeof response.error === "string")) {
        return { ok: false, error: response.error || "daemon rejected noise_generate", response };
      }
      return { ok: true, mode: "daemon", rpc: ser.rpc, response };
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
