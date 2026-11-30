---
packages:
  takumi-raster: patch
---

# Blend modes on translucent pixels shade closer to Chromium

`mix-blend-mode` and `background-blend-mode`, in HTML and in SVG, and `feBlend` now blend translucent pixels closer to Chromium. Their edges can shade a level or a few differently, and dark levels a translucent layer used to round away now stay.

```css
background-color: rgb(1 0 0);
background-image: linear-gradient(rgb(64 0 0 / 50%), rgb(64 0 0 / 50%));
background-blend-mode: multiply;
/* Before: rgb(0 0 0) */
/* After: rgb(1 0 0) */
```
