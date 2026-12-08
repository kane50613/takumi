---
packages:
  takumi-core: minor
---

# Remove `SideBand`, `BorderProperties::side_bands`, and `BorderProperties::append_side_polygon_commands_at`

The table painter draws collapsed borders, so nothing in takumi called them. A box in a collapsed table now paints a `background-clip: border-area` mask with mitred corners, as any other box does.
