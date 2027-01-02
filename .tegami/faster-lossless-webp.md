---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Lossless WebP of photos encodes 7 to 10 times as fast

WebP without a `quality` is lossless. Encoding a 1200×630 card with a photo takes 7 to 10 ms instead of 61 to 77 ms on one core, and a gradient 9 ms instead of 39 ms. Their files are up to 2% larger, cards without photos or gradients keep their bytes. In WebAssembly, a whole photo card renders 1.65 to 1.97 times as fast.
