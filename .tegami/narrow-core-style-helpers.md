---
packages:
  takumi-core: major
  takumi: major
---

# Style helpers only takumi uses are crate-internal

These takumi-core items were public, reachable from the `takumi` crate's `prelude` through `style::*`, and are now crate-internal:

- `ComputedStyle::has_shape_mask`, `is_invisible`, `needs_offscreen_compositing`, `resolve_overflows`, and `clips_overflow`
- `Affine::is_invertible`
- `PageMarginKind::at_rule_name` and `PageMarginKind::ALL`
- `SizingContext::set_container_size`
- `WhiteSpace::pre_wrap` and `WhiteSpace::pre_line`
- `Size::is_auto` and `Size::as_length`, on the `Size` of `width` and `height`
- `SpacePair::from_pair` and `SpacePair::should_clip_content`
- `Sides::map_axis`
- `BreakBetween::forces_page_break`, `BreakBetween::avoids_page_break`, `BreakInside::avoids_page_break`, and `PageName::is_named`
- `MaxLines::has_auto`
- `Tag::to_bytes`
- `LUMA_WEIGHTS`, `SEPIA_WEIGHTS`, and `expand_filter_bounds`

#### Migration

These served takumi's own layout and paint, and most have no public replacement, including `SizingContext::set_container_size`, whose field is private. Where the type's fields are public, build the value or test the variant directly.

```diff
- let gap = SpacePair::from_pair(row, column);
+ let gap = SpacePair { x: row, y: column };
- if name.is_named() {
+ if name.get().is_some() {
```
