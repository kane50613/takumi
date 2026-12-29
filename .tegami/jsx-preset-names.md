---
packages:
  "@takumi-rs/helpers": patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
  takumi-core: patch
---

# JSX sends less data for repeated elements

When the bindings send a node tree as JSON, each built-in preset travels as its tag name. A table with hundreds of cells sends `"td"` for each cell instead of repeating the same declarations. `fromJsx` still returns the declarations, and custom presets keep their values.
