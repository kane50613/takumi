---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
---

# Animations export faster on one thread

`write_animation` styles each frame once when it has a single thread. A GIF of 60 small cards takes about 14% less time per frame. The output is byte-identical.
