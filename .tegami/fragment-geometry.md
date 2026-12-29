---
packages:
  takumi-core: patch
---

# Keep grid tracks and table borders with the fragment that uses them

When a parent tries more than one grid size, absolutely positioned children now use the tracks and grid lines of the chosen size. Painting a table reads its borders from that same fragment and no longer copies them into a second table.
