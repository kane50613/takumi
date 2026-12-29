---
packages:
  takumi-pdf: patch
---

# Reduce temporary memory for tagged PDFs

Pages with adjacent decorative elements reuse the page buffer when merging their PDF tags. Text with a fill and a stroke measures its bounds once. The PDF bytes stay the same.
