---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Large photos shown small render faster

A photo drawn much smaller than its file is scaled down once and kept in the image cache. A card that shows one 2400 × 1601 photo as six 64px avatars renders in 2.0 ms instead of 27.1 ms on one core.
