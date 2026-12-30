---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# A refused `linear()` curve says when a restart helps

A process keeps every `linear()` easing curve it reads, up to 1,048,576 points in all, and ignores new curves after that. The warning about the ignored declaration now says so.
