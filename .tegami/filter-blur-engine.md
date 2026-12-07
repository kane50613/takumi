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
- SVG `feGaussianBlur` and `feDropShadow`
- `text-shadow` on decoration lines, where a run's underlines and overlines now blur together as one layer and its line-throughs as another
- shadows of bitmap glyphs in PDF output

Blurs with a deviation past 135 px match Chrome too. A filter's blur now reaches three deviations past its content, as in Chrome, instead of five.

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

Two more items are gone:

- `Error::InvalidRgbaBufferLength` and `Error::InvalidAlphaBufferLength`, since nothing returns them.
- The `rayon` feature of `takumi-core`, since the blur no longer runs on threads. The `rayon` feature of `takumi-raster` or `takumi` still parallelizes their other work, but not blur.

```diff
 [dependencies]
-takumi-core = { version = "0.39", features = ["rayon"] }
+takumi-core = "0.40"
```
