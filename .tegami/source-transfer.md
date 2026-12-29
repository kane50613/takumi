---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Renderers keep fewer copies of one-off documents

When you render different documents from HTML or JSON strings in succession, the renderer now releases each parsed tree after drawing it. Preparing a document first still lets the next render use that tree. If you draw the same document repeatedly, the renderer keeps its parsed tree for reuse.
