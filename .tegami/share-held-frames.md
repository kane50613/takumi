---
packages:
  takumi-raster: patch
---

# Still parts of an animation use less memory

When a scene stands still, its frames now share one picture. Before, every frame held a copy of its own, and the encoder compared the copies pixel by pixel.
