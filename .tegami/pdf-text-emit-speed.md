---
packages:
  takumi-pdf: patch
---

# Large tables and text render faster

PDF rendering reads font metadata once on load and reuses its buffers from one text run to the next.
