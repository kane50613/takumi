---
packages:
  takumi-pdf: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Keep the center of each conic gradient in a PDF

Two conic gradients with the same colors in the same box could share one center, the first one's. Each now turns about its own.
