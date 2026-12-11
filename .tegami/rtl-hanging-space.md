---
packages:
  takumi-core: patch
---

# Right-aligned lines ending in RTL text and U+3000 reach the edge

On a line aligned right or center, a U+3000 that ends right-to-left text now hangs past the edge by its own width. Before, when a U+200A came before the U+3000, only the U+200A hung, so the text stopped short of the edge, and a debug build panicked.

```diff
  <div style="width: 96px; text-align: right">ژ/&#8202;&#12288;11</div>
- the first line ends 15px before the right edge
+ the first line ends at the right edge, with U+3000 hanging past it
```
