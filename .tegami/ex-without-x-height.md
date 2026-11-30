---
packages:
  takumi-core: patch
---

# `ex` reads the `x` of a font without an x-height

For a font whose OS/2 table gives no x-height, `ex` is now the height of its `x`, or its ascent when it has no `x`, as in Chrome. It used to be half the font size.

`vertical-align: middle` and the average character width read the same x-height. Where a font has none at all, `middle` now guesses 56% of the ascent, as Chrome does, where it used to shift by nothing.
