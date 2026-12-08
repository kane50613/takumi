---
packages:
  takumi-raster: patch
---

# Image draws past the 16-bit range pick one sampling precision, as Skia does

A smoothly scaled image whose draw maps past ±32767 image pixels now samples every pixel in floating point, as Skia's `SkImageShader` does for the whole draw. Before, only the pixels sampled past that range took floating point and the rest stayed in fixed point, so they could differ from Chrome by one level.
