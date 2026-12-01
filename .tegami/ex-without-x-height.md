---
packages:
  takumi-core: patch
---

# `ex` reads the `x` of a font without an x-height

For a font whose OS/2 table gives no x-height, `ex` is now the height of its `x`, or its ascent when it has no `x`, as in Chrome. It used to be half the font size.

`vertical-align: middle` reads the same x-height. So does the average character width when the font gives no average width and has no `x` to measure. Where a font has no x-height at all, `ex` stays half the font size, and `middle` now guesses 56% of the ascent, as Chrome does, where it used to shift by nothing. Where its x-height comes out negative, `ex` is also half the font size, while `middle` shifts by that negative height, as in Chrome.
