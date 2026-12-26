---
packages:
  takumi-raster: patch
---

# Render `backdrop-filter` faster

The pixels behind an element that is not rotated or skewed are now copied before they are filtered, instead of sampled one by one. The output is unchanged.
