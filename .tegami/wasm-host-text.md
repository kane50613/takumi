---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Smaller WebAssembly downloads for image, PDF, and paint rendering

The WebAssembly packages now use JavaScript's `String` methods and `Intl.Segmenter` for `text-transform`, `line-break: anywhere`, justification, and grapheme images. If your runtime uses older Unicode data than Takumi, case conversion and word or grapheme boundaries may differ for newer characters.
