---
packages:
  takumi-pdf: patch
  takumi-paint: patch
  "@takumi-rs/helpers": patch
---

# WebAssembly starts faster in Node.js

`takumi-pdf` and `takumi-paint` no longer load Node.js's HTTP client to start their WebAssembly module, and `@takumi-rs/helpers` builds its `Intl.Segmenter` on first use.
