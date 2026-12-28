---
packages:
  takumi-core: patch
---

# Pages with JPEG photos render faster

Baseline JPEGs, the kind most cameras and tools write, now decode in about 15 to 19% less time in the native build. In the WASM build, rendering a page that holds one takes about 15% less time. The decoded pixels are the same as before. Progressive JPEGs decode at about the same speed as before, some a little slower.
