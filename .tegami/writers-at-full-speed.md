---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
---

# JPEG files take about 30% less time than in 2.24.2

A photo takes 30% less time to render to JPEG at quality 75, with files 2% smaller. In Rust, an application built for size now keeps the encoders at full speed.
