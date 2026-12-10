# OwO Pixel — `owo ui pixel` Feature Map

## Surface Architecture
- **Host:** `owo ui pixel` (Zero-WASM HTML5 Canvas2D WebView served by `owo-control` over `owo-ui://` `AF_UNIX` or ephemeral `127.0.0.1` loopback with `X-OwO-Token`).
- **Strict CSP:** `default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'` (`csp_opt_in: []`, zero WebAssembly, zero inline scripts/styles, zero external URLs).
- **UI Kit & Themes:** Vendored OwO UI Kit (`ui/tokens/tokens.css`, `ui/themes/themes.css`, `ui/ui-kit/owo-ui.css`, `ui/ui-kit/owo-ui.js`) supporting all 9 OwO themes (`owo_brass`, `midnight`, `nord`, `gruvbox`, `catppuccin`, `tokyo_night`, `monochrome_dark`, `slate_light`, `monochrome_light`).

## Editor Shell Layout & Controls

| Region | Element ID | Behavior |
|---|---|---|
| Top Bar | `#theme-select` | Switches `document.documentElement.dataset.owoTheme` and `<meta name="color-scheme">` across all 9 OwO themes via `OwOUI.applyTheme`. |
| Top Bar | `#zoom-out-btn`, `#zoom-readout`, `#zoom-in-btn`, `#zoom-fit-btn` | Clamps integer zoom to `1×..64×` (`clampZoom`/`stepZoom`); `Center` (`fitAndCenter`) fits arbitrary non-square canvases cleanly into the viewport. |
| Top Bar | `#canvas-size-open-btn` | Displays active `<W>×<H>` canvas dimensions and opens `#canvas-size-dialog` for New / Resize Canvas (`1..=2048 × 1..=2048`). |
| Top Bar | `#tile-wrap-toggle` (`T`) | Toggles `3×3` toroidal tile-wrap ghost preview (8 translucent wrapped neighbor tiles around the center canvas). |
| Top Bar | `#grid-badge` | Reflects pixel-grid overlay state (automatically active when integer zoom `>= 8×`). |
| Top Bar | `#export-open-btn` | Opens `#export-dialog` for one-click workspace-confined exports routed via `owo-pixeld`. |
| Top Bar | `#lock-badge`, `#stream-badge` | Displays Instant Human Takeover Lock status (`pixel.lock.changed`) and `owo-pixeld` stream state. |
| Left Dock | `#tool-dock` (`#tool-list`) | Tool selector with keyboard shortcuts: Pencil (`B`), Eraser (`E`), Fill (`G`), Line (`L`), Rect (`R`), Picker (`I`), Select (`M`), Pan (`H`). |
| Center Stage | `#takeover-banner` (`#takeover-banner-text`, `#agent-undo-btn`, `#takeover-release-btn`) | Instant Human Takeover Lock banner surfaced immediately on canvas `pointerdown` or `Esc` (`HumanTakeoverActive`), blocking agent writes until explicit human release (`pixel.lock_release`) and offering 1-click / `Cmd+Z` atomic agent batch undo. |
| Center Stage | `#pixel-canvas` | 120 Hz `rAF`-coalesced Canvas2D viewport enforcing `ctx.imageSmoothingEnabled = false`, onion-skin ghost overlays, animated agent cursor badge (tool icon, active color swatch, session ID), subtle OwO Brass dirty-rect pulses, pointer drawing, wheel integer zoom anchored to cursor, pan, and `ResizeObserver` layout sync. |
| Right Dock | `#layer-dock` (`#layer-list`, `#layer-add-btn`) | Layer stack with active selection, visibility toggles, and layer creation synced with timeline rows. |
| Right Dock | `#palette-dock` (`#palette-grid`, `#palette-active-hex`) | 16-color OwO Brass / PS1-ready CLUT swatch grid rendered via strict-CSP `<canvas>` chips (zero inline `style=` mutations). |
| Right Dock | `#procgen-dock` (`#procgen-biome-select`, `#procgen-seed-input`, `#procgen-seed-slider`, `#procgen-clut-select`, `#procgen-dither-select`, `#procgen-preview-btn`, `#procgen-apply-btn`) | Pure-integer toroidal noise & 8-biome CLUT generator (`.rock`, `.sand`, `.mud`, `.snow`, `.ice`, `.wood`, `.brick`, `.foliage`) with live `DirtyRect` preview and `pixel.noise_generate` RPC apply. |
| Right Dock | `#agent-feed-dock` (`#agent-feed-toggle`, `#agent-feed-count`, `#agent-feed-list`) | Collapsible live action feed recording each `PixelCommand` batch, pixel diff count, takeover lock event, and replay timestamp (bounded to 200 entries). |
| Bottom Dock | `#timeline-dock` (`#timeline-grid`, `#timeline-tag-bars`, `#timeline-play-btn`, `#timeline-stop-btn`, `#timeline-prev-btn`, `#timeline-next-btn`, `#timeline-loop-btn`, `#timeline-dir-select`, `#timeline-add-frame-btn`, `#timeline-dup-frame-btn`, `#timeline-del-frame-btn`, `#timeline-link-cel-btn`, `#timeline-duration-input`, `#timeline-tag-select`, `#onion-skin-toggle`) | Interactive animation timeline dock with frames, linked cels (`∞`), animation tag bars (`forward`/`reverse`/`ping_pong`), deterministic integer-millisecond playback clock (`Space` play/pause), and prev/next onion-skinning controls (`0..16` frames). |
| Canvas Modal | `#canvas-size-dialog` (`#canvas-mode-select`, `#canvas-preset-select`, `#canvas-width-input`, `#canvas-height-input`, `#canvas-size-apply-btn`, `#canvas-size-status`) | Creates or resizes canvases to arbitrary integer dimensions (`1..=2048 × 1..=2048`) with quick presets (`16×16` Buddy, `64×64`/`128×128` OwO Engine, `160×18` OwO Mux Ambient, `256×64` Max Ambient, Custom) and fail-closed validation. |
| Export Modal | `#export-dialog` (`#export-preset-select`, `#export-size-select`, `#export-size-canvas-opt`, `#export-clut-select`, `#export-format-select`, `#export-path-input`, `#export-run-btn`, `#export-status`) | One-click export dialogs for `OwO Engine` (`64×64`/`128×128` 4/8-bit CLUT), `16×16` OwO Spec Buddy (2-color), `OwO Mux Ambient` (`160×18` default, max `256×64`, `24 FPS` / `41 ms`, horizontal strip PNG + canonical JSON manifest + optional GIF preview), Sprite Sheets (`PNG`/`GIF`/`JSON`, targeting active `<W>×<H>`), and `.aseprite` (targeting active `<W>×<H>`) via `pixel.export_workspace` with fail-closed path confinement and concurrency guard. |

