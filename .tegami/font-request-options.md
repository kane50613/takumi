---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Font downloads take only the documented `images` options

Fonts and `@font-face` files download with the `fetch`, `timeout`, `maxBytes` and `allowUrl` of `images`. Other properties of that object stay out of the font request.
