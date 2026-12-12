---
packages:
  takumi-raster: major
  takumi: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-js: major
---

# `dithering: "floyd-steinberg"` is removed

`"floyd-steinberg"` was an alias of `"ordered-bayer"` and now fails as an unknown dithering algorithm. In Rust, `DitheringAlgorithm::FloydSteinberg` is gone. Pass `"ordered-bayer"` for the same output.

#### Migration

```diff
- await render(node, { dithering: "floyd-steinberg" });
+ await render(node, { dithering: "ordered-bayer" });
```

```diff
- DitheringAlgorithm::FloydSteinberg
+ DitheringAlgorithm::OrderedBayer
```
