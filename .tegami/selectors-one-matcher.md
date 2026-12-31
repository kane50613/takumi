---
packages:
  takumi-core: patch
  takumi-pdf: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Rules under the same `@scope` share their roots

Rules of one style sheet that repeat the same `@scope` now find its roots once.
