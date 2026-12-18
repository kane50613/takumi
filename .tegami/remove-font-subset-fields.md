---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# Font descriptors drop `subsetOf`, `subsetRank`, and `ranges`

A font descriptor names its family with `name` and the codepoints it serves with `unicodeRange`. Register each subset of a family under the same `name`.

#### Migration

```diff
  fonts: [
    {
-     subsetOf: "Inter",
-     subsetRank: 1,
-     ranges: [[0x370, 0x3ff]],
+     name: "Inter",
+     unicodeRange: [[0x370, 0x3ff]],
      data: () => fetch(greekUrl).then((response) => response.arrayBuffer()),
    },
  ],
```
