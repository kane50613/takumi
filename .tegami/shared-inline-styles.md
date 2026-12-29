---
packages:
  takumi-core: patch
---

# Repeated `style` objects render faster

Elements with the same `style` now share one computed style. A table of 2,150 rows with inline styles draws about 24% faster and reads its input in less than half the time.
