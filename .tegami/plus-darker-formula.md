---
packages:
  takumi: patch
  takumi-raster: patch
---

# `plus-darker` blends translucent colors more precisely

Translucent pixels drawn with `mix-blend-mode: plus-darker` or `background-blend-mode: plus-darker` can change by a few levels out of 255.
