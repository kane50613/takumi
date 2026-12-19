---
packages:
  "@takumi-rs/wasm": patch
---

# `@takumi-rs/wasm/auto` reads its binary from disk on Node.js under the `browser` condition

Node.js run with `--conditions=browser`, as `takumi-js` needs to render with WebAssembly where the native addon cannot load, now loads `@takumi-rs/wasm/auto` and the output chunks from disk. It picked the browser loaders before, which fetch a `file:` URL that Node.js cannot read.
