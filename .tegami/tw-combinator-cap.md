---
packages:
  takumi-core: patch
---

# Deeply nested arbitrary variants are ignored

A `tw` class whose arbitrary variants nest more than three combinators, such as `[.a_&]:[&_p]:[&>*]:[&_b]:`, is now ignored. Matching such a selector walks the element's ancestors again at every level, so its cost grew with the tree's depth raised to the number of levels.
