---
packages:
  takumi-pdf: patch
---

# PDFs with photos use less memory

Rendering a PDF reuses the original image bytes and needs less temporary memory when a filter changes the pixels.
