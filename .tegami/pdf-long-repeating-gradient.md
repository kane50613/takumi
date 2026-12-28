---
packages:
  takumi-pdf: patch
---

# Limit the stops a repeating radial gradient writes into a PDF

A PDF has no repeating radial gradient, so `takumi-pdf` writes every repeat as stops of its own. A `repeating-radial-gradient()` with hundreds of color stops could write hundreds of thousands. It now writes about 65,000 at most. Past that its repeats become wider, as they already did past 512 repeats.
