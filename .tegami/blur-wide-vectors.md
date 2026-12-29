---
packages:
  takumi-core: patch
---

# Blurs draw faster on CPUs with AVX2 or AVX-512

Shadows and `filter: blur()` now use the wider vectors of the CPU they run on. The pixels do not change.
