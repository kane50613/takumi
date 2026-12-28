---
packages:
  takumi-core: patch
---

# Count the gradient stops an SVG paints

An SVG image may paint 4,000,000 path commands, dashes and drawing steps before it draws nothing. The stops of a gradient now count too, once for each fill or stroke that paints with it.
