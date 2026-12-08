---
packages:
  takumi-core: patch
---

# `resolution` media queries match Chrome at fractional device pixel ratios

A `resolution` media query now matches where Chrome's does:

- A `dpcm` query rounds the device pixel ratio to two decimals as well as its own value, so a device pixel ratio of 1.004 matches `(resolution: 37.8dpcm)`.
- A resolution literal converts to `dppx` in double precision, so a device pixel ratio of 1.07 matches `(resolution: 40.62992dpcm)`.
- A negative resolution literal is unknown, so neither the query nor its `not` matches.
- An unknown feature, such as a negative resolution, `(foo: bar)` or `inline-size`, no longer makes the whole query fail. An `or` with a feature that holds still matches.

```css
/* Before: matches. After: does not match */
@media (min-resolution: -1dppx) {
}

/* Before: does not match. After: matches */
@media (width > 0px) or (foo: bar) {
}
```
