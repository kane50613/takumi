---
packages:
  takumi-core: patch
---

# WOFF2 fonts decode faster and in less memory in native builds

Registering a large CJK WOFF2 font such as Noto Sans TC takes about 30% less time in native builds, and decoding it peaks at 1.8 times the decoded font's size instead of 2.9 times. Registering a WOFF2 file now fails with `FontError::Woff` when the file:

- claims tables more than 100 times its own size, or more than 128 MiB in total
- repeats a table tag within one font
- declares a metadata or private data block that runs past its end
