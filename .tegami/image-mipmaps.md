---
packages:
  takumi-raster: patch
---

# Downscaled images and bitmap glyphs render closer to Chrome

These draws now scale down the way Chrome usually does.

- `<img>`, background and mask images, and SVG `<image>` drawn at about half their size or less on both axes come out with the detail and edge softness Chrome gives them. takumi used to average every source pixel under each output pixel, which looked slightly different.
- The same images drawn between about half and full size sample the original bilinearly, as in Chrome, so they are a little sharper than before.
- Emoji and other bitmap glyphs drawn smaller than their strike scale as Chrome scales them, so their edges can change.

Some draws still differ from Chrome.

- A JPEG scales from its full-size pixels, where Chrome can decode it at a smaller size.
- An image takumi already decoded at its box size scales from that smaller copy.
- A background image under a CSS transform scales in two steps, at the box size and then at the transform.
- A very large image drawn partly scales as a whole, where Chrome cuts out the visible part first.

`image-rendering: pixelated` still picks the nearest pixel.
