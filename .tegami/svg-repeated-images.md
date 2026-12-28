---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
---

# SVGs that repeat an image decode it once

An image that an SVG draws many times in a row, for example through `<use>`, used to be decoded for every copy. It is now decoded once.

A render also ends with an error when an SVG or the CSS filters of a page ask for far more pixels than a picture needs, instead of running on. An SVG may allocate, decode and filter about 2.1 billion pixels, and the CSS filters of one render about 1.1 billion. A 1200 × 630 card can filter its whole surface about 1,400 times before it gets there.
