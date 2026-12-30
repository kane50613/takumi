---
packages:
  takumi-core: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# `:has(:scope …)` answers for its own `@scope` root

Under an `@scope` rule with several roots, a `:has()` around `:scope` no longer reuses the answer of another root.
