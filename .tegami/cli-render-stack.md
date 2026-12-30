---
packages:
  takumi-cli: patch
  "@takumi-rs/cli": patch
---

# The CLI renders deeply nested documents on Windows

`takumi` now renders on a thread with enough stack for a document nested to the limit. The main thread of a Windows program has 1 MiB, which held about 200 nested blocks.
