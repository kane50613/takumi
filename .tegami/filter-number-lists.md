---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# An SVG filter reads its number lists once

A long `tableValues` or `values` list of a filter is no longer parsed again for every shape that uses the filter.
