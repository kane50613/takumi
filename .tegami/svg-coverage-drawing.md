---
packages:
  takumi-core: minor
  takumi-raster: patch
---

# SVG images shade edges and gradients closer to Chromium

SVG images in raster output shade a few pixels differently, as Chromium does:

- A shape edge that falls between pixels can shade a pixel 1 to 2 levels differently from before.
- A padded gradient with a hard stop at its start paints the first stop's colour before it.
- A `pixelated` image whose texel edges land on pixel centers takes the texel before the edge.
- A `rect` without radii fills as a rect, so a fractional edge shades its pixel by the area the rect covers.

#### Migration

`SvgOp::Draw` has a new `rect` field. Set it to `true` only when `path` outlines a `rect` without radii, which then fills as a rect. Set it to `false` for any other path.

```diff
  SvgOp::Draw {
    path,
    fill,
    stroke,
    anti_alias,
+   rect: false,
  }
```
