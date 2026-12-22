---
packages:
  takumi-pdf: patch
---

# Lossless and transparent WebP images render in a PDF

A WebP image that is lossless or has an alpha channel now renders. Before, most of them failed with `RuntimeError: unreachable`, while opaque lossy ones rendered.
