---
packages:
  takumi-core: patch
  takumi: patch
---

# Use less temporary memory when measuring text

Takumi now reads the glyph runs it needs directly from shaped text. Short lines can be measured without allocating a list of runs and another list of their fonts.
