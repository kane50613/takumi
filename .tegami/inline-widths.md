---
packages:
  takumi-core: patch
  takumi: patch
---

# Measure text widths as lines break

Layout now measures each line as it breaks. Only lines with floats need to keep their widths for a later pass.
