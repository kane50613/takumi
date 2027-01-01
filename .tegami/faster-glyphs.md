---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Images with text render faster

Glyphs now blend all color channels of a pixel at once. Cards and pages with a lot of text gain the most, and the pixels stay the same.
