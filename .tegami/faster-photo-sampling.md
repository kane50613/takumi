---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
---

# Photos scale faster on x86 servers

Scaling a photo to fit its box now uses the AVX2 or AVX-512 instructions of the CPU. A card with a photo it has not drawn before renders in about half the time.
