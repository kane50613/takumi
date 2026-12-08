---
packages:
  takumi-pdf: patch
---

# PDF document IDs are written in hex

A PDF's document ID and XMP instance ID are now the hash's 32 hex digits instead of base64, as Skia writes its PDF IDs.
