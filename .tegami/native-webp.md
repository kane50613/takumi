---
packages:
  takumi: patch
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/core": patch
---

# Lossy WebP animations keep transparent pixels

Native WebP animations now preserve each frame's alpha channel when you set `quality`.

Takumi now reads and writes WebP with its own code in native builds too, which makes `@takumi-rs/core` about 290 KB smaller. Lossless files are about a fifth smaller and hold the same pixels. Their bytes change, so compare decoded pixels when you test across versions. A lossy file at the same `quality` keeps more detail and is about 9% larger on photos. Lower `quality` a little if you need the earlier size.

Rust callers can still pass `AnimatedWebpOptions::speed`. The encoder now ignores it.

```rust
AnimatedWebpOptions { speed: Some(0), ..Default::default() }

// Before
// The encoder spent less time and wrote a larger file.

// After
// The file is the same at every speed.
```
