---
packages:
  takumi-core: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# SVG stroke dashes count toward the painted command budget

An SVG whose stroke dashes go over the budget for painted commands now stops drawing there.
