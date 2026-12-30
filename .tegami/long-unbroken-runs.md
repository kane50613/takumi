---
packages:
  takumi-core: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# Very long unbroken text can break at other places

In a run of more than 4,096 characters without a safe place to break, lines can now break differently with some fonts. Long text of this kind also wraps faster.
