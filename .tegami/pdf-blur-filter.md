---
packages:
  takumi-pdf: patch
---

# A PDF render no longer fails on `blur()` or `drop-shadow()`

An element with `filter: blur()` or `drop-shadow()` used to fail the whole PDF render. PDF output now draws the element without that function and warns once for each such function. Color functions in the same `filter` still apply.

```diff
- A PDF cannot draw filter: blur(4px)
+ takumi: left out `blur(4px)` of the `filter` of <div>, since a PDF cannot draw it.
```
