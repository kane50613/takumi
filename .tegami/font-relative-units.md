---
packages:
  takumi-core: minor
---

# Support the `ic`, `cap`, `rex`, `rch`, `ric` and `rcap` units

`ic` reads the advance of `水`, `cap` the cap height of the font, and the `r` units the same metrics of the root element's font. A font without an x-height now gives `ex` and `vertical-align: middle` the height of its `x` glyph or its ascent, as Chrome does, instead of 0.
