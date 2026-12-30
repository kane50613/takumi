---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Fonts with `cache: "none"` leave every renderer

A document can be prepared by one renderer and rendered by another. A font with `cache: "none"` stayed in the renderer that prepared it. Now both let it go once the render settles, and the next render that lists the font loads it with its own loader. A document that nobody renders lets its fonts go when it is garbage collected.
