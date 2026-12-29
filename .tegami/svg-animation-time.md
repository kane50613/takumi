---
packages:
  takumi-svg: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Use the requested animation time in SVG exports

When you set `timeMs`, `renderSvg` embeds the frame an animated GIF, WebP or APNG shows at that time. It used to embed the first frame, or the whole file when the image was passed as bytes.

An image node of raw RGBA pixels, which SVG exports left out, is drawn.
