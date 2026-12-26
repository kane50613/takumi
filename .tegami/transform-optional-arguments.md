---
packages:
  takumi-core: patch
---

# `translate()` and `skew()` work with one argument

`transform: translate(20px)` and `skew(20deg)` dropped the whole `transform`. The second argument is now zero when you leave it out, as in browsers.

```diff
  <div style="translate: 20px">
- moves 20px right and 20px down
+ moves 20px right
```

`translate: none` works too, and an animation from or to it moves smoothly instead of jumping halfway.
