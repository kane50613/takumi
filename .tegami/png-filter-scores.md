---
packages:
  takumi-core: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Photos are written to PNG faster

Choosing the filter of a PNG row takes less time, so a page that shows a photo is written to PNG 5 to 10% faster. The files stay the same.
