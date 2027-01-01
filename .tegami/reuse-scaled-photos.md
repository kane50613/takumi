---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Cards with a photo draw more than twice as fast

A photo behind a card is scaled down once and reused when only the text changes. This covers `background-image`, which scaled the photo again for every image, and `<img>` with an odd width or height.
