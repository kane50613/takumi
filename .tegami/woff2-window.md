---
packages:
  takumi-core: patch
---

# WOFF2 fonts need a standard Brotli window

A WOFF2 font compressed with Brotli's large window extension now fails to load. The extension is not part of the Brotli format that WOFF2 uses.
