---
packages:
  takumi-core: patch
---

# Long documents with `:has()` use less memory

Takumi uses less memory when many elements match rules that contain `:has()`.
