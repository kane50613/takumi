---
packages:
  takumi: patch
---

# WASM renderers share font and cache methods

The image, PDF and paint renderers accept the same font registrations and cache options as before. You can keep using `registerFont`, `unregisterFont` and `clearFonts` on each renderer.
