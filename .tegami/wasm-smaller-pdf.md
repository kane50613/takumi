---
packages:
  "@takumi-rs/wasm": patch
---

# Shrink the WebAssembly core and the PDF chunk

With Brotli compression, the core is about 130 KB smaller and the PDF chunk shrinks by about 41%. Rendering text and applying styles use fewer temporary allocations.

The runtime now compresses PDF streams with `node:zlib` where available and `CompressionStream` elsewhere. The PDF bytes depend on the runtime.

When several glyphs represent a single text cluster, the PDF writer uses `String.prototype.normalize` to reconstruct the text a reader copies. Runtimes with older Unicode data may decompose newer characters differently.
