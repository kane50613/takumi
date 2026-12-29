---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
---

# Read finished layouts directly

Painting an image and drawing a PDF page now read the same geometry that layout committed. Finishing a document no longer copies every box into a second output array.
