---
packages:
  takumi-raster: patch
---

# Downscaled images and bitmap glyphs render as in Chrome

These draws now scale down the way Chrome does.

- `<img>`, background and mask images, and SVG `<image>` drawn at about half their size or less on both axes come out with the detail and edge softness Chrome gives them. takumi used to average every source pixel under each output pixel, which looked slightly different.
- The same images drawn between about half and full size sample the original bilinearly, as in Chrome, so they are a little sharper than before.
- Emoji and other bitmap glyphs drawn smaller than their strike scale as Chrome scales them, so their edges can change.

`image-rendering: pixelated` still picks the nearest pixel.
