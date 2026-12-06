---
packages:
  takumi-core: minor
  takumi: patch
---

# Colour channels accept `calc()` and other math functions

Colour functions now take math functions in their channels and alpha, as Chrome does. Before, any colour with one was invalid.

```css
.swatch {
  background: rgb(calc(255 / 3) 0 0);
  color: oklch(from var(--brand) calc(l * 0.9) c calc(h + 120));
  border-color: rgb(from red r g b / calc(alpha / 3));
}
```

A relative colour's channels can use the origin's channel keywords inside the function, such as `r`, `l` or `alpha`. An absolute colour computes its channels in double precision, and a relative colour in single precision, matching Chrome. `NaN` becomes 0 and an infinite channel clamps as it does in Chrome.

A `color-mix()` percentage now keeps double precision, so `calc(100% / 3)` mixes the same shares as Chrome.
