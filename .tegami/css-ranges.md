---
packages:
  takumi-core: patch
---

# Fewer copies for CSS lengths and animation times

Takumi checks values such as `padding` and `animation-duration` in place. It still rejects negative literals and clamps negative `calc()` results to zero.
