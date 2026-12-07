---
packages:
  takumi-core: patch
  "@takumi-rs/wasm": minor
---

# The WebAssembly packages read WOFF fonts

`@takumi-rs/wasm` and the other WebAssembly packages now register WOFF fonts, which used to fail with `This build cannot read WOFF fonts`. A WOFF file whose tables claim more decompressed bytes than their compressed data can hold, or that would decode past 128 MiB, now fails with `FontError::Woff` instead of reserving that memory up front.
