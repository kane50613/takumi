---
packages:
  takumi-cli: patch
  "@takumi-rs/cli": patch
---

# The CLI decodes an image at the size it draws

`takumi` decoded every image of a document at its full size before the render. It now decodes a bitmap when it is drawn and at that size, as the Node.js and WebAssembly packages do. A page with many large images takes less time and memory.
