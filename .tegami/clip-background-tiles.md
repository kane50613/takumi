---
packages:
  takumi-raster: patch
  takumi: patch
  takumi-cli: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/cli": patch
---

# Large and repeating backgrounds draw only what is visible

Pages with SVG or gradient backgrounds larger than the canvas, or with tiny repeating tiles, render faster and use less memory. One wide page went from 8.6 s and 812 MB to 0.8 s and 52 MB. Pixels stay the same.
