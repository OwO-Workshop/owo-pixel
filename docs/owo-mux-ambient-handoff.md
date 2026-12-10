# OwO Pixel <-> OwO Mux Ambient Animation Handoff Contract (`owo_mux_ambient`)

This document defines the deterministic asset bundle contract exported by OwO Pixel (`owo-pixel-io`, `owo-pixeld` CLI/MCP, and `owo ui pixel`) for custom looping ambient animations targeting `OwO-Workshop/owo-mux`.

## 1. Sliver Geometry & Timing Contract (`owo-mux-core::ambient`)

| Parameter | Default | Bounds | `owo-mux-core` Constant |
|---|---|---|---|
| Frame width | `160` px | `1..=256` px | `AMBIENT_FRAME_WIDTH` / `MAX_AMBIENT_WIDTH` |
| Frame height | `18` px | `1..=64` px | `AMBIENT_FRAME_HEIGHT` / `MAX_AMBIENT_HEIGHT` |
| Target cadence | `24` FPS | `1..=60` FPS | `AMBIENT_TARGET_FPS` |
| Per-frame duration | `41` ms | `>= 1` ms | `AMBIENT_FRAME_INTERVAL_MS` (`1000 / 24`) |
| Loop mode | `true` | boolean | Continuous calm ambient loop |

Out-of-bounds dimensions (`0×18`, `257×18`, `160×65`), zero-duration frames, invalid slugs, missing/out-of-bounds animation tags, and unsafe paths (`..`, NUL bytes, symlinks, outside workspace root) are rejected fail-closed with zero partial writes via `write_atomic_batch`.

## 2. Exported Bundle Layout

Exporting to `<dir>/<slug>.json` (or `<dir>/<slug>.png`) atomically writes:

1. **Horizontal Sprite-Sheet PNG (`<slug>.png`):**
   - Dimensions: `(width * frame_count) × height` pixels, 8-bit RGBA (`imageSmoothingEnabled = false` nearest-neighbor).
   - Pure-Rust deterministic zlib level 6 encoding with stripped timestamps.
2. **Canonical JSON Frame Manifest (`<slug>.json`):**
   ```json
   {
     "schema_version": 1,
     "id": "aurora_sliver",
     "label": "Aurora Sliver",
     "width": 160,
     "height": 18,
     "fps": 24,
     "frame_count": 4,
     "frame_durations_ms": [
       41,
       41,
       41,
       41
     ],
     "loop": true,
     "sheet_png": "aurora_sliver.png",
     "blake3": "<64-char-lowercase-hex-blake3-of-sheet_png>"
   }
   ```
   - `blake3` is the lowercase hex BLAKE3 digest of the exact `<slug>.png` bytes, enabling `owo-mux` to verify sprite-sheet integrity before decoding.
3. **Optional Animated GIF89a Preview (`<slug>.gif`, when `gif_preview = true`):**
   - Palette-exact (`<= 256` colors, 1-bit transparency) GIF89a preview with `NETSCAPE2.0` infinite loop extension when `loop = true`.

## 3. Agent Authoring Workflow (1:1 CLI & MCP Parity)

Both `owo pixel` CLI (`owo-pixeld cli ...`) and `owo_pixel_*` MCP (`owo mcp --service pixel`) execute the exact same sequence and produce bit-identical `sheet_blake3`, `manifest_blake3`, and `bundle_blake3` hashes:

1. `new` / `owo_pixel_new`: create `160×18` document (`indexed8` for palette-exact GIF preview, or `rgba32` for PNG-only ambient strips).
2. `layer-op` / `owo_pixel_layer_op`: add foreground/shimmer layers.
3. `timeline-op` / `owo_pixel_timeline_op`: set frame `0` to `41 ms`, add animation frames (`41 ms` each), and create a named loop tag (`op: "add_tag"`, `direction: "forward" | "reverse" | "pingpong"`).
4. `procgen` / `owo_pixel_procgen` + `palette-op` + `draw` / `owo_pixel_draw`: generate deterministic toroidal biome/dither base and paint per-frame accents.
5. `export` / `owo_pixel_export`: export with `format: "owo_mux_ambient"`, `id`, `label`, `fps: 24`, `tag`, `loop: true`, and optional `gif_preview: true`.

## 4. `OwO-Workshop/owo-mux` Loader Status & Follow-Up

As of this handoff, `OwO-Workshop/owo-mux` (`crates/owo-mux-core/src/assets.rs`) only ingests declarative procedural `CustomAmbientSpec` JSON files under `assets/ambients/<id>.json` (background gradient stops, wave/nebula/caustic layers, particles, and periodic events). It does **not** yet ingest sprite-sheet ambient bundles.

**Follow-up ticket owed in `OwO-Workshop/owo-mux`:**
- Add a sprite-sheet ambient loader to `owo-mux-core/src/assets.rs` and `ambient.rs` that validates `schema_version == 1`, bounds `width <= 256` / `height <= 64`, verifies `blake3` against the companion `<sheet_png>`, slices frames `[0..frame_count)` at `(width, height)`, and renders them alongside declarative procedural `CustomAmbientSpec` presets in the ambient sliver.
