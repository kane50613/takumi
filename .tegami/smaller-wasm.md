---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
  takumi-core: patch
---

# Smaller WebAssembly files

Browsers and edge functions download less:

| Package           | Before, with Brotli | After    |
| ----------------- | ------------------- | -------- |
| `@takumi-rs/wasm` | 1,425 KB            | 1,184 KB |
| `takumi-pdf`      | 1,531 KB            | 1,236 KB |
| `takumi-paint`    | 1,078 KB            | 998 KB   |
