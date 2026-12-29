---
packages:
  takumi-core: patch
---

# Fewer copies when writing `color-mix()`

Rust callers can serialize a `color-mix()` value without copying its percentage expressions. Percentages written with `calc()` keep their original form.
