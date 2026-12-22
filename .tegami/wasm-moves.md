---
packages:
  "@takumi-rs/wasm": patch
---

# Download 6 KB less WebAssembly

The build of `@takumi-rs/wasm` now takes out copies between local variables that a tool it uses leaves behind. The WebAssembly files take about 6 KB less with Brotli.
