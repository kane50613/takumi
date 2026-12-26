---
packages:
  takumi-core: patch
---

# `circle()` and `ellipse()` clip paths accept position keywords

A `clip-path` such as `circle(40px at center)` or `ellipse(at left top)` was dropped, so nothing was clipped.
