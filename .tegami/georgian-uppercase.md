---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Georgian text stays readable under `text-transform: uppercase`

Text written only in Georgian capitals (Mtavruli) now draws with the ordinary letters, as mixed text already did. Few fonts have the capitals.
