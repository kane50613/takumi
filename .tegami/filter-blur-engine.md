---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-pdf: patch
---

# Filter blurs and drop shadows blur as Chrome draws them

Raster blurs now shade as Chrome's software renderer shades them, so their falloff can differ from before by a few levels. This covers:

- `filter: blur()` and `backdrop-filter: blur()`
- `filter: drop-shadow()`, whose shadow also reaches the canvas edge it moves away from
- SVG `feGaussianBlur` and `feDropShadow`, whose offset can now land between pixels
- `text-shadow` on decoration lines, where a run's underlines and overlines now blur together as one layer and its line-throughs as another
- shadows of bitmap glyphs in PDF output

Blurs with a deviation past 135 px come within two levels of Chrome. A filter's blur now reaches three deviations past its content, as in Chrome, instead of five.

A transformed element's blurs scale with it along each axis. Under `scale(0.5)`, `blur(16px)` blurs by 8 px, and under `scaleX(3)` a decoration's `text-shadow` blurs three times as far across as down. A `drop-shadow()` offset under a transform can land between pixels, as in Chrome.

`text-shadow` on text with decoration lines now paints in Chrome's order: the glyphs' shadows, the underlines and overlines with their shadows, the glyphs, then the line-throughs with theirs.

`Affine::map_deviation` maps a blur's deviations from local px to device pixels.

#### Migration

`blur_rgba`, `blur_rgba_axes`, and `blur_alpha` in `takumi_core::blur` are gone. Blur through `ImageBlur`, which takes a deviation for each axis and pixels of any number of channels. An alpha buffer becomes one-channel pixels with `as_chunks_mut::<1>()`.

```diff
- blur_rgba(&mut pixels, width, height, sigma);
- blur_alpha(&mut alpha, width, height, sigma);
+ if let Some(blur) = ImageBlur::new(Point { x: sigma, y: sigma }) {
+   blur.blur(&mut pixels, width, height);
+   blur.blur(alpha.as_chunks_mut::<1>().0, width, height);
+ }
```

`Error::InvalidRgbaBufferLength` and `Error::InvalidAlphaBufferLength` are gone too, since nothing returns them.

The `rayon` feature no longer runs blurs on threads. It still parallelizes the rest of its work.
