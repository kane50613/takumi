---
packages:
  takumi-core: patch
  "@takumi-rs/helpers": patch
---

# An image key with spaces around it is found from Rust

The map a Rust caller gives to `images` may keep the spaces or line breaks around a URL, and an `<img>` with the same `src` finds its image again. Reading an image URL that holds a long run of spaces no longer slows down before the fetch starts.
