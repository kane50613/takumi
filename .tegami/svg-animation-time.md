---
packages:
  takumi-svg: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Use the requested animation time in SVG exports

When you set `timeMs`, `renderSvg` embeds the animated image frame visible at that time. Previously it always embedded the first frame.
