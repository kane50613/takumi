---
packages:
  "@takumi-rs/wasm": patch
  "@takumi-rs/core": patch
  takumi-core: patch
---

# Place fallback accents from the drawn outline

When a font has no anchor data for an accent, Takumi now places the accent by measuring the same outline it draws. In a variable font, such an accent can move by up to 3 font units. The WebAssembly download is also smaller.
