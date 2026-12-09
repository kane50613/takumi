---
packages:
  takumi-core: minor
  takumi-raster: patch
---

# COLR emoji draw from the glyph mask cache

Each layer of a COLR glyph now caches its mask as a plain glyph does, so a repeated emoji rasterizes its layers once per size. Layers snap to the same subpixel positions as plain glyphs, which can move their antialiased edges by a few levels.

`ResolvedColorLayer::cache_signature` hashes a layer's paths and keys its mask.
