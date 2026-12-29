---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
---

# Keep text and positioned boxes with the layout that placed them

When a container tries more than one width or page break, the selected layout now supplies its child positions, text and table geometry together. Repeated headers and fixed boxes reuse those results on later pages.
