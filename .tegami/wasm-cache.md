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

The default `cache.maxBytes` drops from 128 MiB to 32 MiB per WebAssembly renderer. This leaves more memory for drawing on workers with limited memory. If you reuse many large images or fonts, the renderer may have to load them again sooner. Native renderers still default to 128 MiB. Your own `cache.maxBytes` setting still takes precedence.
