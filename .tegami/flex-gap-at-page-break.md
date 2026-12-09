---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# A flex gap at a page break no longer opens the next page

In a PDF, when a page break falls between two flex items or two flex lines, the `gap` between them is left out, as in Chrome's print. The item after the break now starts at the top of the next page instead of one `gap` lower. This holds for a forced break such as `break-before: page` and for an item or line that moves to the next page because it does not fit.
