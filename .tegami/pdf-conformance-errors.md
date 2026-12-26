---
packages:
  takumi-pdf: patch
---

# PDF/A and PDF/UA errors say which rule failed

A document that breaks a PDF/A or PDF/UA rule used to fail with `validation failed with 1 error`. The error now lists each broken rule with its standard and what to change.
