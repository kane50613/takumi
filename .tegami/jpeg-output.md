---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
---

# JPEG compression follows the detail in each block

Takumi now leaves out faint detail that a busy block hides. The bytes of a JPEG at the same `quality` change, so compare decoded pixels when you test across versions.
