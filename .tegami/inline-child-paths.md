---
packages:
  takumi-core: patch
  takumi: patch
---

# Look up inline boxes directly

Layouts with images, floats or blocks inside a line can find each box from its position in the render tree. They no longer build a table of paths to every box on the line.
