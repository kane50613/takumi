---
packages:
  takumi-pdf: patch
---

# The PDF module no longer includes `write-fonts`

`takumi-pdf` writes the outlines of variable and CFF2 fonts itself. The files stay the same.
