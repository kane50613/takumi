---
packages:
  takumi-core: patch
---

# Curves with an extremely wide stroke draw faster

A curve whose stroke is many times wider than any image could take seconds to draw. It now stops splitting at the same depth as [Skia](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkStroke.cpp).
