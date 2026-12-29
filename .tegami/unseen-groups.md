---
packages:
  takumi-raster: patch
---

# Offscreen elements with opacity or filters render faster

Rendering takes less time when elements with opacity, blend modes or filters fall entirely outside the image.