## `DirtyRect` Stream & State Pipeline (`ui/stream.js`, `ui/viewport.js`, `ui/timeline.js`, `ui/procgen.js`, `ui/export.js`, `ui/live-agent.js`)
- Subscribes to `owo-pixeld` `PixelEventNotification` topics (`pixel.dirty_rect`, `pixel.doc.changed`, `pixel.lock.changed`).
- Enforces monotonic `seq` ordering (stale/duplicate frames dropped fail-closed) and bounds-checked RGBA patch blitting (`applyDirtyPatch`).
- Live procgen seed/biome scrubbing applies deterministic `DirtyRect` patches directly to `Canvas2DRenderer` without advancing the daemon `DirtyRectStreamClient` sequence counter.
- `LiveAgentController` (`ui/live-agent.js`) enforces fail-closed Instant Human Takeover Lock (`allowAgentRelease = false`; `pointerdown` / `Esc` -> `pixel.lock_engage`), renders animated agent cursor badges & OwO Brass dirty-rect pulses on Canvas2D, records the collapsible live action feed, and reverts the latest `ActorId::Agent` `BatchId` atomically on `Cmd+Z` / `Ctrl+Z` (`pixel.undo`).
- Exposes `globalThis.__owoPixelShell` (`renderer`, `stream`, `state`, `timeline`, `procgen`, `exporter`, `liveAgent`, `resizeDocument`) for deterministic replay verification.
