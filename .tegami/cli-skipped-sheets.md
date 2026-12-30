---
packages:
  takumi-cli: patch
  "@takumi-rs/cli": patch
---

# The CLI warns once about a sheet it cannot load

A style sheet that several `@import` rules name gave a warning for each of them. It is now reported once, and a document with many such rules takes less memory.
