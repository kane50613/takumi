---
packages:
  takumi-pdf: patch
---

# Large tables and text render faster

PDF rendering reads font metadata once on load and skips per-run scratch allocations while emitting text, producing byte-identical output.
