---
packages:
  takumi-core: minor
---

# Collapsed table cells clip `background-clip: border-area` to mitred corners

A cell or row in a `border-collapse: collapse` table with `background-clip: border-area` now clips its background to the border area with mitred corners, as any other box does. Rust callers of `SideBand`, `BorderProperties::side_bands`, and `BorderProperties::append_side_polygon_commands_at` must move off them, because they are removed.

#### Migration

`append_side_polygon_commands_at` only added each side's polygon to a `Vec<Command>` and painted nothing. A caller that filled that path to draw the border paints it with `BoxBorderPainter` instead, which draws each side in its own style and color.

```diff
-let mut path = Vec::new();
-for side in [BorderSide::Top, BorderSide::Right, BorderSide::Bottom, BorderSide::Left] {
-  border.append_side_polygon_commands_at(side, &mut path, border_box, offset);
-}
-// ...then filled `path` with one color
+BoxBorderPainter::new(&border, border_box).paint(offset, device);
```

A caller that used the polygons for something other than painting the border has no replacement in takumi. It computes them from `BorderProperties`: each side's width and the corner radii give the band, and the side's `border-style` decides how it splits, such as `double` drawing two bands a third of the width each with a gap between them.
