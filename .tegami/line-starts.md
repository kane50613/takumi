---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Long unbroken text in narrow columns takes less time

Text with thousands of letters and no space now shapes the start of each line once, also where it holds soft hyphens.
