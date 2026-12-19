---
packages:
  "@takumi-rs/wasm": patch
---

# Shrink the PDF chunk of the WebAssembly package

The chunk that writes PDFs is 220 KB brotli instead of 304 KB, and the core binary is 17 KB smaller. PDFs keep the same bytes, except for the text a reader copies out of a cluster shaped into several glyphs. Its Unicode decomposition now comes from the runtime's `String.prototype.normalize`, so a runtime whose Unicode data is older than takumi's can decompose a character added since then differently.
