---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Decoded bitmaps are scaled once

A bitmap passed as decoded pixels is scaled to its box once and reused when only the text around it changes. This covers `background-image`, which scaled it again for every image, and `<img>` with an odd width or height.
