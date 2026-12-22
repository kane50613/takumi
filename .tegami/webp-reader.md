---
packages:
  takumi-core: patch
  takumi-pdf: patch
  "@takumi-rs/wasm": patch
---

# WebAssembly reads WebP images faster and downloads 11 KB less

`@takumi-rs/wasm` and `takumi-pdf` now read WebP images and animations with Takumi's own decoder, which gives the same pixels as libwebp. The WebAssembly files take about 11 KB less with Brotli, and drawing most WebP images takes 5% to 60% less time there.
