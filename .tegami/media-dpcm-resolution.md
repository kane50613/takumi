---
packages:
  takumi-core: patch
---

# Round the device pixel ratio too when a media query compares it to `dpcm`

A `resolution` media query written in `dpcm` now rounds both the device pixel ratio and its own value to two decimals before comparing them, as Chrome does. Before, only the query value was rounded, so a device pixel ratio of 1.004 did not match `(resolution: 37.8dpcm)` in Takumi while it did in Chrome. A resolution literal now converts to `dppx` in double precision, as in Chrome, so `(resolution: 40.62992dpcm)` matches at a device pixel ratio of 1.07.

A negative resolution literal now makes the feature unknown, as in Chrome, so neither the query nor its `not` matches:

```css
/* Before: matches. After: does not match */
@media (min-resolution: -1dppx) {
}
```
