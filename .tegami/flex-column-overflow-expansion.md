---
packages:
  takumi-core: patch
---

# A column flex item no longer covers an item whose overflow continues on the next page

In a column flex container, an item that grows when it breaks across pages now pushes the next item down even when its own content overflows past its end onto a later page. Before, the next item kept its unbroken position and painted over the grown item.
