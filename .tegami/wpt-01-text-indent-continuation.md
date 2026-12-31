---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Text indents only once across block children

Set `text-indent: 2em` on a container such as `<div style="text-indent: 2em">First<div>Middle</div>Last</div>`. The text after the block continues without a second first-line indent.
