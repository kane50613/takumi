---
packages:
  takumi-core: patch
---

# Drop negative values where Chrome drops them

A negative length in `gap`, `border-radius`, `flex-basis`, `outline-width`, `-webkit-text-stroke-width`, `background-size`, `mask-size`, a shadow's blur, `blur()`, or a `circle()`, `ellipse()` or `inset()` radius now makes the declaration invalid, as in Chrome. A math function in these properties computes to 0 or more.
