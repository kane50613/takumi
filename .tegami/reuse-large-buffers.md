---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
---

# PNG rendering on Alpine Linux is up to 1.9 times as fast

On musl Linux, a renderer with the default cache budget or a larger one keeps the large buffers of a PNG render for the next one, for images up to 2.8 megapixels. With four cores, Alpine draws 2,200 images per second instead of 1,200. Use one renderer for all requests to get this.
