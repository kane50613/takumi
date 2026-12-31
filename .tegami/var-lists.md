---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Values from `var()` count toward the style memory limit

A long `font-family` or a `marker` URL that comes from `var()` now counts toward the 256 MiB that the styles of one render may copy.
