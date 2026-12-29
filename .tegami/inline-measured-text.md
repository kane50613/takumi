---
packages:
  takumi-core: patch
  takumi: patch
---

# Reuse measurements after whitespace collapses

Table cells can now use the width and height of the text that layout prepared, even when collapsing spaces changed the string. Text that needs another line still wraps to the available width.
