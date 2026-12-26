---
packages:
  takumi-core: patch
---

# Paint flex and grid items in `order`

`order` moved flex and grid items but they still painted in document order, so an overlapping item could cover one that comes after it. Images, SVG and PDF now paint them in order-modified document order, as browsers do.
