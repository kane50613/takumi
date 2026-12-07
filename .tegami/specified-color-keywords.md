---
packages:
  takumi-core: patch
---

# Specified colours keep their keywords as Chrome writes them

A named colour, `transparent` and `currentcolor` in a specified value now serialize as the lowercase keyword instead of an `rgb()` value or `currentColor`. A `color-mix()` writes out an omitted literal percentage unless both shares are equal. When the other percentage is a math function, such as `min(10%, 20%)`, the omitted one stays omitted and the math function stays as written. A registered `<image>` custom property keeps its value as specified.

```css
/* Before: rgb(255, 0, 0). After: red */
color: RED;
/* Before: color-mix(in srgb, currentColor 25%, rgb(255, 255, 255)). After: color-mix(in srgb, currentcolor 25%, rgb(255, 255, 255) 75%) */
color: color-mix(in srgb, currentColor 25%, rgb(255, 255, 255));
```
