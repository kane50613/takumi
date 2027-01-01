---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
---

# Cards with a photo draw in half the time on x86

Sampling a photo uses the AVX2 or AVX-512 instructions of the CPU. A card with a JPEG background went from 5.1 ms to 2.4 ms of drawing on one core.
