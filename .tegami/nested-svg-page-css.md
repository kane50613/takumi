---
packages:
  takumi-core: patch
---

# Page CSS no longer resizes or moves an inner `<svg>`

An `svg` inside another now takes its `x`, `y`, `width`, and `height` from its attributes alone, as Chrome does, so a rule such as `svg { width: 200px }` no longer blows it up.
