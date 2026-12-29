---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
---

# Look up positioned boxes by their document order

When a page may still receive content from a positioned box, Takumi now checks that box directly. It no longer scans each new layout node to find the one it was waiting for. Inline spans share their block's layout storage as before.
