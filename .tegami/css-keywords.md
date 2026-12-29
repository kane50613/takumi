---
packages:
  takumi-core: patch
---

# CSS keyword aliases keep their canonical spelling

Rust callers can still parse `break-before: always` and get `page` when they serialize it. The same list now defines each keyword and its Rust variant.
