---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Draw images, blurs, and filters faster

Drawing an opaque image at its own size takes 85% less time in the native binding, and enlarging a background image takes 35% less. SVG blurs, drop shadows, and rotated images are faster too. Every pixel stays the same.
