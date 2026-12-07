---
packages:
  takumi-core: patch
---

# Arbitrary `@media`, `@container`, and `@supports` variants

`tw` classes now accept Tailwind's arbitrary `@media`, `@container`, and `@supports` variants, which apply while their condition holds.

```tsx
<div tw="@container">
  <p tw="w-10 [@media(min-width:900px)]:w-20 [@container(width>=300px)]:h-8 [@supports(display:grid)]:grid" />
</div>
```

`@supports` conditions, in `tw` and in stylesheets, now treat a declaration with an unsupported value as false instead of an error, and accept `!important` after a value. They also evaluate `selector()`.

```css
/* Before */
@supports not (display: no-such-value) {
  p {
    width: 80px;
  } /* dropped */
}

/* After */
@supports not (display: no-such-value) {
  p {
    width: 80px;
  } /* applies */
}
```
