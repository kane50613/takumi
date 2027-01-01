---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Animated GIFs encode faster

The GIF encoder looks for pixels to clear only where a frame changed. A 300-frame animation encodes 8 to 21% faster on four threads, with byte-identical output.
