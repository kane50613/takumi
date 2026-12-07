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

A Tailwind breakpoint now matches as the `@media (width >= …)` query it compiles to:

- An arbitrary breakpoint such as `min-[50dvw]:` takes every length a media query takes, including `cm` and `calc()`. Before, it took only `px`, `rem`, `em` and `vw`.
- A `--breakpoint-*` override takes the same lengths. Before, it took only `px`, `rem` and `vw`.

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

A media query's `em`, `ex`, `ch` and `lh` now resolve in CSS px at any device pixel ratio, and so does a breakpoint's. With the default 16px viewport font, `(max-width: 40em)` and `max-[40em]:` mean 640 CSS px, as in Chrome.
