---
packages:
  takumi-js: patch
  "@takumi-rs/core": patch
  "@takumi-rs/helpers": patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/image-response": patch
  takumi-pdf: patch
  takumi-paint: patch
  "@takumi-rs/cli": patch
  takumi: patch
  takumi-core: patch
  takumi-raster: patch
  takumi-svg: patch
  takumi-cli: patch
---

# Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.
