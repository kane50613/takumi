---
packages:
  takumi-pdf: patch
  takumi-core: patch
---

# Write PDFs with many text runs faster and smaller

Neighbouring text and solid boxes now share one drawing state in the page content. A 51-page table renders about 10% faster in WebAssembly and its file is 11% smaller. The pages look the same.
