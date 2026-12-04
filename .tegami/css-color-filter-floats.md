---
packages:
  takumi-raster: patch
---

# CSS color filters round as Chrome rounds them

Colors produced by `grayscale()`, `sepia()`, `saturate()`, `hue-rotate()`, `invert()`, `opacity()`, `brightness()`, and `contrast()` now match Chrome more closely. Semi-transparent pixels and a stack of several filters can change by a level or two.

An SVG `<feComponentTransfer>` that leaves some channels without a function now rounds those channels too, as Chrome does, so they can also change by a level.

A color filter now stores a value exactly halfway between two levels at the even one, as Chrome does, where it used to round up.
