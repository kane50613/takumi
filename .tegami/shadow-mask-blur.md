---
packages:
  takumi-core: minor
  takumi-raster: patch
---

# Box and text shadows blur as Chrome draws them

Raster `box-shadow` and `text-shadow` now blur the way Chrome's software renderer does, so a shadow's falloff can shade a few levels differently from before.

- Each glyph casts its own blurred shadow, so the halos of neighbouring letters overlap and add up between them.
- An inset shadow is cast from the same area around the padding box as in Chrome. A large blur now lightens it slightly at the padding box edge, in SVG and PDF output too.
- A shadow whose glyph or shape lies wholly past the top or left edge of the image now blurs onto the image where its blur reaches.
- `ClipBox::round_radii` returns a box's corner radii when every corner is round.

#### Migration

`takumi_core::blur::blur_alpha_region` is gone, and the blur shadows use has no public replacement. The nearest is `ImageBlur::blur_region`, which blurs a region of a mask as `filter: blur()` does, so its result differs from a shadow's by a few levels. It reads its source at the origin, so ask for `region` relative to `mask_at`. The mask is no longer clipped to the image, which changes the result at the image's edges:

- The part of the region past the image holds the blur that spreads past the image's edge.
- A mask lying past the top or left edge blurs onto the image.

`pixels` is `None` in two cases where `blur_alpha_region` returned a transparent region:

- `ImageBlur::new` returns `None` for a deviation too small to blur.
- `blur_region` returns `None` when `mask` is not `mask_at.width` × `mask_at.height`.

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
+ let whole = Rect { left: 0, right: width as i64, top: 0, bottom: height as i64 };
+ let pixels = ImageBlur::new(Point { x: sigma, y: sigma })
+   .and_then(|blur| blur.blur_region(mask.as_chunks::<1>().0, width, height, whole, bounds))
+   .map(Vec::into_flattened);
```
