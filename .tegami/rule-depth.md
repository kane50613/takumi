---
packages:
  takumi-core: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# CSS rule objects can nest up to 75 levels

The outermost rule counts as the first level. Each rule in `rules` and each keyframe in `steps` counts as one more. Deeper objects now return an error that names the limit.
