// Palette state, strict hex/RGBA validation, non-destructive Eyedropper,
// FG/BG color state, swatch CRUD, and owo-pixeld palette_get/palette_set sync.

export const MIN_PALETTE_SIZE = 1;
export const MAX_PALETTE_SIZE = 256;

// Default 16-color OwO Brass / PS1-ready CLUT palette
export const DEFAULT_PALETTE = Object.freeze([
  Object.freeze([16, 17, 19, 255]),
  Object.freeze([38, 41, 48, 255]),
  Object.freeze([94, 94, 94, 255]),
  Object.freeze([236, 234, 228, 255]),
  Object.freeze([200, 168, 107, 255]),
  Object.freeze([222, 192, 132, 255]),
  Object.freeze([141, 180, 255, 255]),
  Object.freeze([124, 92, 255, 255]),
  Object.freeze([57, 197, 207, 255]),
  Object.freeze([86, 211, 100, 255]),
  Object.freeze([227, 179, 65, 255]),
  Object.freeze([255, 106, 92, 255]),
  Object.freeze([184, 92, 56, 255]),
  Object.freeze([107, 142, 78, 255]),
  Object.freeze([65, 96, 140, 255]),
  Object.freeze([40, 42, 92, 255]),
]);

export function rgbaToHex(rgba) {
  if (!rgba || rgba.length < 3) {
    return "#000000";
  }
  return (
    "#" +
    [rgba[0], rgba[1], rgba[2]]
      .map((c) => (c & 255).toString(16).padStart(2, "0"))
      .join("")
      .toUpperCase()
  );
}

/** Validate a 4-channel integer RGBA array/typed-array in [0..=255]; returns null on invalid input. */
export function normalizeRgba(input) {
  if (!input || typeof input !== "object" || input.length !== 4) {
    return null;
  }
  const out = [0, 0, 0, 0];
  for (let i = 0; i < 4; i += 1) {
    const v = input[i];
    if (typeof v !== "number" || !Number.isInteger(v) || v < 0 || v > 255) {
      return null;
    }
    out[i] = v;
  }
  return out;
}

/** Parse strict #RGB / RGB / #RRGGBB / RRGGBB hex strings into [r, g, b, 255]; returns null on invalid input. */
export function parseHexColor(raw) {
  if (typeof raw !== "string") {
    return null;
  }
  const trimmed = raw.trim();
  const body = trimmed.startsWith("#") ? trimmed.slice(1) : trimmed;
  if (/^[0-9a-fA-F]{3}$/.test(body)) {
    const r = parseInt(body[0] + body[0], 16);
    const g = parseInt(body[1] + body[1], 16);
    const b = parseInt(body[2] + body[2], 16);
    return [r, g, b, 255];
  }
  if (/^[0-9a-fA-F]{6}$/.test(body)) {
    const r = parseInt(body.slice(0, 2), 16);
    const g = parseInt(body.slice(2, 4), 16);
    const b = parseInt(body.slice(4, 6), 16);
    return [r, g, b, 255];
  }
  return null;
}

function parseColorInput(input) {
  return typeof input === "string" ? parseHexColor(input) : normalizeRgba(input);
}

export class PaletteController {
  constructor(options = {}) {
    const opts = options && typeof options === "object" ? options : {};
    this.docId = typeof opts.docId === "string" && opts.docId.trim() ? opts.docId.trim() : "doc-active";
    this.transport = typeof opts.transport === "function" ? opts.transport : null;
    this.onChange = typeof opts.onChange === "function" ? opts.onChange : null;

    this.palette = DEFAULT_PALETTE.map((c) => c.slice());
    this.activeColorIndex = 4; // OwO Brass
    this.secondaryColorIndex = 0;
    this.maxPaletteSize = MAX_PALETTE_SIZE;
    this._syncGen = 0;
  }

  _clampIndices() {
    const maxIdx = Math.max(0, this.palette.length - 1);
    if (!Number.isInteger(this.activeColorIndex) || this.activeColorIndex < 0) {
      this.activeColorIndex = 0;
    } else if (this.activeColorIndex > maxIdx) {
      this.activeColorIndex = maxIdx;
    }
    if (!Number.isInteger(this.secondaryColorIndex) || this.secondaryColorIndex < 0) {
      this.secondaryColorIndex = 0;
    } else if (this.secondaryColorIndex > maxIdx) {
      this.secondaryColorIndex = maxIdx;
    }
  }

