---
packages:
  "@takumi-rs/helpers": patch
  takumi-js: patch
---

# A failed image stops the other downloads

When a required image fails to download, the other downloads that only this render waits for are now cancelled.
