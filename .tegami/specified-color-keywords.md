---
packages:
  takumi-core: patch
---

# Specified colours keep their keywords as Chrome writes them

Specified colours and registered images now serialize as Chrome writes them:

- A named colour, `transparent` and `currentcolor` serialize as the lowercase keyword instead of an `rgb()` value or `currentColor`.
- A `color-mix()` writes out an omitted literal percentage unless both shares are equal, and drops both percentages when they are equal.
- When the other `color-mix()` percentage is a math function, the omitted one stays omitted and the math function keeps its form, simplified as Chrome simplifies it: `min(10%, 20%)` stays as it is, and `calc(10% * 2)` becomes `calc(20%)`.
- A registered `<image>` custom property keeps its lengths as written, and its keywords and URL in Chrome's form.

```css
/* Before: rgb(255, 0, 0). After: red */
color: RED;
/* Before: color-mix(in srgb, currentColor 25%, rgb(255, 255, 255)). After: color-mix(in srgb, currentcolor 25%, rgb(255, 255, 255) 75%) */
color: color-mix(in srgb, currentColor 25%, rgb(255, 255, 255));
/* Before: color-mix(in srgb, rgb(255, 0, 0) 50%, rgb(0, 0, 255) 50%). After: color-mix(in srgb, red, blue) */
color: color-mix(in srgb, red 50%, blue 50%);
/* Before: color-mix(in srgb, rgb(255, 0, 0) 20%, rgb(0, 0, 255)). After: color-mix(in srgb, red calc(20%), blue) */
color: color-mix(in srgb, red calc(10% * 2), blue);
/* Before: url(hero.png). After: url("hero.png") */
--hero: url(hero.png);
/* Before: linear-gradient(rgb(255, 0, 0) 20px, rgb(0, 0, 255)) at a 20px font size. After: linear-gradient(red 1em, blue) */
--fade: linear-gradient(RED 1em, Blue);
```
