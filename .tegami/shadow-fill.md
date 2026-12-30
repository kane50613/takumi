---
packages:
  takumi-raster: patch
---

# Shadows and soft edges draw faster

Filling a shadow, a rounded corner or any other partly covered area with one color takes less time. The pixels do not change.
