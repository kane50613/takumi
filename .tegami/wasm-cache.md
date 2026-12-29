---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/helpers": patch
  "@takumi-rs/wasm": patch
  takumi-paint: patch
  takumi-pdf: patch
  takumi-js: patch
---

# WebAssembly renderers keep a smaller cache by default

Each WebAssembly renderer now keeps 8 MiB of cached resources by default, down from 128 MiB. This leaves more room for rendering on workers with limited memory. A large collection of images or fonts may need to load again sooner. Native renderers still default to 128 MiB. An explicit `cache.maxBytes` still takes precedence.
