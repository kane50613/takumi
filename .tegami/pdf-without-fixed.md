---
packages:
  takumi-pdf: patch
---

# Long PDFs without `position: fixed` render faster

A PDF of a 2,000-row table takes about 8% less time on four threads, and about 5 MB less memory at its peak.
