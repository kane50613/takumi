---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# Long tagged PDFs take less time to write

The tags and other objects of a long PDF are now compressed on several threads. In WebAssembly they still use one. Text that continues on the same line shares one text object, which makes tables slightly smaller.

A PDF shows the same pages, text and tags as before, but its bytes differ from those of earlier versions. Update any stored checksums of rendered PDFs.
