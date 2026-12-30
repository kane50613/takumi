---
packages:
  takumi-core: patch
  takumi-pdf: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# A shared cache stays closer to `maxBytes`

The cache now counts the selectors, conditions and values of the stylesheets and Tailwind classes it keeps, and the spare room of its own index. Tailwind classes longer than 256 bytes are read again for each render instead of being kept.

In Rust, the closure you pass to `Cache::encoded_image` returns only the encoded value, and its type and the variant's implement `HeapSize`.
