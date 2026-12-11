---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  "@takumi-rs/helpers": major
---

# `stylesheets` and `keyframes` are removed in favor of `css`

The `stylesheets` and `keyframes` render options are gone, along with the `Keyframes`, `KeyframesMap`, and `KeyframesRuleList` types. Pass stylesheet text and `{ keyframes, steps }` rules through `css`. The result of `fromJsx` no longer has the hidden `stylesheets` alias of `css`.

#### Migration

```diff
  await render(<Card />, {
-   stylesheets: [sheet],
-   keyframes: { fade: { from: { opacity: 0 }, to: { opacity: 1 } } },
+   css: [
+     sheet,
+     {
+       keyframes: "fade",
+       steps: [
+         { offset: "from", style: { opacity: 0 } },
+         { offset: "to", style: { opacity: 1 } },
+       ],
+     },
+   ],
  });

- const { node, stylesheets } = await fromJsx(<Card />);
+ const { node, css } = await fromJsx(<Card />);
```
