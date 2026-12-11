---
packages:
  takumi-core: patch
---

# A right-aligned line ending in RTL text and U+3000 lines up with its edge

On an LTR line aligned right or center, a U+3000 at the end of right-to-left text now hangs by its own width. Before, the line measured the hanging space from the wrong side of the text. When a space that does not hang, such as U+200A, came before the U+3000, the line used that space's width instead and moved its text away from the edge. A debug build stopped with an assertion on such a line.
