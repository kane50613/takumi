---
packages:
  takumi-pdf: patch
---

# Reduce memory use when embedding transparent images

PDF rendering reuses the decoded PNG or WebP buffer for color samples when separating the transparency mask.
