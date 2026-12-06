---
packages:
  takumi-core: patch
---

# Arbitrary `@media`, `@container`, and `@supports` variants

`tw` classes now accept Tailwind's arbitrary at-rule variants, which apply while their condition holds.

```tsx
<p tw="w-10 [@media(min-width:900px)]:w-20 [@container(width>=300px)]:h-8 [@supports(display:grid)]:grid" />
```
