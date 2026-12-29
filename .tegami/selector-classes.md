---
packages:
  takumi-core: patch
---

# Reuse class names across stylesheets

When several stylesheets match the same element, Takumi splits its `class` attribute once. Repeating a class still applies each matching rule once.
