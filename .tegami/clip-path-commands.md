---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# Clip paths count toward the paint limit in PDFs

A PDF writes a `clip-path` path again for every element it clips, so each copy now counts toward the paint commands of the document. Past the limit the clipped content is left out and the render reports a warning.
