---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
---

# Renderers count more of what they keep in memory

A server rendering many different stylesheets, Tailwind classes or SVGs could use much more memory than `cacheStats()` reported. The cache now counts the parsed rules, indexes and drawing data it keeps. It can evict older entries sooner at the same `maxBytes` setting.

Registered fonts and fonts in use no longer take space away from cached images and glyphs. `cacheStats()` still includes those fonts, so the total can exceed `maxBytes`. A single image can now use the full cache budget.
