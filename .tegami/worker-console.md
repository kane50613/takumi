---
packages:
  "@takumi-rs/core": patch
  takumi-js: patch
  takumi-pdf: patch
---

# Each Node.js worker prints its own render warnings

When several workers used Takumi, the first one to create a renderer could receive warnings from the others. Each worker now prints warnings through its own `console.warn`, even when another worker created a renderer first.
