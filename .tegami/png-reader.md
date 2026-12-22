---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Download 16 KB less WebAssembly and read PNG images with Takumi's own decoder

The WebAssembly files in `@takumi-rs/wasm` take about 16 KB less with Brotli. The native binding decodes most PNG images faster. WebAssembly decodes screenshots and icons faster too, but takes about a third longer to draw a photo saved as PNG.

An interlaced APNG frame smaller than its canvas now draws correctly.
