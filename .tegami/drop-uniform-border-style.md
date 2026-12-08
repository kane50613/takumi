---
packages:
  takumi-core: minor
---

# Remove `BorderProperties::is_uniform_all_sides_style`

Nothing in takumi called it. Code that did can compare the four widths and styles itself.
