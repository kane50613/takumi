---
packages:
  takumi-core: patch
---

# Require a unit on a `<time>`

A unitless `0` is no longer a `<time>`, as in Chrome. `animation-duration: 0` and `animation-delay: 0` are invalid, a registered `<time>` custom property rejects `0`, and `animation: 0 fade` reads the `0` as the iteration count:

```diff
- animation: 0 fade   /* a duration of 0s, played once */
+ animation: 0 fade   /* the initial duration, played 0 times */
```
