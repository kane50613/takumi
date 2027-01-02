---
packages:
  takumi-core: minor
  takumi: minor
  takumi-pdf: minor
  takumi-paint: minor
  takumi-cli: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  "@takumi-rs/cli": minor
---

# Broader CSS values, 2D-equivalent 3D transforms, and `clip: rect()`

Stylesheets written for browsers now parse more standard and prefixed values without warnings.

- `align-self`, `justify-self`, and `place-self` accept `auto`, `align-items` and `align-self` accept `first baseline`, and `justify-content` accepts `left` and `right`.
- Linear gradients accept side corners in either order (`to right bottom`), `@charset` parses without a warning, and `Highlight`, `HighlightText`, `SelectedItem`, and `SelectedItemText` resolve as system colors.
- `-webkit-sticky`, `-webkit-calc()`, `-webkit-fill-available`, `-moz-available`, and the `-webkit-` and `-moz-` forms of `min-content`, `max-content`, and `fit-content` work like their standard names.
- `translate3d()`, `translateZ(0)`, `scale3d()`, `rotateZ()`, and `matrix3d()` work whenever they equal a 2D transform without perspective or Z depth.
- `clip: rect()` clips absolutely and fixed positioned elements, matching common screen-reader-only hide rules.

```css
.sr-only {
  position: absolute;
  clip: rect(0, 0, 0, 0);
}
.badge {
  position: -webkit-sticky;
  justify-content: right;
  background-image: linear-gradient(to right bottom, Highlight, #2563eb);
  transform: translate3d(12px, 0, 0) rotateZ(4deg);
}
```
