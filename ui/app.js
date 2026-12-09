// Zero-WASM Canvas2D bootstrap for owo ui pixel (strict CSP: script-src 'self').

function initViewport() {
  const canvas = document.getElementById("pixel-canvas");
  if (!(canvas instanceof HTMLCanvasElement)) {
    return;
  }
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    return;
  }
  ctx.imageSmoothingEnabled = false;

  // Render an integer checkerboard placeholder until PIX-12 wires dirty-rect streaming.
  const tile = 8;
  for (let y = 0; y < canvas.height; y += tile) {
    for (let x = 0; x < canvas.width; x += tile) {
      const even = (((x / tile) | 0) + ((y / tile) | 0)) % 2 === 0;
      ctx.fillStyle = even ? "#262630" : "#1c1c24";
      ctx.fillRect(x, y, tile, tile);
    }
  }
}

document.addEventListener("DOMContentLoaded", initViewport);
