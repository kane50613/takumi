---
packages:
  "@takumi-rs/wasm": patch
---

# Copy small values through shared functions

Small memory copies in `@takumi-rs/wasm` now go through shared functions, so the download is about 26 KB smaller with Brotli. In Node.js, renders take about 3% less time.
