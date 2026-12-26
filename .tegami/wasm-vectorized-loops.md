---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/wasm": patch
---

# Draw blurs, shadows, and photos faster in WebAssembly

The compiler now vectorizes the pixel loops of the WebAssembly module, as it already did for native builds. Blurs take about a third of the time they did, box shadows a bit more than half, and a photo's PNG about three quarters. Pixels are unchanged, and the download grows by about 8 KB compressed.
