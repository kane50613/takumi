---
packages:
  takumi-core: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Shape text with smaller tables

The WebAssembly download is 18 KB smaller with Brotli. The font crates read their lookups, syllable rules, and Unicode data through shared code and packed tables. Text and glyphs come out the same.
