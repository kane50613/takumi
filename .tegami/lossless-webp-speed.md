---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/core": patch
---

# Lossless WebP files take less time to write

Native builds now write a 1200 × 630 card as lossless WebP in about half the time that 2.24.2 took. The pixels stay the same and the bytes of the file change, so compare decoded pixels when you test across versions.
