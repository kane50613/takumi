---
packages:
  takumi-core: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
  takumi-pdf: patch
---

# Many fonts register quickly

Registering a font no longer copies the fonts a renderer already holds. Renders that list many fonts finish sooner and take less memory. A render that runs while a font is added keeps the fonts it started with.
