---
packages:
  takumi: minor
  takumi-core: minor
---

# Resolve computed lengths with a zoom

A computed style holds only CSS px, percentages, and calculations of the two, so `Length::used_px(zoom, basis)` resolves one with the number of device pixels per CSS px. Functions that read computed values now take that `zoom` in place of a `SizingContext`. `ResolvedStyle` gives it as `zoom()`, next to `font_size()` and `current_color()`.

`used_px` reads computed lengths only. The lengths in the `style` of a `ResolvedStyle` are computed. A length you build or parse yourself is not, and a unit such as `em` would read as zero there. Call `Length::to_px` for those, which takes a `SizingContext` as before.

```rust
// From a box's computed style
let left = context.style.box_data.padding_left.used_px(context.zoom(), basis);

// From a length of your own, such as `Length::Em(2.0)`
let indent = length.to_px(&sizing, basis);
```

#### Migration

| Before                                          | After                                       |
| ----------------------------------------------- | ------------------------------------------- |
| `context.sizing.font_size`                      | `context.font_size()`                       |
| `context.current_color`                         | `context.current_color()`                   |
| `style.local_transform(width, height, &sizing)` | `context.local_transform(width, height)`    |
| `source.size(&sizing)`                          | `source.size(zoom)`                         |
| `intrinsic.scale(&sizing)`                      | `intrinsic.scale(zoom)`                     |
| `conic.resolve_center(width, height, &sizing)`  | `conic.resolve_center(width, height, zoom)` |
| `anchor.resolve(&sizing, width, height)`        | `anchor.resolve(zoom, width, height)`       |
| `pair.to_px(&sizing, width, height)`            | `pair.used_px(zoom, width, height)`         |
| `align.resolve(&sizing, line_height)`           | `align.resolve(zoom, line_height)`          |

`Filter::reach` is gone. `Size::as_length` and `MaxSize::as_length` return `Option<&Length>`. `Filter::map_bounds`, `expand_filter_bounds`, `map_filter_bounds`, and `map_filter_bounds_in_layer` still take a `SizingContext`, but are deprecated for the functions with the same name and `_at`.
