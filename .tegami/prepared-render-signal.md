---
packages:
  "@takumi-rs/core": patch
---

# A prepared document no longer follows the signal it was prepared with

A render of a prepared document could fail with an `AbortError` when the signal passed to `prepare()` had been aborted since. It happened when the renderer had to load a `@font-face` file again and the download failed. Such a render now follows only the signal passed to `render()`.
