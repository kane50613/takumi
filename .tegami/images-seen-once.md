---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Images drawn once no longer fill the cache

A server that draws a new photo for every request kept them all until the cache was full. Images nobody has drawn again now share an eighth of `maxBytes`, except for the newest one and images under 64 KiB. In a test with a new photo each time, peak memory went from 164 MB to 52 MB. Images that return stay in the cache as before.
