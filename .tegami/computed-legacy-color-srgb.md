---
packages:
  takumi-core: patch
---

# A relative colour or `color-mix()` that computes to a legacy colour becomes `color(srgb …)`

A relative colour or `color-mix()` whose result is an `rgb()`, `hsl()` or `hwb()` colour now computes to `color(srgb …)`, as in Chrome. A `light-dark()` of one does the same.

```css
/* Before: rgb(51, 102, 153). After: color(srgb 0.2 0.4 0.6) */
color: rgb(from #336699 r g b);
```

Because the computed colour is no longer legacy, animating from or to one interpolates in Oklab, as in Chrome.
