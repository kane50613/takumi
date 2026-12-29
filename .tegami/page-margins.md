---
packages:
  takumi-core: patch
---

# PDF page margins use the CSS margin shorthand

When you set `@page { margin: 1cm 2cm }`, the PDF renderer applies the vertical and horizontal margins without allocating a list for the shorthand.
