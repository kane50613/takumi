---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Photos resize faster on native and WebAssembly

Image resizing now processes four rows at a time with AVX-512, AVX2, NEON, and WebAssembly SIMD128 instructions, with byte-identical output. Fresh 1200×630 PNG photo cards render 13 to 35% faster on one native core and 8 to 23% faster in WebAssembly.
