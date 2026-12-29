---
packages:
  takumi: patch
  takumi-core: patch
  takumi-pdf: patch
---

# Tables with short text render faster

Takumi no longer lays out a cell again to find its row's height when the text fits on one line. A PDF of a 2,150-row table renders in about a fifth less time.
