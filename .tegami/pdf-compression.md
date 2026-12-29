---
packages:
  takumi-pdf: patch
---

# Reduce temporary storage when compressing PDF streams

Small documents no longer allocate a separate 32 KiB transfer buffer. The compressor writes into the stream's own storage.
