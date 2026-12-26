---
packages:
  takumi-pdf: patch
---

# A page-margin box squeezed to no width keeps its content

A page-margin box that its neighbor leaves no room, such as `@top-right` beside `@top-left { width: 100% }`, now draws its content overflowing the box, as Chromium prints it. Before, it disappeared.
