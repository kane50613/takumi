---
packages:
  takumi-core: patch
---

# `Path::stroke` returns sooner for extremely wide strokes

`Path::stroke` could take over a minute for a dashed curve with a width near the largest `f32`. It now stops splitting the curve at the same depth as [Skia](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkStroke.cpp).
