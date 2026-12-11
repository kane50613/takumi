---
packages:
  takumi-raster: patch
---

# Text with glyphs larger than 256 pixels no longer disappears

A glyph whose em spans more than 256 device pixels, such as text at `font-size: 300px` or smaller text under a large `transform: scale()`, now draws only the part the image shows, as Skia draws such glyphs. Before, a glyph large enough could exceed the coverage limit and draw nothing, and a smaller one allocated coverage for the whole glyph. Its edges sit at its exact position rather than the nearest quarter pixel.
