---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
---

# Bitmap backgrounds render faster in native builds

Native renders take less time to draw bitmap backgrounds that land between pixels. This can speed up a photo under animated text.
