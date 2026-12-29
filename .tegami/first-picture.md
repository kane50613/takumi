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

When you pass bytes or a compiled `WebAssembly.Module` to `@takumi-rs/wasm`, `init()` no longer loads Node.js’s HTTP client. With either input, you can call `initSync()` while `init()` is pending. Renderers you create after `initSync()` keep working when `init()` finishes.

After `initSync()` succeeds, later calls to `init()` return the loaded module without reading the new source.
