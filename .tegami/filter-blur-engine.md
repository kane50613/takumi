---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-pdf: patch
---

# Filter blurs and drop shadows blur as Chrome draws them

Raster blurs now run the same box blur as Chrome's software renderer, so their falloff can shade a few levels differently from before. This covers:

- `filter: blur()` and `backdrop-filter: blur()`
- `filter: drop-shadow()`, whose shadow also reaches the canvas edge it moves away from
- SVG `feGaussianBlur` and `feDropShadow`
- `text-shadow` on underlines, overlines, and line-throughs, which now blur together as one layer
- shadows of bitmap glyphs in PDF output

A blur deviation past 135 px blurs a downscaled copy of the layer, as Chrome does. A filter layer reaches three deviations past its content instead of five.

#### Migration

`blur_rgba`, `blur_rgba_axes`, and `blur_alpha` in `takumi_core::blur` are gone. Blur through `ImageBlur`, which takes a deviation for each axis and any number of channels.

```diff
- blur_rgba(&mut pixels, width, height, sigma);
+ if let Some(blur) = ImageBlur::new(Point { x: sigma, y: sigma }) {
+   blur.blur(&mut pixels, width, height);
+ }
```

`Error::InvalidRgbaBufferLength` and `Error::InvalidAlphaBufferLength` are gone, since nothing returns them. The `rayon` feature of `takumi-core` is gone too, since the blur no longer runs on threads. Enable `rayon` on `takumi-raster` or `takumi` only for their other parallel work. It does not parallelize blur.
