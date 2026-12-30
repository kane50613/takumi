---
packages:
  takumi-core: minor
  takumi-raster: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# A nesting limit in WebAssembly, and `@supports not not`

In WebAssembly a tree nested more than 192 levels deep now returns an error.

`@supports not not (...)` is now invalid, as in browsers, so its rules no longer apply.
