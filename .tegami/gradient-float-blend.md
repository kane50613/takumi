---
packages:
  takumi-raster: patch
---

# Translucent gradients blend before they round, as in Chromium

With the `dithering` option on, a translucent gradient now blends its colors with what lies beneath before rounding them, as Chromium does, where about half of its pixels used to come out one level off. The same holds without `dithering` for a gradient interpolated in a color space other than sRGB, and for an SVG gradient whose focal point or start circle sits off its center.

Without `dithering`, other gradients round as Skia rounds them without dithering. A stop color outside sRGB keeps its value past the alpha instead of clamping to it, and a translucent SVG gradient can shade a pixel a level differently.
