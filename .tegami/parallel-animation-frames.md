---
packages:
  takumi-raster: patch
  takumi: patch
---

# Render animation frames on several cores

Rust's `render_animation` can draw frames on several cores for both single-scene and multi-scene animations. It returns the frames in playback order.
