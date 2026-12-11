---
packages:
  takumi-core: minor
  takumi-raster: patch
---

# SVG filters read past the filter region and the canvas edge

An SVG `filter: url(...)` now reads its source wherever its primitives reach, so a blur near the edge of the canvas or the filter region blurs what lies past it instead of fading to transparent there. Before, the filter saw only the part of the element inside both.

- A primitive without `x`, `y`, `width`, or `height` defaults to the union of the subregions it reads, so an `feOffset` after another primitive keeps that primitive's subregion.
- A primitive's result is cut to its subregion within the filter region. An `feOffset` result past the filter region is now cut too.

#### Migration

`Filter::map_bounds` and `map_filter_bounds` take the reference box of the content they filter, and `Filter::reach` returns `None` for a reference filter and no longer takes a scale.

```diff
- filter.map_bounds(bounds, &sizing, scale, MapDirection::Reverse)
+ filter.map_bounds(bounds, &sizing, scale, reference_box, MapDirection::Reverse)
```
