---
packages:
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  "@takumi-rs/helpers": minor
  takumi-js: minor
---

# Emoji draw as glyphs of their text

`takumi-js` now draws each emoji as a glyph of its text instead of splitting it out into an image element, so an emoji wraps, aligns, and takes `text-shadow` like any other character. HTML strings go to the renderer's Rust parser whatever the `emoji` option.

`emoji` also takes a function that returns the image for a grapheme cluster, as bytes or SVG markup:

```tsx
await render(<div>Ship it 🚀</div>, {
  emoji: (cluster) => loadEmoji(cluster),
});
```

`loadFallbackFonts` receives the clusters that hold the characters no font draws, as `{ clusters }`, and may return `{ fonts, glyphs }`, where `glyphs` maps a cluster to its image. `emojiImages` in `@takumi-rs/helpers/emoji` gives an image set's SVG for each emoji cluster.

#### Migration

`extractEmojis` is deprecated. On your own renderer, return `glyphs` from `loadFallbackFonts` instead:

```diff
-await renderer.prepare(extractEmojis(node, "twemoji"), options);
+const twemoji = emojiImages("twemoji");
+await renderer.prepare(node, {
+  ...options,
+  loadFallbackFonts: async (_characters, { clusters }) => ({
+    glyphs: Object.fromEntries(
+      await Promise.all(clusters.map(async (cluster) => [cluster, await twemoji(cluster)])),
+    ),
+  }),
+});
```
