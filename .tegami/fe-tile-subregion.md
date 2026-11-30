---
packages:
  takumi-raster: patch
---

# `feTile` repeats an input that reaches past the filter region

An SVG filter's `feTile` now tiles its input as Chromium does in two cases:

- An input whose subregion reaches past the filter region repeats at the width and height of its whole subregion, with the part past the region transparent, instead of at the size of the part inside.
- An input wholly outside the filter region tiles as transparent, and the rest of the filter still draws, instead of the element disappearing.
