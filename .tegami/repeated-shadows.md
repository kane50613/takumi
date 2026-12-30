---
packages:
  takumi-pdf: minor
---

# PDFs reuse the shape of repeated text shadows

Several shadows on the same text can share one mask when they have the same blur radius. Each shadow keeps its own color and position. The edges of overlapping shadows can look slightly different.
