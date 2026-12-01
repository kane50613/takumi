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

`takumi_core::blur::blur_alpha_region` is gone. Blur the whole mask with `blur_alpha` and read the pixels you need from it.

```diff
- let pixels = blur_alpha_region(&mask, mask_at, image, region, sigma);
+ // `pixels` holds `mask` drawn at `mask_at` into a transparent `image`
+ blur_alpha(&mut pixels, image.width as usize, image.height as usize, sigma);
```
