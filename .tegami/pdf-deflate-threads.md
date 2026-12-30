---
packages:
  takumi-pdf: minor
  "@takumi-rs/core": patch
  takumi-cli: patch
---

# Long PDFs render faster on machines with more than one core

The native binding and the CLI now compress finished pages on other cores while the next pages are laid out. The file is the same byte for byte. Rust users can turn this on with the new `rayon` feature of `takumi-pdf`.
