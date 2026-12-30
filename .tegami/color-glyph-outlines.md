---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
---

# Color fonts take less memory

The layers of a color glyph share their shapes instead of keeping a copy each. A font collection that lists a font twice registers it once.

A color glyph that needs more than 1,048,576 path commands, and any color glyph after a PDF or SVG has drawn 16,777,216 of them, is drawn without its color layers.
