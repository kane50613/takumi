---
packages:
  takumi-raster: patch
---

# Downscaled images render as in Chrome

An image drawn at half its size or less on both axes now downscales the way Chrome does. This covers `<img>`, background and mask images, and SVG `<image>`. The image is first reduced by a power of two, and that smaller copy is then sampled bilinearly. Before, takumi averaged every source pixel under each output pixel, so edges and fine detail came out slightly different from Chrome.

An image drawn between half and full size now samples the original bilinearly, as in Chrome. `image-rendering: pixelated` still picks the nearest pixel.
