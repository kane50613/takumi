---
packages:
  takumi-core: patch
---

# Arbitrary `@media`, `@container`, and `@supports` variants

`tw` classes now accept Tailwind's arbitrary at-rule variants, which apply while their condition holds.

```tsx
<p tw="w-10 [@media(min-width:900px)]:w-20 [@container(width>=300px)]:h-8 [@supports(display:grid)]:grid" />
```

`@supports` conditions, in `tw` and in stylesheets, now treat a declaration with an unsupported value as false instead of an error, so `not (display: no-such-value)` holds. They also evaluate `selector()`.
