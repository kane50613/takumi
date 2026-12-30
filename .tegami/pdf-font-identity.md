---
packages:
  takumi-pdf: patch
---

# Two versions of a font stay apart in a PDF

Two font files with the same names, metrics and checksum field were embedded as one font, so text in the second one could show or copy the glyphs of the first. A PDF now tells fonts apart by the content of their files.
