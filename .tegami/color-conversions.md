---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Color functions convert colors as Chromium does

`hsl()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`, `color()`, relative colors, and `color-mix()` now convert through a port of Chromium's own color conversions, so colors that came out a level off now match Chromium. Hues wrap into 0 to 360 degrees, and HSL and HWB percentages clamp, as Chromium's parser does.

The `color` crate is no longer a dependency, which makes the WebAssembly build smaller.
