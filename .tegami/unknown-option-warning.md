---
packages:
  "takumi-js": patch
  "@takumi-rs/bindings-js": patch
---

# A misspelled option prints a warning

`render`, `measure`, `renderSvg`, `renderAnimation` and `ImageResponse` now warn about an option they do not have, such as `heigth`, and suggest the name you likely meant.
