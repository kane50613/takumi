---
packages:
  takumi-core: patch
  takumi: patch
---

# Share line breaks across layout passes

Measuring and wrapping the same text now share one allocation for its break positions. Layout creates a shaper only when a line break requires new glyphs.
