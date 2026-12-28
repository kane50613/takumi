---
packages:
  takumi-core: patch
---

# Pages with JPEG photos render faster

Baseline JPEGs, the kind most cameras and tools write, now decode in about 15 to 19% less time in the native build. In the WASM build, rendering a page that holds one takes about 15% less time. At full resolution, the decoded pixels are unchanged. Progressive JPEGs take about as long as before at full resolution.

When a page displays a large JPEG at a small size, Takumi now decodes a smaller image before resizing it. This saves time and memory for both baseline and progressive JPEGs. Fine details in thumbnails may look slightly different.
