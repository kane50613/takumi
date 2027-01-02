---
packages:
  takumi-cli: minor
  "@takumi-rs/cli": minor
  takumi-core: patch
  takumi-raster: patch
---

# Render CSS animations, video, and contact sheets from the CLI

`takumi` now renders CSS `@keyframes` animations directly to `.gif`, `.apng`, and animated `.webp` (when timeline flags such as `--fps` are passed), encodes `.mp4`, `.webm`, and `.mov` through `ffmpeg`, samples any moment with `--at`, and builds labeled contact sheets with `--sheet`.

Still images and PDFs now default to the end of finite CSS animations so fade-in pages appear settled. Pass `--at 0s` to preserve the previous `0ms` frame:

```sh
// Before (rendered at 0ms)
takumi card.html -o card.png

// After (default settles finite animations; pass --at 0s for 0ms)
takumi card.html -o card.png --at 0s
```
