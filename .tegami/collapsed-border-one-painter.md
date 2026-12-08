---
packages:
  takumi-core: minor
---

# Remove `SideBand`, `BorderProperties::side_bands`, and `BorderProperties::append_side_polygon_commands_at`

The table painter draws collapsed borders, so nothing in takumi called them. A box in a collapsed table now paints a `background-clip: border-area` mask with mitred corners, as any other box does.

#### Migration

A caller that painted a border through them paints it with `BoxBorderPainter`. Takumi has no replacement for the per-side band polygons, so a caller that read them computes that geometry from `BorderProperties`' widths and radii.

```diff
-for side in [BorderSide::Top, BorderSide::Right, BorderSide::Bottom, BorderSide::Left] {
-  border.append_side_polygon_commands_at(side, &mut path, border_box, offset);
-}
+BoxBorderPainter::new(&border, border_box).paint(offset, device);
```
