---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# The options marked for removal in v3 are gone

A render no longer reads `stylesheets` or a top-level `keyframes`, and a font no longer reads `ranges` or `subsetOf`. Each is now ignored like any unknown option.

#### Migration

```diff
  render(node, {
-   stylesheets: [css],
+   css: [css],
  });
```

A top-level `keyframes` list moves into the CSS as `@keyframes` rules, or as rule objects in `css`:

```diff
  render(node, {
-   keyframes: [{ name: "spin", keyframes: [...] }],
+   css: ["@keyframes spin { from { rotate: 0deg } to { rotate: 360deg } }"],
  });
```

```diff
- { data, ranges: [[0x4e00, 0x9fff]], subsetOf: "Noto Sans" }
+ { data, unicodeRange: [[0x4e00, 0x9fff]], name: "Noto Sans" }
```
