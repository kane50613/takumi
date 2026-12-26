---
packages:
  takumi-core: patch
  "@takumi-rs/wasm": patch
---

# Blur faster in WebAssembly

`filter: blur()` takes about a third less time in WebAssembly, and box shadows about a seventh less. Pixels and native builds are unchanged.
