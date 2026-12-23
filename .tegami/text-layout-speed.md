---
packages:
  takumi-core: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Lay out text faster

Takumi keeps the plan it shapes a font's text with for every size and render, and does less work per character, glyph and border. Pages with a lot of text render about 10% faster.
