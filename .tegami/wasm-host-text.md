---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Case map and segment text with the JavaScript runtime in the WebAssembly packages

`text-transform`, `line-break: anywhere`, justification, and grapheme images now use the runtime's `String` case mapping and `Intl.Segmenter` in the WebAssembly packages, which makes their binaries smaller. A runtime whose Unicode data is older than takumi's can map a character added since differently.
