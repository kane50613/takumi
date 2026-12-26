---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Render a still stretch of an animation once

`write_animation` and `render_animation` now reuse a rendered frame until the scene can change. A scene with no animation renders once, and an animated image renders again when its next frame is due. The output is unchanged.
