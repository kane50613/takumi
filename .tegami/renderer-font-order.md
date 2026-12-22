---
packages:
  takumi-js: patch
---

# Keep font fallback in the order passed to `new Renderer()`

The first render still loads fonts in parallel. If two faces match the same text, the order in `fonts` now decides which one draws it, even when the second file downloads first.
