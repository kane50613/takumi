---
packages:
  takumi-js: patch
  takumi-pdf: patch
  takumi-paint: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Renders with bitmaps read the styles once

A render given or fetching PNG, JPEG, WebP or GIF images resolved the styles a second time, and WASM copied every image for it. Only SVG images need that now.

The first render also loads the renderer and runs your components at the same time.
