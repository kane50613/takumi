---
packages:
  takumi-pdf: patch
---

# PDFs report a glyph with too many points

A CFF2 or variable font whose glyph has more points or contours than an embedded font can store now fails with an error.
