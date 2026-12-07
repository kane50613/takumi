---
packages:
  takumi-core: minor
---

# Support the `ic`, `cap`, `rex`, `rch`, `ric` and `rcap` units

`ic` reads the advance of `水`, `cap` the cap height of the font, and the `r` units the same metrics of the root element's font. A font without an x-height now gives `ex` and `vertical-align: middle` the height of its `x` glyph or its ascent, as Chrome does, instead of 0.

```css
.label {
  /* Before: invalid. After: two advances of 水 */
  width: 2ic;
}
```

A registered custom property's `initial-value` is now independent of the element as Chrome reads it, from its units:

- A viewport unit such as `10vw` registers.
- Any length relative to the font or a query container is rejected, even one that cancels out, such as `calc(1em - 1em)`. An `<image>` value and a universal `*` syntax are not checked.

```css
@property --gap {
  syntax: "<length>";
  inherits: false;
  /* Before: rejected. After: registers */
  initial-value: 10vw;
}
@property --none {
  syntax: "<length>";
  inherits: false;
  /* Before: registers. After: rejected */
  initial-value: calc(1em - 1em);
}
```

A custom property registered with a syntax other than `*` that holds a root-relative unit, such as `10rex`, makes a cycle with `font-size` on the root, as `rem` did. `lh` in a universal `*` custom property, inside a block such as `[1lh]` too, now makes a cycle with `line-height`, and `rlh` no longer does.

```css
/* --x registered as a <length> */
html {
  /* A cycle, so --x takes its initial value and font-size its default */
  --x: 10rex;
  font-size: var(--x);
}
```

#### Migration

Replace a rejected `initial-value` with a value that does not depend on the element. One that cancels out, such as `calc(1em - 1em)`, can take the length it always computed to. For one that varies with the font, such as `min(1em, 10px)`, choose the length that fits your use:

```diff
  @property --none {
    syntax: "<length>";
    inherits: false;
-   initial-value: calc(1em - 1em);
+   initial-value: 0px;
  }
```
