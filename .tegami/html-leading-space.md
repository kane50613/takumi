---
packages:
  takumi-core: patch
---

# HTML with many comments before its content parses faster

White space between comments at the start of a source was removed one piece at a time, each moving all the rest. It is now removed at once.
