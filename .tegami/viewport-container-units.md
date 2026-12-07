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

A Tailwind breakpoint now matches as the `@media (width >= …)` query it compiles to. An arbitrary breakpoint such as `min-[50dvw]:` and a `--breakpoint-*` override take every length a media query takes, including `cm` and `calc()`. Before, an arbitrary breakpoint took only `px`, `rem`, `em` and `vw`, and an override only `px`, `rem` and `vw`.
