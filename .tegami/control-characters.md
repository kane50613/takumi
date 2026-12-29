---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# Pasted control characters no longer break a PDF

Text copied from a word processor can hold U+000B, its line break inside a paragraph, and other characters nobody sees. A PDF failed with `no font draws (U+000B)`, and an image drew an empty box. Control characters without a glyph now draw as a space.
