---
packages:
  takumi-core: patch
---

# WebP and GIF size limits cover every frame

A WebP file that declares a width or height above 16,384 pixels now counts as too large. The format cannot hold a picture of that size. In a GIF, a frame larger than the picture itself now counts with all its pixels, so an animation made of such frames may end earlier.
