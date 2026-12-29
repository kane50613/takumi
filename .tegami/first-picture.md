---
packages:
  "@takumi-rs/helpers": patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# The first picture in a Node.js process is ready sooner

Importing a renderer opens fewer files, and a font passed as bytes takes less time in the first render that uses it.

`init()` of `@takumi-rs/wasm` no longer loads Node.js's HTTP client when you give it the bytes of the module or a compiled `WebAssembly.Module`. If you call `initSync()` while `init()` is still loading, renderers you made in between keep working.
