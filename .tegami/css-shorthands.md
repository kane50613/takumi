---
packages:
  takumi-core: patch
---

# Layered CSS values need fewer copies

Takumi reads each layer of `background`, `mask` and `animation` once to fill the corresponding longhands. The order of the layers stays the same.
