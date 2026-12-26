---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/wasm": patch
---

# Draw text and shadows faster in WebAssembly

Blending a translucent color now takes about half as long in WebAssembly. A page of text and a page of shadows each render in about half the time. Pixels and native builds are unchanged.
