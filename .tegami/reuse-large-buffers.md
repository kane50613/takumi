---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
---

# PNG rendering on Alpine Linux is up to 1.9 times as fast

On musl Linux, a renderer keeps the large buffers of a PNG render for the next one inside its default cache budget. With four cores, Alpine draws 2,200 images per second instead of 1,200. Use one renderer for all requests to get this.
