---
packages:
  takumi-core: patch
---

# CSS lengths and `calc()` share unit names

Rust callers can keep matching on `Length` variants such as `CqMin` and `Vw`. They accept and serialize the same units as before.
