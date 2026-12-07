---
packages:
  takumi-core: patch
---

# Container variants read `--container-*`, and width variants sort by the theme

A stylesheet's `:root` `--container-*` now re-sizes the `@sm:` to `@7xl:` container variants and defines new ones such as `@8xl:`, as `--breakpoint-*` already does for `md:`. Breakpoint and container variants also sort by the width the theme gives them, so a later variant wins as in Tailwind's stylesheet.

```css
:root {
  --breakpoint-md: 70rem; /* md: now sorts after lg:, so md:w-20 beats lg:w-30 */
  --container-8xl: 90rem; /* @8xl: now applies */
}
```

At a 1200px viewport, `md:w-20 lg:w-30` with `--breakpoint-md: 70rem` matches both variants.

```css
/* Before */
.element {
  width: 7.5rem;
} /* lg:w-30 wins */

/* After */
.element {
  width: 5rem;
} /* md:w-20 wins */
```
