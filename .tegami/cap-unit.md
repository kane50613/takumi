---
packages:
  takumi-core: minor
---

# Support the `cap` and `rcap` units

`cap` is the cap height of the element's primary font, and `rcap` the cap height of the root's, as in Chrome. Both used to make the declaration invalid. `Length` gains `Cap` and `Rcap`.

```css
padding-top: calc((1lh - 1cap) / 2);
/* Before: ignored */
/* After: half the space between the line height and the cap height */
```

The cap height comes from the font's OS/2 table, or from the height of its `H` when the table has none, as in Chrome.

Font-relative lengths in `@media` now read the render's default font, the one its `fontFamilies` name, as Chrome reads the page's default font. `ex`, `ch`, `cap`, and `lh` in a media query used to assume half the font size for `ex` and `ch`, and the font size for `lh`. In a tree without an `<html>` root, `rlh` and `rcap` read the default font the same way.

```css
@media (min-width: 100ex) {
  /* Before: matched from 800px wide at a 16px font size */
  /* After: matches from 100 times the default font's x-height */
}
```

The root of an SVG image with a `font-size` attribute now reads `rem`, `rlh`, and `rcap` from that font size, as its `em` and `cap` do. `width="2rem"` with `font-size="20"` used to resolve against 12px and now gives 40px. An SVG image's root sizes itself before takumi loads any font, so there `cap` and `rcap` read 70% of the font size rather than a font's cap height, as `ex` and `ch` read half of it.
