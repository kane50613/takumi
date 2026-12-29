---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Less memory for line breaks and background images

Takumi makes fewer allocations when it wraps text and draws tiled backgrounds. The rendered pixels stay the same.
