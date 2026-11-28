---
packages:
  takumi-raster: patch
---

# Background blend modes on translucent pixels match Chromium

`background-blend-mode`, and `mix-blend-mode: color-dodge` and `color-burn`, now blend translucent pixels the way Chromium's Skia does, so their edges can shade a few levels differently:

- The separable modes, such as `multiply` and `lighten`, keep the dark levels a translucent layer used to round away.
- `hue`, `saturation`, `color`, and `luminosity` clip out-of-range colours as Chromium does.

```css
/* rgb(64 0 0 / 50%) over rgb(1 0 0) */
background-blend-mode: multiply;
/* Before: rgb(0 0 0) */
/* After: rgb(1 0 0), as in Chromium */
```
