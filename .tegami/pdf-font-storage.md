---
packages:
  takumi-pdf: patch
---

# Use less memory for sparse font subsets

PDF rendering reuses the subset's glyph mapping. A document that uses just a few glyphs from a large font no longer needs a second table sized by the highest glyph ID.
