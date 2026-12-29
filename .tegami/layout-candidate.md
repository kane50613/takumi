---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
---

# Keep one layout candidate per box

When a box continues onto another page, its parent already holds the fragment it chose. Layout now keeps only the latest candidate for reuse. A box that resumes at a different break still lays out again.
