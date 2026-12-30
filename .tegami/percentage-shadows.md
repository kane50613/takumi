---
packages:
  takumi-core: patch
---

# Shadows and outlines ignore percentages, as Chrome does

`box-shadow`, `text-shadow`, `drop-shadow()` and `outline-offset` now ignore a declaration with a percentage or `auto`. Before, `box-shadow: 10% 10% red` drew a shadow at a tenth of the box. `StyleSheet::parse`, which refuses a sheet with an invalid declaration, returns an error for one.

```css
/* Before: drawn. After: ignored, as in Chrome. */
box-shadow: 10% 10% red;

/* A length works as before. */
box-shadow: 12px 12px red;
```
