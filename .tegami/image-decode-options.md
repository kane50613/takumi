---
packages:
  takumi: minor
  takumi-core: minor
  "@takumi-rs/helpers": minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-js: minor
  takumi-pdf: minor
  takumi-paint: minor
---

# Set image decode limits per renderer

Set `imageLimits` on a `Renderer`, `PdfRenderer`, or `Painter` to skip large images, shorten animations, or accept panoramas wider than 8,192 pixels. Rust callers can pass `ImageLimits` to `CacheOptions::builder().image_limits(...)`.

```ts
// Before
const renderer = new Renderer();

// After
const renderer = new Renderer({
  imageLimits: { maxDimension: 12000, maxPixels: 24_000_000, maxAnimationFrames: 30 },
});
```

In `takumi-core`, `parse_svg_filter` and `FilterReference::filter` now take the `Cache` whose limits apply to the images inside the filter. `Filter::map_bounds`, `expand_filter_bounds`, `map_filter_bounds` and `map_filter_bounds_in_layer` take the `RenderContext` instead of its sizing.

#### Migration

```diff
- parse_svg_filter(markup, "blur", 200, 100)?;
+ parse_svg_filter(markup, "blur", 200, 100, &cache)?;
- expand_filter_bounds(filters, bounds, &context.sizing, transform);
+ expand_filter_bounds(filters, bounds, &context, transform);
```
