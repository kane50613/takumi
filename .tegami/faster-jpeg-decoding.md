---
packages:
  takumi-core: patch
---

# Pages with JPEG photos render faster

Baseline JPEGs, the kind most cameras and tools write, now decode faster. A page that shows a photo at 1920 × 1280 renders in about 20% less time in the native build. At full resolution, the decoded pixels are unchanged. Progressive JPEGs take about as long as before at full resolution.

When a page displays a large JPEG at a small size, Takumi now decodes a smaller image before resizing it. This saves time and memory for both baseline and progressive JPEGs. Fine details in thumbnails may look slightly different.
