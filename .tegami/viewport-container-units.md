---
packages:
  takumi-core: minor
---

# Parse every viewport and container unit as its own unit

`svi`, `svb`, `svmin`, `svmax` and their `lv` and `dv` counterparts now parse.

`dvw`, `svw`, `lvw`, `vi`, `vb`, `cqi`, `cqb` and the rest keep their own name when serialized, as in Chrome, instead of turning into `vw`, `vh`, `cqw` or `cqh`:

```diff
- width: 12vw
+ width: 12dvw
```

A Tailwind breakpoint now takes every length the media query it compiles to takes, `(width >= …)` for `min-` and `(width < …)` for `max-`:

- An arbitrary breakpoint such as `min-[50dvw]:` takes `cm`, `calc()` and every other length. Before, it took only `px`, `rem`, `em` and the units that parsed as `vw`: `vw`, `dvw`, `svw`, `lvw` and `vi`.
- A `--breakpoint-*` override takes the same lengths. Before, it took only `px`, `rem` and the same `vw` units.
- A percentage is not a length here, even inside `calc()`, so `min-[calc(50%+10px)]:` is ignored, as Chrome ignores `(min-width: calc(50% + 10px))`.

```html
<!-- Before: ignored. After: applies from 10cm (378px) up -->
<div tw="min-[10cm]:block"></div>
```

```css
:root {
  /* Before: ignored. After: md: applies from 50rem + 2px up */
  --breakpoint-md: calc(50rem + 2px);
}
```

A media query's `em`, `ex`, `ch` and `lh` now resolve in CSS px at any device pixel ratio, and so does a breakpoint's. With the default 16px viewport font, `40em` means 640 CSS px in both `(max-width: 40em)` and `max-[40em]:`, as in Chrome.

#### Migration

`Length` gains a variant for each new unit, and `dvw`, `svw`, `lvw`, `vi`, `vb` and the rest parse to their own variant instead of `Vw`, `Vh`, `CqW` or `CqH`. A `match` on `Length` needs arms for them:

```diff
  match length {
    Length::Vw(value) => viewport_width * value / 100.0,
+   Length::Dvw(value) | Length::Svw(value) | Length::Lvw(value) => viewport_width * value / 100.0,
    // …
  }
```
