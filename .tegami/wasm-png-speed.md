---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/wasm": patch
---

# PNG encoding in WebAssembly is as fast as in 2.22 again

In `@takumi-rs/wasm` 2.23, encoding a photo-like image to PNG took about 1.5 times as long. The PNG bytes are the same as before.
