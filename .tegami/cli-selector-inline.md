---
packages:
  takumi-cli: patch
  "@takumi-rs/cli": patch
---

# `--selector` keeps only the element it names

`takumi image --selector` on an inline element with `position: relative` wrote the whole block around it. It now writes the box of the element.
