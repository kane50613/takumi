---
packages:
  takumi-core: patch
---

# More Tailwind values in brackets work

The CSS property now decides what a value in brackets means, as `border-[3px]` is a width and `border-[red]` a colour. These drew nothing before or drew the wrong thing:

- `ring-[3]` is 3px wide, and so is `inset-ring-[3]`.
- `drop-shadow-lg/50` draws the shadow at half its opacity.
- `mask-l-from-[currentColor]` and its other sides take the text colour.

A class with more than 16 `not-`, `group-`, `peer-`, `has-` or `in-` prefixes in one variant is ignored.

`auto` is no longer a position in `background-position`, `mask-position`, `object-position` and `transform-origin`. The declaration is ignored, as in Chrome.

```css
/* Before: centred across */
background-position: auto 50px;

/* Write */
background-position: center 50px;
```
