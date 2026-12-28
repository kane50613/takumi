---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi-svg: patch
  takumi: patch
  takumi-cli: patch
  "@takumi-rs/cli": patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/image-response": patch
  takumi-js: patch
---

# PNG and APNG files encode faster on most cards

PNG images and APNG frames decode to the same pixels as before, but the file bytes and sizes can change. This also applies to PNG images embedded in ICO and SVG files. If you compare files byte for byte, update your snapshots.
