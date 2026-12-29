---
packages:
  takumi-pdf: patch
---

# Finish PDF content streams without allocating a replacement

Pages, masks and patterns now pass their finished drawing commands directly to the enclosing object. The PDF bytes stay the same.
