# OwO Pixel — `owo ui pixel` Feature Map

## Surface Architecture
- **Host:** `owo ui pixel` (Zero-WASM HTML5 Canvas2D WebView served by `owo-control` over `owo-ui://` `AF_UNIX` or ephemeral `127.0.0.1` loopback with `X-OwO-Token`).
- **Strict CSP:** `default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'` (`csp_opt_in: []`, zero WebAssembly, zero inline scripts/styles, zero external URLs).
- **UI Kit & Themes:** Vendored OwO UI Kit (`ui/tokens/tokens.css`, `ui/themes/themes.css`, `ui/ui-kit/owo-ui.css`, `ui/ui-kit/owo-ui.js`) supporting all 9 OwO themes (`owo_brass`, `midnight`, `nord`, `gruvbox`, `catppuccin`, `tokyo_night`, `monochrome_dark`, `slate_light`, `monochrome_light`).

## Editor Shell Layout & Controls

| Region | Element ID | Behavior |
|---|---|---|
| Top Bar | `#theme-select` | Switches `document.documentElement.dataset.owoTheme` and `<meta name="color-scheme">` across all 9 OwO themes via `OwOUI.applyTheme`. |
| Top Bar | `#zoom-out-btn`, `#zoom-readout`, `#zoom-in-btn`, `#zoom-fit-btn` | Clamps integer zoom to `1×..64×` (`clampZoom`/`stepZoom`), centers canvas on demand. |
| Top Bar | `#tile-wrap-toggle` (`T`) | Toggles `3×3` toroidal tile-wrap ghost preview (8 translucent wrapped neighbor tiles around the center canvas). |
| Top Bar | `#grid-badge` | Reflects pixel-grid overlay state (automatically active when integer zoom `>= 8×`). |
| Top Bar | `#lock-badge`, `#stream-badge` | Displays Instant Human Takeover Lock status (`pixel.lock.changed`) and `owo-pixeld` stream state. |
| Left Dock | `#tool-dock` (`#tool-list`) | Tool selector with keyboard shortcuts: Pencil (`B`), Eraser (`E`), Fill (`G`), Line (`L`), Rect (`R`), Picker (`I`), Select (`M`), Pan (`H`). |
| Center Stage | `#pixel-canvas` | 120 Hz `rAF`-coalesced Canvas2D viewport enforcing `ctx.imageSmoothingEnabled = false`, pointer drawing, wheel integer zoom anchored to cursor, pan, and `ResizeObserver` layout sync. |
| Right Dock | `#layer-dock` (`#layer-list`, `#layer-add-btn`) | Layer stack with active selection, visibility toggles, and layer creation. |
| Right Dock | `#palette-dock` (`#palette-grid`, `#palette-active-hex`) | 16-color OwO Brass / PS1-ready CLUT swatch grid rendered via strict-CSP `<canvas>` chips (zero inline `style=` mutations). |

## `DirtyRect` Stream Pipeline (`ui/stream.js` + `ui/viewport.js`)
- Subscribes to `owo-pixeld` `PixelEventNotification` topics (`pixel.dirty_rect`, `pixel.doc.changed`, `pixel.lock.changed`).
- Enforces monotonic `seq` ordering (stale/duplicate frames dropped fail-closed) and bounds-checked RGBA patch blitting (`applyDirtyPatch`).
- Exposes `globalThis.__owoPixelShell` (`renderer`, `stream`, `state`) for `PIX-14` live-watchable agent painting and deterministic replay verification.
