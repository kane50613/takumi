---
packages:
  takumi-core: patch
---

# Tailwind classes come from Tailwind's own compiler

`tw` now reads its classes from tables that Tailwind 4.3.5 generates, so a class sets what Tailwind sets. These work for the first time:

- `rounded-t`, `rounded-tl` and the other corners without a size, and `rounded-s-full`.
- `border-bs-*`, `border-be-*`, `inset-s-*`, `inset-e-*`, `inset-bs-*` and `inset-be-*`.
- `max-w-screen-lg`, `max-h-lh`, `mask-conic-*` and `bg-origin-content`.

A few classes that Tailwind does not have, or reads another way, now follow Tailwind:

| Class                                                  | Now                                                            |
| ------------------------------------------------------ | -------------------------------------------------------------- |
| `font-700`                                             | Ignored. Write `font-[700]` or `font-bold`.                    |
| `flex-basis-4`                                         | Ignored. Write `basis-4`.                                      |
| `basis-min`, `basis-max`, `basis-fit`, `basis-content` | Ignored. Write `basis-[min-content]`.                          |
| `bg-round`, `bg-space`                                 | Ignored. Write `bg-repeat-round` or `bg-repeat-space`.         |
| `aspect-2`                                             | Ignored. Write `aspect-2/1`.                                   |
| `flex-1/2`                                             | Sets a basis of 50% and no longer a grow factor of 0.5.        |
| `auto-cols-fr`, `auto-rows-fr`                         | `minmax(0, 1fr)`, so a track can be narrower than its content. |
| `text-[center]`, `border-[solid]`                      | Ignored. Write `text-center` or `border-solid`.                |

```tsx
<div tw="flex">
  <div tw="flex-1/2 font-700">…</div>
</div>

// Before
// The child grew by half of the free space.

// After: a basis of half the row, and the weight written as Tailwind has it
<div tw="flex">
  <div tw="flex-1/2 font-[700]">…</div>
</div>
```
