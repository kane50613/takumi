---
packages:
  takumi-raster: patch
---

# Clipped edges round as Chrome rounds them

A shape drawn under a clip, such as `overflow: hidden` with rounded corners, now multiplies its own coverage by the clip's before rounding once, as Chrome does. A translucent group under a clip takes its opacity before the clip. Pixels along such edges can change by a level or two.
