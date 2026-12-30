---
packages:
  takumi-core: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# A document asks for the font URLs it names

When two URLs gave the same font file, a document that names one of them was also reported to need the other. `prepare` then checked and fetched an address that is not in the document. It now asks for the URL in its own `@font-face` rule.
