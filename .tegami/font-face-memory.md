---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Fonts leave memory after documents with `@font-face`

A font you unregister, or that a render listed in `fonts`, no longer stays in the cache because an earlier document had an `@font-face` rule with `local()` or a `url()` that had not loaded.
