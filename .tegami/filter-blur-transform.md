---
packages:
  takumi-core: minor
  takumi-raster: patch
---

# Filters run in the element's own space, as in Chrome

`filter` and `backdrop-filter` now run in the element's own axes at its scale, then turn and skew with it, as Chrome draws a filtered layer. Under `scale(0.5)`, `blur(16px)` blurs by 8 px. Under `rotate(45deg) scaleX(3)`, a blur spreads three times as far along the element's stretched axis as across it. A `drop-shadow()` offset turns and scales with the element too.

- `Affine::decompose_layer` splits a transform into the scale a filter runs at and the transform left to place the result.
- `Filter::reach` and `Filter::map_bounds` take that scale, and `expand_filter_bounds` maps bounds through the rest.
- `blur::blur_alpha_axes` blurs an alpha mask with a deviation for each axis.

```rust
let (scale, residual) = transform.decompose_layer();
// Under rotate(45deg) scaleX(3), scale is (3.0, 1.0) and residual turns by 45°.
let sigma = Point { x: 4.0 * scale.x, y: 4.0 * scale.y };

blur::blur_alpha_axes(&mut alpha, width, height, sigma);
```
