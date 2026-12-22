---
packages:
  "@takumi-rs/wasm": patch
---

# Wasm reads back lossless WebP images and animations

Rendering an image or background from a lossless WebP could fail with `attempted to take ownership of Rust value while it was borrowed`. This also affected WebP files produced by `render` and `renderAnimation`.
