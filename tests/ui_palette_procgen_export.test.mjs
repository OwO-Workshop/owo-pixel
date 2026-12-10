import test from "node:test";
import assert from "node:assert/strict";

import {
  MIN_PALETTE_SIZE,
  MAX_PALETTE_SIZE,
  DEFAULT_PALETTE,
  rgbaToHex,
  normalizeRgba,
  parseHexColor,
  PaletteController,
} from "../ui/palette.js";

import {
  BIOME_PRESETS,
  normalizeBiomePreset,
  normalizeSeed,
  serializeProcgenParams,
  buildBiomeClut,
  generateToroidalPreview,
  ProcgenPanelController,
} from "../ui/procgen.js";

import {
  AMBIENT_DEFAULT_WIDTH,
  AMBIENT_DEFAULT_HEIGHT,
  AMBIENT_MAX_WIDTH,
  AMBIENT_MAX_HEIGHT,
  EXPORT_PRESETS,
  validateAmbientDimensions,
  defaultExportPathForPreset,
  validateWorkspaceExportPath,
  extractDaemonError,
  buildExportRequest,
} from "../ui/export.js";

test("palette hex/rgba helpers and PaletteController swatch CRUD + eyedropper pick", () => {
  assert.ok(DEFAULT_PALETTE.length >= MIN_PALETTE_SIZE && DEFAULT_PALETTE.length <= MAX_PALETTE_SIZE);
  assert.equal(rgbaToHex([255, 16, 0, 255]), "#FF1000");
  assert.deepEqual(parseHexColor("#ff1000"), [255, 16, 0, 255]);
  assert.deepEqual(parseHexColor("#0f8"), [0, 255, 136, 255]);
  assert.equal(parseHexColor("not-a-color"), null);
  assert.deepEqual(normalizeRgba([255, 0, 128, 255]), [255, 0, 128, 255]);
  assert.equal(normalizeRgba([300, -5, 128, 255]), null);

  const pal = new PaletteController();
  pal.replacePalette([
    [0, 0, 0, 255],
    [255, 255, 255, 255],
  ]);
  pal.selectPrimary(0);
  pal.selectSecondary(1);
  assert.deepEqual(pal.primaryColor(), [0, 0, 0, 255]);
  assert.deepEqual(pal.secondaryColor(), [255, 255, 255, 255]);

  pal.swapColors();
  assert.deepEqual(pal.primaryColor(), [255, 255, 255, 255]);

  const added = pal.addSwatch("#112233");
  assert.equal(added.ok, true);
  assert.equal(pal.palette.length, 3);

  const edited = pal.editSwatch(2, "#445566");
  assert.equal(edited.ok, true);
  assert.deepEqual(pal.palette[2], [0x44, 0x55, 0x66, 255]);

  // Eyedropper picking an existing swatch selects it; picking a new color appends it
  const pickExisting = pal.pickColor([0x44, 0x55, 0x66, 255], "primary");
  assert.equal(pickExisting.index, 2);
  const pickNew = pal.pickColor([12, 34, 56, 255], "secondary");
  assert.equal(pickNew.index, 3);
  assert.equal(pal.palette.length, 4);

  const removed = pal.removeSwatch(3);
  assert.equal(removed.ok, true);
  assert.equal(pal.palette.length, 3);
});

test("procgen 8 biome presets, CLUT builder, and deterministic toroidal preview", () => {
  assert.equal(BIOME_PRESETS.length, 8);
  assert.equal(normalizeBiomePreset("ROCK"), "rock");
  assert.equal(normalizeBiomePreset(".sand"), "sand");
  assert.equal(normalizeBiomePreset("unknown-biome"), null);
  assert.equal(normalizeSeed("42"), 42);
  assert.equal(normalizeSeed(-1) >= 0, true);

  const serialized = serializeProcgenParams({ preset: "rock", seed: 1234, width: 16, height: 16 });
  assert.equal(serialized.ok, true);
  assert.equal(serialized.params.preset, "rock");
  assert.equal(serialized.params.seed, 1234);

  const clut = buildBiomeClut("foliage", 4);
  assert.equal(clut.length, 16);

  const a = generateToroidalPreview({ preset: "ice", seed: 99, width: 16, height: 16 });
  const b = generateToroidalPreview({ preset: "ice", seed: 99, width: 16, height: 16 });
  assert.equal(a.rgba.length, 16 * 16 * 4);
  assert.deepEqual(Array.from(a.rgba), Array.from(b.rgba));

  const ctrl = new ProcgenPanelController({ width: 16, height: 16 });
  const prev = ctrl.preview({ preset: "brick", seed: 7 });
  assert.equal(prev.rgba.length, 16 * 16 * 4);
});

test("export presets, ambient dimension bounds, workspace path confinement, and daemon error parsing", () => {
  assert.ok(Object.keys(EXPORT_PRESETS).length >= 4);
  assert.equal(validateAmbientDimensions(AMBIENT_DEFAULT_WIDTH, AMBIENT_DEFAULT_HEIGHT).ok, true);
  assert.equal(validateAmbientDimensions(0, 18).ok, false);
  assert.equal(validateAmbientDimensions(AMBIENT_MAX_WIDTH + 1, AMBIENT_MAX_HEIGHT).ok, false);

  // Path confinement: reject traversal, absolute paths, and NUL bytes
  assert.equal(validateWorkspaceExportPath("exports/hero.png").ok, true);
  assert.equal(validateWorkspaceExportPath("../escape.png").ok, false);
  assert.equal(validateWorkspaceExportPath("/etc/passwd").ok, false);
  assert.equal(validateWorkspaceExportPath("bad\0name.png").ok, false);

  const defPath = defaultExportPathForPreset("opix", { docId: "hero" });
  assert.ok(defPath.endsWith(".opix"));

  const req = buildExportRequest({
    presetId: "opix",
    docId: "doc_1",
    path: "exports/hero.opix",
    width: 32,
    height: 32,
  });
  assert.equal(req.ok, true);
  assert.equal(req.rpc.params.path, "exports/hero.opix");

  assert.equal(extractDaemonError({ error: { message: "denied" } }), "denied");
  assert.equal(extractDaemonError({ ok: true }), null);
});
