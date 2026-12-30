---
packages:
  takumi: patch
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/core": patch
---

# Lossy WebP animations keep transparent pixels

Native WebP animations now preserve each frame's alpha channel when you set `quality`.

Native builds now read and write WebP with Takumi's own code instead of libwebp. A lossless file holds the same pixels as before. A lossy file at the same `quality` looks slightly different. The bytes of both change, so compare decoded pixels when you test across versions.

In Rust, `AnimatedWebpOptions::speed` still exists, but the encoder ignores it.

```rust
let mut options = AnimatedWebpOptions::default();
options.speed = Some(0);

// Before
// The encoder spent less time and wrote a larger file.

// After
// The file is the same at every speed.
```
