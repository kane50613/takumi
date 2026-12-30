---
packages:
  takumi-core: patch
  takumi-svg: patch
---

# SVG output keeps only the filter attributes that draw something

For a `filter: url(data:image/svg+xml,…)`, `renderSvg` now writes the attributes that the filter reads. An `xlink:href` on `<feImage>` becomes `href`, which an XML reader accepts.
