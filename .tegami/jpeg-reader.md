---
packages:
  takumi-core: patch
  takumi-pdf: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# More JPEG images draw, and the WebAssembly download is 15 KB smaller

CMYK and RGB JPEG images now draw with their right colors, and so do images that store each color in a scan of its own. Before, an RGB JPEG failed the render, and the others came out garbled.

Takumi now reads JPEG images with its own decoder, which takes about 15 KB off the WebAssembly files in `@takumi-rs/wasm` with Brotli and decodes photos up to 40% faster there. The native binding takes about a tenth longer to decode one.
