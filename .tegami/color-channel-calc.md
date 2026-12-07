---
packages:
  takumi-core: minor
  takumi: patch
---

# Colour channels accept `calc()` and other math functions

Colour functions now take math functions in their channels and alpha. Before, any colour with one was invalid.

```css
.swatch {
  background: rgb(calc(255 / 3) 0 0);
  color: oklch(from var(--brand) calc(l * 0.9) c calc(h + 120));
  border-color: rgb(from red r g b / calc(alpha / 3));
}
```

A relative colour's channels can use the origin's channel keywords inside the function, such as `r`, `l` or `alpha`. An absolute colour computes its channels in double precision, and a relative colour in single precision. A relative colour that divides by a number can differ from Chrome in the last bit of a channel. A channel that computes to `NaN` becomes 0, and an infinite channel computes as in Chrome:

- In `rgb()`, positive infinity becomes 255 and negative infinity becomes 0.
- An infinite hue becomes `0deg`.
- The lightness of `lab()`, `lch()`, `oklab()` and `oklch()` clamps to its range.
- A channel of `color()`, the chroma of `lch()` and `oklch()`, and the `a` and `b` of `lab()` and `oklab()` stay infinite and serialize as `calc(infinity)`.

```css
/* rgb(255, 0, 0) */
color: rgb(calc(infinity) calc(-infinity) calc(NaN));
/* oklch(0.5 0.1 0) */
color: oklch(0.5 0.1 calc(infinity * 1deg));
/* color(srgb calc(infinity) 0 0) */
color: color(srgb calc(infinity) 0 0);
```

A `color-mix()` percentage now keeps double precision, so `calc(100% / 3)` mixes the same shares as Chrome.
