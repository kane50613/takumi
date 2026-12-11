---
packages:
  takumi-core: minor
---

# Trim takumi-core's public API to what callers use

takumi-core no longer exposes helpers that only its own renderers call. None of them is reachable from the `takumi` crate's `prelude`.

- `blur_rgba` and `BoxPainter::paints_decorations` are removed.
- These are crate-internal now: `Size::zip_map`, `ComputedLayout::padding_box_width` and `padding_box_height`, `MatchedDeclarationsView::layered_normal` and `unlayered_normal`, and the painter's `block_placement`, `line_baselines`, `background_fragments`, `in_layer`, `paint_glyphs`, and both `paint_mask` methods.
- `Affine::transform_vector` and `StyleSheet::has_page_margin_rules` are deprecated and will be removed in v3.

#### Migration

Blur with `blur_rgba_axes`, which takes a sigma per axis.

```diff
- blur_rgba(&mut pixels, width, height, sigma);
+ blur_rgba_axes(&mut pixels, width, height, Point { x: sigma, y: sigma });
```
