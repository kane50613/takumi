---
packages:
  takumi-core: patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/core": patch
---

# Speed up text wrapping and capitalization

The WebAssembly renderer reuses the runtime's word and grapheme segmenters across renders. It can wrap plain ASCII text without calling JavaScript for each character. All renderers now use less temporary memory when finding line breaks in mixed scripts.
