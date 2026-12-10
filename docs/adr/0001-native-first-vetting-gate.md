# ADR-0001: Native-First Vetting Gate and Structural Override Ratchet

- **Status:** Accepted
- **Date:** 2026-12-10
- **Repo:** `OwO-Workshop/owo-pixel`

## Context

An architectural audit of `OwO-Workshop/owo-pixel` surfaced four structural debt categories that violate the OwO Line's native-first, fail-closed, single-source-of-truth standards:

1. **God-files and core algorithm duplication:** `crates/owo-pixeld/src/engine.rs` grew to 4,659 LOC and duplicated pure-integer algorithms (`magic_wand_mask`, `apply_bayer_dither`, `expand_mirror_coords`) that belong in `owo-pixel-core`. `ui/app.js` grew to 3,853 LOC.
2. **Silent drop sites:** Eight error-swallowing or silent-eviction paths across `crates/owo-pixeld/src/control.rs`, `crates/owo-pixeld/src/mcp.rs`, `ui/stream.js`, and `ui/app.js` discard publish/serialization/transport failures without structured reporting or resync handling.
3. **Unrun verification scripts:** 28 `scripts/verify-pix-*.py` scripts (14,276 LOC) sit in `scripts/` without being executed by `.github/workflows/ci.yml`, creating stale shadow test suites that drift from CI.

## Decision

### 1. Native-First Vetting Gate

Before adding new code or scripts to `OwO-Workshop/owo-pixel`:

- **Core algorithms belong in `owo-pixel-core` (or `owo-pixel-procgen`):** `owo-pixeld` must call canonical `#![no_std]` pure-integer helpers from `owo-pixel-core` rather than re-implementing pixel math, dithering, symmetry, or selection masks.
- **No silent drops:** Daemon event fan-out, JSON-RPC serialization, SSE stream parsing, and UI daemon RPC queues must propagate, log, or emit structured error/resync state. Swallowing errors with `let _ = ...`, `.ok()`, or empty `.catch(() => {})` is prohibited.
- **No unrun verification scripts:** Every test or invariant check must run in `.github/workflows/ci.yml` via `cargo test`, `node --test`, or an explicitly CI-wired gate. Standalone ad-hoc `scripts/verify-pix-*.py` files must not accumulate outside CI.
- **Bounded module size:** Daemon engine modules under `crates/owo-pixeld/src/engine/` must stay modular (`<= 1,300 LOC` per file after Wave 1 decomposition).

### 2. CI-Gated Structural Override Ratchet

`scripts/check-override-ratchet.py` enforces the ceilings pinned in `scripts/override-ceiling.json` on every pull request and push to `main` via `.github/workflows/ci.yml`:

| Metric | Initial Baseline (Wave 0) | Target |
| --- | ---: | ---: |
| `max_engine_file_loc` | 4,659 | <= 1,300 |
| `max_engine_core_duplications` | 3 | 0 |
| `max_silent_drop_sites` | 8 | 0 |
| `max_unrun_verify_scripts` | 28 | 0 |
| `max_ui_app_js_loc` | 3,853 | <= 3,853 (ratchet down) |

### 3. Ratchet-Down Rule

Ceilings in `scripts/override-ceiling.json` may only move downward or stay equal. Whenever a cleanup wave reduces a measured count below its ceiling, the same PR must lower the ceiling in `scripts/override-ceiling.json`. Raising a ceiling requires an explicit ADR amendment.

## Consequences

- Regressions in file size, algorithm duplication, silent error drops, or unrun scripts fail fast in CI.
- Each de-bloat wave (Waves 1–3) leaves a verifiable, machine-checked ratchet behind it.
