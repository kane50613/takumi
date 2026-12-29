---
packages:
  takumi-core: patch
---

# The `all` property uses less memory

Stylesheets that use `all: unset` or other CSS-wide keywords on `all` now take less memory to parse.
