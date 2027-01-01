---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Decoded bitmaps are scaled down once

A bitmap passed as decoded pixels is scaled down close to its drawn size once, and later renders draw from that copy. This covers `background-image`, which scaled it again for every image, and `<img>` with an odd width or height.
