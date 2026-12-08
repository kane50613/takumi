---
packages:
  takumi-core: patch
---

# A grid with a huge repeat of line names lays out at once

`grid-template-rows: subgrid repeat(10000000, [a b c d e f])` used to take seconds and gigabytes while takumi listed every repetition's names. It now lays out in milliseconds, and each name resolves to the same line as before.
