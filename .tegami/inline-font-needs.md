---
packages:
  takumi-core: patch
---

# Speed up documents that reuse an embedded font

When collecting resources, Takumi records the URLs of a loaded font file once per pass, even when many elements use that font.
