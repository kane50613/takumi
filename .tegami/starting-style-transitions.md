---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi: minor
  takumi-cli: minor
  "@takumi-rs/cli": minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-js: minor
---

# Support `@starting-style` entry transitions and `clip-path: inset()` interpolation

CSS `transition` declarations now animate elements (including `::before`, `::after`, and timed film scenes) on initial entry from `@starting-style` rules, with `transition-behavior: allow-discrete` for discrete properties. `clip-path: inset()` offsets and corner radii now interpolate smoothly in both `@keyframes` and entry transitions.

```css
.card {
  opacity: 1;
  transform: translateY(0);
  clip-path: inset(0 round 16px);
  transition:
    opacity 300ms ease-out,
    transform 300ms ease-out,
    clip-path 300ms ease-out;

  @starting-style {
    opacity: 0;
    transform: translateY(24px);
    clip-path: inset(0 40px round 16px);
  }
}
```

The Tailwind classes `transition-*`, `duration-*`, `delay-*`, and `ease-*` set these properties.
