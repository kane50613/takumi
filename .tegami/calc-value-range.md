---
packages:
  takumi-core: patch
---

# Compute math functions into a non-negative property's range

A math function in a property CSS keeps non-negative now computes to 0 or more, as in Chrome. `width: calc(1px * -infinity)` computes to `0px`, and `padding-left: calc(10% - 100px)` no longer resolves to a negative padding.
