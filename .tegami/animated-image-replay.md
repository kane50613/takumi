---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
---

# Long GIF, APNG and WebP animations render faster

Rendering a video or an animation from a GIF, APNG or animated WebP with many frames no longer slows down as the image plays. Each frame is now drawn on top of the one before it, where every frame used to start over from the first. An animated image takes more of the cache's `maxBytes`, for the canvases kept between frames.