  _emitChange() {
    if (this.onChange) {
      this.onChange();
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

  async _pushPaletteEntry(index, rgba) {
    const caller = this._resolveTransport();
    const rpc = {
      method: "pixel.palette_set",
      params: {
        doc_id: this.docId,
        actor: "human",
        index,
        rgba: rgba.slice(),
      },
    };
    if (!caller) {
      return { ok: true, mode: "local", rpc };
    }
    try {
      const response = await caller("/api/pixel/rpc", rpc);
      if (response && (response.ok === false || typeof response.error === "string")) {
        return { ok: false, error: response.error || "daemon rejected palette_set", response };
      }
      return { ok: true, mode: "daemon", rpc, response };
    } catch (err) {
      return { ok: false, error: err instanceof Error ? err.message : String(err) };
    }
  }

  primaryColor() {
    this._clampIndices();
    return this.palette[this.activeColorIndex];
  }

  secondaryColor() {
    this._clampIndices();
    return this.palette[this.secondaryColorIndex];
  }

  selectPrimary(index) {
    if (!Number.isInteger(index) || index < 0 || index >= this.palette.length) {
      return { ok: false, error: "palette index out of bounds" };
    }
    if (this.activeColorIndex === index) {
      return { ok: true, index, unchanged: true };
    }
    this.activeColorIndex = index;
    this._emitChange();
    return { ok: true, index };
  }

  selectSecondary(index) {
    if (!Number.isInteger(index) || index < 0 || index >= this.palette.length) {
      return { ok: false, error: "palette index out of bounds" };
    }
    if (this.secondaryColorIndex === index) {
      return { ok: true, index, unchanged: true };
    }
    this.secondaryColorIndex = index;
    this._emitChange();
    return { ok: true, index };
  }

  swapColors() {
    this._clampIndices();
    const tmp = this.activeColorIndex;
    this.activeColorIndex = this.secondaryColorIndex;
    this.secondaryColorIndex = tmp;
    this._emitChange();
    return {
      ok: true,
      activeColorIndex: this.activeColorIndex,
      secondaryColorIndex: this.secondaryColorIndex,
    };
  }

  /**
   * Non-destructive Eyedropper lookup.
   * Selects exact match; otherwise appends if below MAX_PALETTE_SIZE; otherwise selects nearest RGB.
   * Never mutates an existing swatch. Transparent pixels (a === 0) are no-ops.
   */
  pickColor(rawRgba, target = "primary") {
    const rgba = normalizeRgba(rawRgba);
    if (!rgba) {
      return { ok: false, reason: "invalid" };
    }
    if (rgba[3] === 0) {
      return { ok: false, reason: "transparent" };
    }

    const isSecondary = target === "secondary";
    const setTarget = (idx) => {
      const prev = isSecondary ? this.secondaryColorIndex : this.activeColorIndex;
      if (isSecondary) {
        this.secondaryColorIndex = idx;
      } else {
        this.activeColorIndex = idx;
      }
      return prev !== idx;
    };

    const exactIdx = this.palette.findIndex(
      (c) => c[0] === rgba[0] && c[1] === rgba[1] && c[2] === rgba[2] && c[3] === rgba[3]
    );
    if (exactIdx !== -1) {
      if (setTarget(exactIdx)) {
        this._emitChange();
      }
      return { ok: true, matched: true, added: false, index: exactIdx };
    }

    if (this.palette.length < this.maxPaletteSize) {
      this._syncGen += 1;
      const newIdx = this.palette.length;
      this.palette.push(rgba);
      setTarget(newIdx);
      const syncPromise = this._pushPaletteEntry(newIdx, rgba);
      this._emitChange();
      return { ok: true, matched: false, added: true, index: newIdx, syncPromise };
    }

    // Palette is at capacity: select nearest Euclidean RGB match without mutating any slot.
    let bestIdx = 0;
    let bestDist = Infinity;
    for (let i = 0; i < this.palette.length; i += 1) {
      const c = this.palette[i];
      const dr = c[0] - rgba[0];
      const dg = c[1] - rgba[1];
      const db = c[2] - rgba[2];
      const dist = dr * dr + dg * dg + db * db;
      if (dist < bestDist) {
        bestDist = dist;
        bestIdx = i;
      }
    }
    if (setTarget(bestIdx)) {
      this._emitChange();
    }
    return { ok: true, matched: false, added: false, closest: true, index: bestIdx };
  }

  addSwatch(colorInput) {
    if (this.palette.length >= this.maxPaletteSize) {
      return { ok: false, error: `palette at max capacity (${this.maxPaletteSize})` };
    }
    const rgba = parseColorInput(colorInput);
    if (!rgba) {
      return { ok: false, error: "invalid color" };
    }
    this._syncGen += 1;
    const index = this.palette.length;
    this.palette.push(rgba);
    this.activeColorIndex = index;
    const syncPromise = this._pushPaletteEntry(index, rgba);
    this._emitChange();
    return { ok: true, index, rgba: rgba.slice(), syncPromise };
  }

  editSwatch(index, colorInput) {
    if (!Number.isInteger(index) || index < 0 || index >= this.palette.length) {
      return { ok: false, error: "palette index out of bounds" };
    }
    const rgba = parseColorInput(colorInput);
    if (!rgba) {
      return { ok: false, error: "invalid color" };
    }
    this._syncGen += 1;
    this.palette[index] = rgba;
    const syncPromise = this._pushPaletteEntry(index, rgba);
    this._emitChange();
    return { ok: true, index, rgba: rgba.slice(), syncPromise };
  }

  removeSwatch(index) {
    if (this.palette.length <= MIN_PALETTE_SIZE) {
      return { ok: false, error: "cannot remove last swatch" };
    }
    if (!Number.isInteger(index) || index < 0 || index >= this.palette.length) {
      return { ok: false, error: "palette index out of bounds" };
    }
    this._syncGen += 1;
    this.palette.splice(index, 1);
    if (this.activeColorIndex > index) {
      this.activeColorIndex -= 1;
    }
    if (this.secondaryColorIndex > index) {
      this.secondaryColorIndex -= 1;
    }
    this._clampIndices();

    // shortcut: owo-pixeld pixel.palette_set only overwrites single entries and cannot truncate the tail;
    // upgrade to a single pixel.palette_replace RPC when owo-pixeld exposes PixelCommand::SetPalette.
    const snapshot = this.palette.slice(index).map((c) => c.slice());
    const syncPromise = (async () => {
      const results = [];
      for (let offset = 0; offset < snapshot.length; offset += 1) {
        results.push(await this._pushPaletteEntry(index + offset, snapshot[offset]));
      }
      return results;
    })();
    this._emitChange();
    return { ok: true, length: this.palette.length, syncPromise };
  }

  replacePalette(entries) {
    if (!Array.isArray(entries) || entries.length < MIN_PALETTE_SIZE || entries.length > MAX_PALETTE_SIZE) {
      return { ok: false, error: `palette size must be ${MIN_PALETTE_SIZE}..=${MAX_PALETTE_SIZE}` };
    }
    const normalized = [];
    for (let i = 0; i < entries.length; i += 1) {
      const c = normalizeRgba(entries[i]);
      if (!c) {
        return { ok: false, error: `invalid palette entry at index ${i}` };
      }
      normalized.push(c);
    }
    this._syncGen += 1;
    this.palette = normalized;
    this._clampIndices();
    this._emitChange();
    return { ok: true, length: this.palette.length };
  }

  /** Fetch authoritative palette from owo-pixeld via pixel.palette_get; drops stale out-of-order responses. */
  async syncFromDaemon() {
    const gen = ++this._syncGen;
    const caller = this._resolveTransport();
    const rpc = {
      method: "pixel.palette_get",
      params: { doc_id: this.docId },
    };
    if (!caller) {
      return { ok: true, mode: "local", rpc };
    }
    try {
      const response = await caller("/api/pixel/rpc", rpc);
      if (gen !== this._syncGen) {
        return { ok: true, stale: true, rpc };
      }
      if (!response || response.ok === false || typeof response.error === "string") {
        return { ok: false, error: response?.error || "daemon rejected palette_get", response };
      }
      const payload = response.result && typeof response.result === "object" ? response.result : response;
      const colorMode = typeof payload.color_mode === "string" ? payload.color_mode : null;
      this.maxPaletteSize = colorMode === "Indexed4" ? 16 : MAX_PALETTE_SIZE;

      const entries = Array.isArray(payload.entries) ? payload.entries : null;
      if (!entries) {
        return { ok: false, error: "palette_get response missing entries array", response };
      }
      if (colorMode === "Rgba32" && entries.length === 0) {
        return { ok: true, mode: "daemon", empty: true, length: this.palette.length, rpc, response };
      }
      const replaced = this.replacePalette(entries);
      if (!replaced.ok) {
        return replaced;
      }
      return { ok: true, mode: "daemon", length: this.palette.length, rpc, response };
    } catch (err) {
      return { ok: false, error: err instanceof Error ? err.message : String(err) };
    }
  }
}
