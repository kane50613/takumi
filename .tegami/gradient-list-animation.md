---
packages:
  takumi-core: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# Gradient lists of different lengths switch at the middle

An animation between two `background-image` lists of different length that hold a gradient now switches from one to the other at the middle, as Chrome does. It used to blend them by repeating both lists.
