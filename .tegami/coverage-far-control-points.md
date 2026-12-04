---
packages:
  takumi-raster: patch
---

# Curves with far-off control points fill correctly

An anti-aliased curve whose control points reach more than 8191 pixels past the drawing used to fill with stray or missing coverage, and one whose control points reach near the float limit, around `3e38`, panicked in a debug build. Such control points are now clipped first, as Skia clips them.
