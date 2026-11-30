---
packages:
  takumi-raster: patch
---

# CSS color filters round as Chrome rounds them

`grayscale()`, `sepia()`, `saturate()`, `hue-rotate()`, `invert()`, `opacity()`, `brightness()`, and `contrast()` now run on unpremultiplied floats and store each pixel once, as Chrome's color filters do. They used to round to bytes before and after each step. Semi-transparent pixels can change by a level or two.
