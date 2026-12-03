---
packages:
  takumi-core: patch
---

# WOFF2 fonts decode faster and in less memory

takumi-core now decodes WOFF2 fonts itself instead of through `wuff`, writing each table straight to its place in the font. In native builds a large CJK font such as Noto Sans TC decodes about 30% faster and peaks at 1.8 times its decoded size instead of 2.9 times. A WOFF2 file whose tables claim more than 100 times its size or more than 128 MiB, or that repeats a table tag within one font, fails with `FontError::Woff` before any table memory is reserved.
