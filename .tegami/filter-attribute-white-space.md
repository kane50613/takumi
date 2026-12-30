---
packages:
  takumi-core: patch
  takumi-svg: patch
---

# White space in SVG filter attributes survives

`renderSvg` wrote a tab or a line break in an attribute of a referenced filter as it is, and an XML reader turned it into a space. The output now writes them as character references, so the names of filter results stay the same.
