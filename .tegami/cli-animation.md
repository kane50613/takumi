---
packages:
  takumi-cli: minor
  "@takumi-rs/cli": minor
---

# Render CSS animations, video, and contact sheets from the CLI

`takumi` now renders CSS `@keyframes` animations directly to `.gif`, `.apng`, and animated `.webp` (when timeline flags such as `--fps` are passed), encodes `.mp4`, `.webm`, and `.mov` through `ffmpeg`, samples any moment with `--at`, and builds labeled contact sheets with `--sheet`. Still images and PDFs default to the end of finite animations so fade-in pages appear settled unless `--at` is set.
