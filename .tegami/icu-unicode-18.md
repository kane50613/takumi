---
packages:
  takumi-core: patch
---

# Lay out Unicode 18 characters by their real properties

Text with characters added in Unicode 18 now breaks lines, orders bidi runs, picks fonts by script, and changes case by those characters' real properties instead of treating them as unassigned.
