---
packages:
  takumi-core: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# A lower limit for nested tables in WebAssembly

In WebAssembly, tables nested more than about 64 levels now return the "too deep" error, and other boxes keep the limit of 192 levels. Native renders use a stack of 16 MiB (`RENDER_STACK_SIZE`), and in Node.js a render returns an error when its render workers cannot start.
