---
packages:
  takumi-core: patch
  takumi-svg: patch
---

# Inline SVG with a filter now shows in SVG output

When SVG output embeds an inline `<svg>` as a `data:` image, the markup now declares its namespaces and is valid XML. Before, it had no `xmlns`, so browsers drew nothing.
