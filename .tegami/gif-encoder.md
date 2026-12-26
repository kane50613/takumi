---
packages:
  takumi-raster: patch
---

# Animated GIFs encode several times faster and lose fewer colors

Each frame now writes only the pixels that changed, and a new color reduction replaces the slower one. On one thread, 24 frames of 800×420 encode about 57 times faster when a progress bar moves, and about 5 times faster when a gradient changes everywhere. Frames with more than 256 colors stay closer to the source, and most files get smaller.

A shape that moves over a transparent background no longer leaves a trail.
