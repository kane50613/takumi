---
packages:
  takumi-core: minor
---

# Support the `ic`, `cap`, `rex`, `rch`, `ric` and `rcap` units

`ic` reads the advance of `水`, `cap` the cap height of the font, and the `r` units the same metrics of the root element's font. A font without an x-height now gives `ex` and `vertical-align: middle` the height of its `x` glyph or its ascent, as Chrome does, instead of 0.

A registered custom property's `initial-value` is now independent of the element as Chrome reads it, from its units. A viewport unit such as `10vw` registers, and any length relative to the font or a query container is rejected, including `calc(1cap - 1ic)`, which cancels out.

A registered custom property in a root-relative unit, such as `10rex`, makes a cycle with `font-size` on the root, as `rem` did. `lh` in a universal `*` custom property now makes a cycle with `line-height`, and `rlh` no longer does.
