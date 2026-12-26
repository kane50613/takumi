---
packages:
  takumi-core: patch
---

# More Tailwind classes work

These classes were ignored with a warning and now do what Tailwind does.

- **Spacing between children:** `space-x-*`, `space-y-*`, `divide-x-*`, `divide-y-*`, `divide-dashed`, `divide-gray-200` and their `-reverse` forms.
- **Position and alignment:** `z-*`, `order-*`, `start-*`, `end-*`, `float-*`, `clear-*`, `place-content-*`, `place-items-*`, `place-self-*`, and `-safe` alignments such as `items-center-safe`.
- **Tables and page breaks:** `table`, `table-row`, `table-cell`, `table-fixed`, `border-collapse`, `border-separate`, `border-spacing-*`, `caption-*`, `break-before-*`, `break-after-*`, `break-inside-*` and `box-decoration-*`.
- **Text:** `tabular-nums` and the other number styles, `indent-*`, `underline-offset-*`, `break-words`, `hyphens-*` and `max-w-prose`.
- **Shape:** `skew-*`, `bg-gradient-to-*`, `border-s-*`, `border-e-*`, `rounded-s-*`, `rounded-ss-*` and the other corners by text direction, and negative `outline-offset-*`.
- **Visibility:** `sr-only` and `not-sr-only`.

In `tw`, `border-dashed` and the other border styles no longer draw a side that has no width. `border-b-2 border-dashed` draws the bottom only.

`justify-*`, `items-*`, `self-*`, `content-*` and `justify-self-*` with `start` or `end` now follow a reversed container, as in Tailwind.

```tsx
<div tw="flex flex-row-reverse justify-start">…</div>

// Before
// The children sat on the left.

// After
// The children sit on the right, where the reversed row starts.
```
