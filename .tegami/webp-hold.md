---
packages:
  takumi-raster: patch
---

# Preserve long WebP frame durations

WebP stores up to 16,777,215 ms in one frame. If a still image or a run of identical frames lasts longer, the encoder splits the delay across frames so the next image appears on time.

```rust
let frame = AnimationFrame::new(image, 18_000_000);

// Before, a five-hour hold lost about twenty minutes.
// The exported animation now shows the image for all five hours.
write_animated_webp(Cow::Owned(vec![frame]), &mut bytes, options)?;
```
