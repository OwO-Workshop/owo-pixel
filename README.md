# OwO Pixel

Standalone, local-first Aseprite-style pixel art, animation, and deterministic PS1/N64 retro texture editor in **The OwO Line** (`OwO-Workshop`, Layer 2).

## Architecture

| Module | Role | Key Invariants |
|---|---|---|
| `crates/owo-pixel-core` | Document model, layers/cels, frames, tags, tools, transactional command bus | `#![no_std]`, `#![deny(clippy::float_arithmetic)]`, compiles on `aarch64-macos`, `x86_64-linux`, `wasm32-unknown-unknown` |
| `crates/owo-pixel-procgen` | Pure-integer seeded toroidal noise, Bayer dithering, CLUT quantization, 8 biome presets | `#![no_std]`, `#![deny(clippy::float_arithmetic)]`, zero platform variance |
| `crates/owo-pixel-io` | `.opix`, PNG, GIF, JSON sprite-sheet, `OwO Engine` CLUT, and `.aseprite` codecs | Atomic writes, strict dimension & zip-bomb bounds |
| `crates/owo-pixeld` | Local Zone B1 host daemon (`libexec/owo-pixeld`) | Zero outbound network, `0600` `AF_UNIX`, Instant Human Takeover Lock |
| `ui/` | Zero-WASM Canvas2D `owo ui pixel` surface | Strict `script-src 'self'` CSP, `csp_opt_in: []`, zero external URLs |

## Packaging & Spec Sync

- Drop-in manifest: `share/owo/components/pixel.json` (validated against `.owo-spec/schemas/v1/component-manifest.schema.json`).
- Homebrew dependency: `depends_on "owo"` (shared runtime core).
- Sync upstream spec: `./scripts/sync-spec.sh` (verify zero drift: `./scripts/sync-spec.sh --check`).

## Verification

```sh
python3 scripts/verify-pix-01.py --tier all
```

## License

Licensed under the Apache License, Version 2.0 ([LICENSE](LICENSE)). See [TRADEMARK.md](TRADEMARK.md) and [SECURITY.md](SECURITY.md).
