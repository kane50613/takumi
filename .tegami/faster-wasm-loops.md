---
packages:
  "@takumi-rs/wasm": patch
  takumi-paint: patch
---

# Faster borders, blend modes and SVG filters in WebAssembly

Rounded borders with a color per side render about 5 times faster in WebAssembly, and dashed ones almost 3 times. `image-rendering: pixelated`, images scaled down to a small size, blend modes, inset shadows, rotated content and several SVG filters are 1.2 to 2.6 times faster. The output is unchanged.
