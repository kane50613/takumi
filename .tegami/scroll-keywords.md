---
packages:
  takumi-core: minor
  takumi: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
  takumi-cli: minor
---

# `overflow: auto`, `word-wrap`, and `position: sticky` work

- `overflow: auto` and `scroll` clip like `hidden`. No scrollbar is drawn. They were ignored, so the content spilled out of the box.
- `word-wrap` is read as `overflow-wrap`, the property it was renamed to.
- `position: sticky` keeps the box where it lays out and holds the absolute boxes inside it. `top` and the other offsets do nothing.

The Tailwind classes `overflow-auto`, `overflow-scroll`, and `sticky` work too.

A box with a fixed height and `overflow: auto` now cuts off what does not fit. Set `overflow: visible` to keep it.
