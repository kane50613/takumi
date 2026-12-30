---
packages:
  "@takumi-rs/helpers": minor
  takumi-js: minor
  takumi-pdf: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# The downloads of a render can hold 256 MiB together

The images and `@font-face` files of one render now share a limit of 256 MiB, next to the limit of 32 MiB for each file. A render that goes past it rejects with an error that names the file. At most 16 files download at a time. When you set `images.maxBytes` above 256 MiB, all the files together can hold that much.
