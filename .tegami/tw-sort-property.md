---
packages:
  takumi-core: patch
---

# Gradient stop utilities cascade in Tailwind's order

`from-*`, `via-*`, and `to-*` colors now sort as the `--tw-sort` property Tailwind gives each, so `via-*` follows `from-*` and its `--tw-gradient-stops` wins whatever the class order. `size-*` utilities now also write Tailwind's `--tw-sort: size` declaration.
