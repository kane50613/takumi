---
packages:
  takumi-core: major
  takumi: major
---

# Deprecated takumi-core items are removed

The items takumi 2 marked `#[deprecated]` are gone:

- The `with_<shorthand>` style setters, such as `Style::with_margin`. Call the setter without the `with_` prefix.
- `FontResource::subset_of` and `FontResource::subset_rank`.
- `Affine::transform_vector`.
- `StyleSheet::has_page_margin_rules`, which has no public replacement.
- The `SvgLineCap`, `SvgLineJoin`, and `SvgSpreadMethod` aliases.

#### Migration

```diff
- let style = Style::default().with_margin(margin);
+ let style = Style::default().margin(margin);

- let font = FontResource::new(bytes)
-   .override_info(FontOverride { weight: Some(700.0), ..Default::default() })
-   .subset_of("Noto Sans")
-   .subset_rank(1);
+ let font = FontResource::new(bytes).override_info(FontOverride {
+   family_name: Some("Noto Sans".into()),
+   weight: Some(700.0),
+   ..Default::default()
+ });

- let (x, y) = transform.transform_vector(dx, dy);
+ let (x, y) = (transform.a * dx + transform.c * dy, transform.b * dx + transform.d * dy);

- use takumi_core::resources::image::{SvgLineCap, SvgLineJoin, SvgSpreadMethod};
+ use takumi_core::{paint::SpreadMethod, style::{LineCap, LineJoin}};
```
