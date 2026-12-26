---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# Pasted line separators no longer break a PDF

Text copied from a document or a CMS can hold U+2028 or U+2029, which nobody sees. A PDF failed with an error about a missing glyph, and an image drew an empty box. They now draw as a space, as in Chrome.
