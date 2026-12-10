---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
  takumi-paint: minor
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  "@takumi-rs/helpers": minor
---

# Emoji stay text while they draw as images

`takumi-js` now draws an emoji image over the space the emoji takes in the text, instead of replacing the emoji with an `<img>` node. Lines wrap and align around the emoji as they do around any other character. Selectors such as `:first-child` and `:empty` match the tree you wrote, and a sequence joined by `U+200D`, such as 👨‍👩‍👧, draws as one image.

Other changes to emoji:

- An emoji that a loaded font draws now comes from that font. Only an emoji no font draws fetches an image, so `emoji: "from-font"` is needed only to fetch none.
- A `loadGraphemeImages` hook draws images of your own in place of `emoji`. It gets the grapheme clusters no loaded font draws and returns the image `src` for the ones it maps:

  ```tsx
  await render(<div>Ship it 🚀</div>, {
    loadGraphemeImages: (clusters) =>
      clusters.includes("🚀") ? { "🚀": "https://example.com/rocket.svg" } : undefined,
  });
  ```

- An emoji whose image fails to fetch now falls back to the fonts instead of leaving an empty space.
- An HTML string goes to the renderer as written, whatever `emoji` says.

The renderers take this as an option of their own:

- `graphemeImages` maps a grapheme cluster to the image `src` drawn in its place. The `src` resolves as an `<img>`'s does, so it can be a URL, a `data:` URI, or SVG markup. The image draws one em tall and keeps its aspect ratio, with Twemoji's 0.1em and 0.05em margins and 0.1em below the baseline, and shadows and `background-clip: text` take its alpha as they take a color glyph's. In PDF, an SVG image casts no blurred `text-shadow`. The Rust option builders take it as `grapheme_images`, a `GraphemeImages` collected from `(cluster, src)` pairs.
- `needs` reports `missingClusters`, the grapheme clusters that hold a character no font draws. It also reports the URLs of the grapheme images the text uses with the other images.
- `prepare` takes `loadGraphemeImages`, a hook that maps `missingClusters` to image `src`s. `emojiGraphemeImages` from `@takumi-rs/helpers/emoji` builds one from an emoji set.

```ts
const prepared = await renderer.prepare(node, {
  graphemeImages: { "★": "https://example.com/star.svg" },
  loadGraphemeImages: emojiGraphemeImages("twemoji"),
});
```

`extractEmojis` is deprecated.

#### Migration

Pass `emojiGraphemeImages` to `prepare` in place of rewriting the tree with `extractEmojis`.

```diff
- const prepared = await renderer.prepare(extractEmojis(node, "twemoji"));
+ const prepared = await renderer.prepare(node, { loadGraphemeImages: emojiGraphemeImages("twemoji") });
```
