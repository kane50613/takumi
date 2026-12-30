---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
  takumi: minor
  takumi-paint: minor
---

# Image limits account for the work each filter does

A raster image can now use 4,294,967,296 units of drawing work, twice the previous allowance. Backgrounds and offscreen layers count toward the total. SVG convolution and noise filters count their samples. CSS and SVG blurs count the pixels written at each resolution.

A render that exceeds the allowance returns `TooManyPixels`. The largest output image still has 67,108,864 pixels.
