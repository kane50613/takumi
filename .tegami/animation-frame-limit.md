---
packages:
  takumi-core: minor
  takumi-raster: minor
---

# Animations are limited to 1,048,576 frames

An animation of more than 1,048,576 frames now returns an error that names the count, and a long one starts to encode at once.
