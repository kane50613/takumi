---
packages:
  "@takumi-rs/wasm": minor
  takumi-core: minor
---

# The WebAssembly binary loads Geist only when a render needs it

`@takumi-rs/wasm` no longer carries the built-in Geist font in its core binary, which is 29 KB smaller gzipped. The font ships as `takumi_wasm_font.wasm`, a module that holds the font in its memory, and `@takumi-rs/wasm/chunks/font` resolves it for each runtime as the other chunks do. A render loads it the first time its text falls back to Geist, which means a character no registered font draws, or a `font-family` that names Geist. A renderer whose fonts draw all its text never fetches it, and every render draws what it did before.

`Fonts::install_system_fonts` in `takumi-core` replaces a registry's system fonts and keeps its registered faces.
