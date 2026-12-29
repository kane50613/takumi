---
packages:
  takumi-core: patch
---

# A WebP image whose size disagrees with its canvas is refused in WebAssembly

The WebAssembly packages drew a still WebP image at the wrong size when the file declared one canvas size and held a picture of another. They now report an error for it, as the native packages already did.
