# OwO Pixel (`OwO-Workshop/owo-pixel`) — Agent Rules

Part of **The OwO Line** (`OwO-Workshop`, Layer 2). The master charter, policies, product design doc, schemas, themes, and UI kit synced into `.owo-spec/` (`CHARTER.md`, `policies/security.md`, `products/owo-pixel.md`, `schemas/v1/component-manifest.schema.json`, `schemas/v1/pixel.schema.json`, `themes/`, `ui-kit/`) are binding — never hand-edit `.owo-spec/`.

## Non-Negotiable Core Pillars

1. **100% Free & Open Source Forever (`Apache-2.0`, No-CLA):** Zero telemetry, zero cloud accounts, zero phone-home.
2. **Zero-WASM Canvas2D Strict CSP:** `ui/` (`owo ui pixel`) renders via native HTML5 Canvas2D (`imageSmoothingEnabled = false`) with zero WebAssembly, zero `'wasm-unsafe-eval'` (`csp_opt_in: []`), zero `'unsafe-eval'`, zero inline scripts/styles, and zero external URLs or CDNs.
3. **Pure-Integer Determinism (`owo-pixel-core` & `owo-pixel-procgen`):** Both crates are `#![no_std]` and enforce `#![deny(clippy::float_arithmetic)]` plus `clippy.toml` bans on `f32`/`f64`, `HashMap`/`HashSet`, `SystemTime`/`Instant`, and `thread_rng`. Both must compile cleanly to `wasm32-unknown-unknown` alongside native `aarch64-apple-darwin` and `x86_64-unknown-linux-gnu`.
4. **Security-Focused to a Fault (Fail Closed):**
   - **Zone B1 Zero-Network Host Daemon:** `libexec/owo-pixeld` carries zero outbound network entitlements (`local_only = true`); local `0600` `AF_UNIX` `control.sock` (`getpeereid()` + `LOCAL_PEERTOKEN`) only.
   - **Export Path Confinement & Bounded Decoders:** Reject `..` path traversal, NUL bytes, symlink escapes, and oversized canvas/frame/layer/undo allocations before allocating.
   - **Pillar 5 MCP Governance & Instant Human Takeover Lock:** `services.pixel` defaults to `allow` (Start-Free Default); `baseline_overwrite`, `export_outside_workspace`, and `config_write` Micro-Approval Cards are opt-in via `mcp-policy.toml` (`mode = "prompt-user"` or `allow_unapproved_* = false`); existing malformed/symlinked/world-accessible `mcp-policy.toml` files fail closed to `deny`; agents can never override or release an active human takeover lock.
   - **Shared Runtime Core:** Homebrew formula declares `depends_on "owo"` with zero forced sibling product installs.

## Verification Commands

- `./scripts/sync-spec.sh --check`
- `python3 scripts/verify-pix-01.py --tier all`

## Ticket runbook

- **Deploy method:** no deploy
- **Merge deploys:** no
- **Autonomous deploy:** no
- **Deploy window/freeze:** none
- **Shared/critical-path code:** `crates/owo-pixel-core`, `crates/owo-pixel-procgen`, `share/owo/components/pixel.json`
- **Merge level:** Free rein (`OwO-Workshop/*`, per `RULE-013`)
- **Confirmed expected outages:** none
- **Step 13 review override:** none
