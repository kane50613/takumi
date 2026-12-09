---
packages:
  takumi-core: minor
  takumi-raster: patch
---

# Filter blurs scale with the element's transform

`filter: blur()`, `drop-shadow()`, and `backdrop-filter: blur()` now scale with the element's transform, as in Chrome. Under `scale(0.5)`, `blur(16px)` blurs by 8 px, and under `scaleX(3)` a blur spreads three times as far across as down. A `drop-shadow()` offset turns and scales with the element too.

`Affine::map_deviation` maps a blur's deviations from local px to device pixels, and `blur::blur_alpha_axes` blurs an alpha mask with a deviation for each axis.

```rust
let sigma = Affine::scale(3.0, 1.0).map_deviation(Point { x: 4.0, y: 4.0 });
// sigma is (12.0, 4.0): the blur spreads three times as far across as down.
blur::blur_alpha_axes(&mut alpha, width, height, sigma);
```
