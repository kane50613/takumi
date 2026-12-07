---
packages:
  takumi-core: patch
---

# Gradient stop utilities cascade in Tailwind's order

Gradients that use `via-*` now keep their intermediate color whatever the order of the `from-*`, `via-*`, and `to-*` classes, as in Tailwind.
