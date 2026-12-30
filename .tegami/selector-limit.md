---
packages:
  takumi-core: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# Selectors have a combinator limit

A selector with more combinators than a tree may have levels (192 in WebAssembly, 512 elsewhere) is left out with a warning. The other selectors of its list still apply.
