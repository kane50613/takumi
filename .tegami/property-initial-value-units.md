---
packages:
  takumi-core: patch
---

# `@property` judges `initial-value` by its units, as Chrome does

An `@property` rule now accepts an `initial-value` in viewport units such as `100vw`, which it used to drop. It now drops one that uses a font or container unit even where a `calc()` cancels it, such as `calc(1ex - 1em + 1px)`, which it used to accept.

```css
@property --gutter {
  syntax: "<length>";
  inherits: false;
  initial-value: 5vw;
  /* Before: the rule was dropped */
  /* After: --gutter starts at 5vw */
}
```

A registered length that puts a font unit inside a math function, such as `--x: calc(2em + 1px)` used by `font-size: var(--x)`, now makes a cycle as a bare `2em` does, as in Chrome. It used to size the font from the value instead.
