---
packages:
  takumi-core: patch
---

# Interpolate registered numbers as Chrome does

A registered `<number>`, `<integer>`, `<percentage>` or `<angle>` custom property now blends through the same weighted sum as `<time>` and `<resolution>`, as Chrome does. Endpoints whose difference overflows still blend, and an `<integer>` rounds a half away from zero:

```diff
- --i: -1   /* halfway from -2 to -1 */
+ --i: -2
```
