---
packages:
  takumi-core: patch
---

# Very large and very small numbers in colours serialize as Chrome writes them

Numbers now serialize as Chrome writes them, in two groups:

- Six significant digits, with exponent notation for very large and very small values: the parameters of a colour, the alpha of a modern colour such as `color()` or `oklch()`, and a `linear()` easing point. A legacy `rgb()` alpha keeps its two or three digits, for example `0.5`.
- Chrome's rules for CSS numbers: a number written in a colour function, a `color-mix()` percentage, and a number inside a math function.

```css
/* Before: color(srgb 1234570 0.0000001 0). After: color(srgb 1.23457e+6 1.00000e-7 0) */
color: color(srgb 1234567 0.0000001 0);
/* Before: calc(r * 340282350000000000000000000000000000000). After: calc(r * 3.40282e+38) */
color: rgb(from currentcolor calc(r * 1e39) g b);
```
