---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Lossless WebP encodes photos and gradients several times faster

Lossless WebP encoding now skips speculative raw searches on photographic and gradient images, uses a smaller set of block predictors, and writes tokens through a buffered bit writer. On one thread, photographic 1200x630 cards encode 7x to 10x faster and gradient cards over 4x faster within 2% of their prior size, while flat UI cards stay byte-identical and WebAssembly renders stay fast without growing the module.
