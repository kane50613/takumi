---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
---

# `needs` reports the current URLs for each font file

When several URLs supplied the same font, `needs` could omit a newly loaded URL or keep reporting one you had removed. A document no longer keeps the file in memory after you forget its last URL and the renders using it finish.

```rust
fonts.forget_font_file("copy.ttf");
// Before: ["copy.ttf", "original.ttf"]
// After: ["original.ttf"]
let urls = needs(options).loaded_font_files;
```
