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

`takumi_core::blur::blur_alpha_region` is gone. Draw the mask into a transparent buffer the size of the image, blur that buffer with `blur_alpha`, and copy the region out of it. The part of the region past the image stays transparent, as it did before.

```diff
- let pixels = blur_alpha_region(&mask, mask_at, image, region, sigma);
+ let (width, height) = (image.width as usize, image.height as usize);
+ let mut image_pixels = vec![0u8; width * height];
+ for y in mask_at.top.max(0)..mask_at.bottom().min(height as i32) {
+   for x in mask_at.left.max(0)..mask_at.right().min(width as i32) {
+     let from = (y - mask_at.top) as usize * mask_at.width as usize + (x - mask_at.left) as usize;
+     image_pixels[y as usize * width + x as usize] = mask[from];
+   }
+ }
+ blur_alpha(&mut image_pixels, width, height, sigma);
+ let mut pixels = vec![0u8; region.width as usize * region.height as usize];
+ for y in region.top.max(0)..region.bottom().min(height as i32) {
+   for x in region.left.max(0)..region.right().min(width as i32) {
+     let to = (y - region.top) as usize * region.width as usize + (x - region.left) as usize;
+     pixels[to] = image_pixels[y as usize * width + x as usize];
+   }
+ }
```
