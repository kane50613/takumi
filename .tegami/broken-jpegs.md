---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# Broken JPEG images draw what they hold or fail to load

Some damaged JPEG images now draw the part that can be read, or report that they failed to load. The colors of other JPEG images can differ by one level out of 255.
