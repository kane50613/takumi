---
packages:
  takumi-core: patch
---

# Reading keyframes and node attributes can use less memory

Rust callers can deserialize keyframes and node attributes with less memory when a deserializer overestimates their length.
