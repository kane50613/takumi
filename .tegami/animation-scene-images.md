---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
---

# Animations with many scenes and images take less memory

The scenes of an animation now share one list of images.
