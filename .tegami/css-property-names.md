---
packages:
  takumi-core: patch
---

# CSS property names use a shared index

Stylesheets and style objects still accept the same names, including aliases such as `word-wrap` and `grid-gap`. Takumi builds the property index at compile time.
