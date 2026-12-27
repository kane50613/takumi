---
packages:
  takumi-core: patch
---

# A GIF without a width or height no longer stops the render

A GIF whose header gives a width or height of 0 is now treated as an image that failed to load, and the rest of the document renders.
