---
packages:
  takumi-core: patch
---

# Deeply nested CSS rules have a size limit

A nested rule whose selector grows past 16,384 parts once every `&` is filled in now counts as invalid CSS. Stylesheets written by hand stay far below that.
