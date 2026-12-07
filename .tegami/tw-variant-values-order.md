---
packages:
  takumi-core: patch
---

# Utilities with different values of one variant cascade in Tailwind's order

When `tw` utilities that set the same property differ only in a variant's value, the one Tailwind sorts later now wins when their specificity is the same, as in the stylesheet Tailwind compiles.

- `nth-*` values sort by their text, a named value before a bracketed one, so `nth-3:` comes after `nth-10:`.
- `not-*` variants sort by the variant they negate, so `not-odd:` comes after `not-only:`.
- Arbitrary variants sort by their selector as JavaScript compares strings.
- Variants that name the same width, such as `md:` and `min-[48rem]:`, or `@md:` and `@min-md:`, share one place in the order.
