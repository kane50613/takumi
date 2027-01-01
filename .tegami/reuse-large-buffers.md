---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
---

# PNG rendering on Alpine Linux is up to 1.9 times as fast

A renderer keeps the large buffers of a PNG render for the next one. With four cores, Alpine draws 2,200 images per second instead of 1,180, and other Linux systems 2,870 instead of 2,410. Use one renderer for all requests to get this.
