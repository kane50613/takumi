---
packages:
  takumi-core: patch
---

# `ex` reads the `x` of a font without an x-height

For a font whose OS/2 table gives no x-height, `ex` is now the height of its `x`, or its ascent when it has no `x`, as in Chrome. It used to be half the font size.

Two other measurements follow the same x-height.

- `vertical-align: middle` centres on half of it.
- The average character width falls back to it when the font gives no average width and has no `x` to measure.

Two cases still fall back.

- Where a font has no x-height at all, `ex` stays half the font size, and `middle` centres on half of 56% of the ascent, as Chrome does. It used to centre on the baseline.
- Where the x-height comes out negative, `ex` is also half the font size, and `middle` centres half that height below the baseline, as in Chrome.
