---
packages:
  takumi-core: patch
---

# The first HTML document renders sooner

The built-in styles of an HTML element are now read when a document first uses that element. A process used to read the styles of every element before its first render.
