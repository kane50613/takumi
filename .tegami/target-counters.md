---
packages:
  takumi-core: minor
  takumi: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
---

# Print page numbers next to links in a PDF

Use `a::after { content: target-counter(attr(href), page) }` to show the page each link points to. For nested section numbers such as `2.1`, use `target-counters(attr(href), section, ".")`. Existing `targetPageNumber` classes keep working.
