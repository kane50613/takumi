---
packages:
  takumi-core: patch
---

# CMYK and YCCK JPEGs draw in their own colors

A CMYK or YCCK JPEG now converts to RGB as Chrome converts it. Before, its black channel was read as alpha, so black turned transparent and other colors came out wrong.
