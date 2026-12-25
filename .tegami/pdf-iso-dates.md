---
packages:
  takumi-pdf: minor
---

# PDF dates take what `toISOString()` writes, and keep a UTC offset

`metadata.creationDate` and an attachment\x27s `modificationDate` now accept `new Date().toISOString()` and an offset such as `+08:00`. Both failed with `invalid creationDate`. The PDF keeps the offset you give, and drops the fraction of a second.

In Rust, `PdfDate` has a new field, `utc_offset_minutes`. Set it to `0` for UTC.
