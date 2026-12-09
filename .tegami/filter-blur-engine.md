---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-pdf: patch
---

# Shadows and blurs shade as Chrome draws them

Raster shadows and blurs now shade as Chrome's software renderer shades them, so their falloff can differ from before by a few levels. This covers:

- `box-shadow` and `text-shadow`
- `filter: blur()` and `backdrop-filter: blur()`
- `filter: drop-shadow()`, whose shadow also reaches the canvas edge it moves away from
- SVG `feGaussianBlur` and `feDropShadow`, whose offset can now land between pixels
- `text-shadow` on decoration lines, where a run's underlines and overlines now blur together as one layer and its line-throughs as another
- shadows of bitmap glyphs in PDF output

Each glyph now casts its own blurred shadow, so the halos of neighbouring letters overlap and add up between them. An inset shadow is cast from the same area around the padding box as in Chrome, so a large blur lightens it slightly at the padding box edge, in SVG and PDF output too. A shadow whose glyph or shape lies wholly past the top or left edge of the image now blurs onto the image where its blur reaches.

Blurs with a deviation past 135 px come within two levels of Chrome. A filter's blur now reaches three deviations past its content, as in Chrome, instead of five.

A transformed element's blurs scale with it along each axis. Under `scale(0.5)`, `blur(16px)` blurs by 8 px, and under `scaleX(3)` a decoration's `text-shadow` blurs three times as far across as down. A `drop-shadow()` offset under a transform can land between pixels, as in Chrome.

`text-shadow` on text with decoration lines now paints in Chrome's order: the glyphs' shadows, the underlines and overlines with their shadows, the glyphs, then the line-throughs with theirs.

`Affine::map_deviation` maps a blur's deviations from local px to device pixels, and `ClipBox::round_radii` returns a box's corner radii when every corner is round.

#### Migration

`blur_rgba`, `blur_rgba_axes`, `blur_alpha`, and `blur_alpha_region` in `takumi_core::blur` are gone. Blur through `ImageBlur`, which takes a deviation for each axis and pixels of any number of channels. An alpha buffer becomes one-channel pixels with `as_chunks_mut::<1>()`.

```diff
- blur_rgba(&mut pixels, width, height, sigma);
- blur_alpha(&mut alpha, width, height, sigma);
+ if let Some(blur) = ImageBlur::new(Point { x: sigma, y: sigma }) {
+   blur.blur(&mut pixels, width, height);
+   blur.blur(alpha.as_chunks_mut::<1>().0, width, height);
+ }
```

`blur_alpha_region` has no public replacement for the blur shadows use. The nearest is `ImageBlur::blur_region`, which blurs a region of a mask as `filter: blur()` does, so its result differs from a shadow's by a few levels. It reads its source at the origin, so ask for `region` relative to `mask_at`. The mask is no longer clipped to the image, so the part of the region past the image holds the blur that spreads past its edge, and a mask lying past the top or left edge blurs onto the image.

```diff
- let pixels = blur_alpha_region(&mask, mask_at, image, region, sigma);
+ let (dx, dy) = (i64::from(mask_at.left), i64::from(mask_at.top));
+ let bounds = Rect {
+   left: i64::from(region.left) - dx,
+   right: i64::from(region.right()) - dx,
+   top: i64::from(region.top) - dy,
+   bottom: i64::from(region.bottom()) - dy,
+ };
+ let (width, height) = (mask_at.width as usize, mask_at.height as usize);
+ let pixels = ImageBlur::new(Point { x: sigma, y: sigma })
+   .and_then(|blur| blur.blur_region(mask.as_chunks::<1>().0, width, height, bounds))
+   .map(Vec::into_flattened);
```

`pixels` is `None` where `blur_alpha_region` returned a transparent region, either because the deviation is too small to blur or because `mask` is not `mask_at.width` × `mask_at.height`.

`Error::InvalidRgbaBufferLength` and `Error::InvalidAlphaBufferLength` are gone too, since nothing returns them.

The `rayon` feature no longer runs blurs on threads. It still parallelizes the rest of its work.
