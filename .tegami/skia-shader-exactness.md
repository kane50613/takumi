---
packages:
  takumi-raster: patch
---

# Transformed images and gradients sample as in Chromium

Transformed images, gradients, and SVG filter regions in raster output now sample as Chromium samples them:

- A few pixels of a transformed image or gradient can shade a level differently.
- An image or gradient scaled down so far that its determinant falls below about `1.2e-7` now draws, such as a gradient in an SVG whose `viewBox` is 100,000 units wide drawn at 20 px.
- An SVG filter region or primitive subregion with a fractional edge keeps the pixel that edge cuts.
