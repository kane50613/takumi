---
packages:
  takumi-core: patch
  takumi: patch
---

# Reuse the text that measured a table cell

When a table cell holds one unbroken line, layout can use the glyphs and font data from column measurement. This saves work on tables with many short cells.
