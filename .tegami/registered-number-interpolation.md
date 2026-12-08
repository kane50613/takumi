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

These values now keep double precision, so an easing that overshoots past the float range gives a number instead of `inf`. The element still reads the sample capped at the float range, because the cascade parses it again as a literal, where Chrome keeps the 6e+38 it interpolates. They also compute and serialize as in Chrome:

- A large number serializes in exponent form, so `1e20` computes to `1e+20` instead of `100000000000000000000`.
- An `<integer>` written as a literal stays an integer, and one computed from a math function serializes as a number, so `calc(3000000)` computes to `3e+06`.
- An angle clamps to `2.86708e+15deg`.
- A math function can read the element's font, so `calc(1em / 1px)` computes to the font size in px.

```diff
  /* --n from 0 to 3e38, sampled where the easing reaches 2 */
- --n: inf
+ --n: 3.40282e+38
```
