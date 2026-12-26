---
packages:
  takumi-pdf: patch
  takumi-core: patch
---

# Tagged PDFs with long tables take less time

Text drawn with an empty alternative, such as `content: "•" / ""`, searched the whole document once per box. A table with 8000 such rows now takes less than half the time.
