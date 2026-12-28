---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# JPEG images decode in half the time in the WASM build

The WASM build decodes JPEG images about twice as fast and is smaller. Colors now match Chrome's, which moves a pixel by a few levels out of 255 in some images. A damaged JPEG draws the part that can be read, or reports that it failed to load.
