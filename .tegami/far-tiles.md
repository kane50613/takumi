---
packages:
  takumi-raster: patch
---

# Backgrounds on very wide boxes render at once

A background that reaches past its box, such as `background-size: cover`, could take seconds and gigabytes of memory on a box millions of pixels wide, or fail to render. It now takes only what the picture shows of it.
