---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# `tabular-nums` works with the built-in font

Columns of numbers now line up without loading a font. The built-in Geist had lost its tabular digits when it was cut down to Latin, so `font-variant-numeric: tabular-nums` changed nothing.
