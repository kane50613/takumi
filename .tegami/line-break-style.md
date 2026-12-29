---
packages:
  takumi-core: patch
  takumi: patch
---

# Resume wrapped text from its inline item

When text wraps, layout now keeps the item that supplies the next line's style. It no longer builds a lookup table for the paragraph's styles.
