---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
---

# GIF images load faster

Pages with GIFs spend less time decoding images, especially animations with large areas of solid color. The `gif` and `weezl` crates are no longer dependencies.
