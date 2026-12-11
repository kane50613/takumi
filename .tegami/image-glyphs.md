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

# Emoji stay text while they draw as images, and one `loadFallbacks` hook covers what no font draws

`takumi-js` now draws an emoji image over the space the emoji takes in the text, instead of replacing the emoji with an `<img>` node. Lines wrap and align around the emoji as they do around any other character. Selectors such as `:first-child` and `:empty` match the tree you wrote, and a sequence joined by `U+200D`, such as 👨‍👩‍👧, draws as one image.

Other changes to emoji:

- An emoji that a loaded font draws now comes from that font. Only an emoji no font draws fetches an image.
- `emoji: false` fetches no emoji image. `"from-font"` still works as a deprecated name for it, and prints a deprecation warning once.
- An emoji whose image fails to fetch now falls back to the fonts instead of leaving an empty space.
- An HTML string goes to the renderer as written, whatever `emoji` says.

`graphemeImages`, satori's option, draws a grapheme as an image of your own, whatever the fonts draw. The `src` resolves as an `<img>`'s does, so it can be a URL, a `data:` URI, or SVG markup. The image draws one em tall and keeps its aspect ratio, with Twemoji's 0.1em and 0.05em margins and 0.1em below the baseline. Shadows and `background-clip: text` take its alpha as they take a color glyph's, except that in PDF an SVG image casts no blurred `text-shadow`.

```tsx
await render(<div>Ship it 🚀</div>, {
  graphemeImages: { "🚀": "https://example.com/rocket.svg" },
});
```

`loadFallbacks` replaces `loadFallbackFonts`. A render calls it once with the graphemes no loaded font draws, each marked `emoji` or `text`, and it returns fonts to load and images to draw in their place:

```tsx
await render(<div>Ship it 🚀 出貨</div>, {
  loadFallbacks: async (fallbacks) => {
    const text = fallbacks.map(({ grapheme }) => grapheme).join("");
    const fonts = await googleFonts({ families: ["Noto Sans TC"], text });

    return [
      ...fonts.map((font) => ({ type: "font", font })),
      { type: "image", grapheme: "🚀", src: "https://example.com/rocket.svg" },
    ];
  },
});
```

- `defaultFallbacks({ emoji })` returns the hook that draws each emoji as an image from an emoji set. `takumi-js` uses it for its `emoji` option, so a `loadFallbacks` of your own replaces the emoji images unless it calls `defaultFallbacks()` too.
- A renderer from `@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, or `takumi-paint` draws emoji as images when its `prepare()` takes `loadFallbacks: defaultFallbacks()`.
- The missing-character warning now points to `loadFallbacks`.
- In Rust, the option builders take `grapheme_images`, a `GraphemeImages` collected from `(grapheme, src)` pairs, and `RenderNeeds::fallbacks` lists each grapheme no font draws as a `Fallback`, `Emoji` or `Text`.

`loadFallbackFonts` and `extractEmojis` still work and are deprecated.

#### Migration

```diff
- const prepared = await renderer.prepare(extractEmojis(node, "twemoji"));
+ const prepared = await renderer.prepare(node, { loadFallbacks: defaultFallbacks() });
```

```diff
- loadFallbackFonts: (characters) => googleFonts({ families: ["Noto Sans JP"], text: characters.join("") }),
+ loadFallbacks: async (fallbacks) => {
+   const text = fallbacks.map(({ grapheme }) => grapheme).join("");
+
+   return (await googleFonts({ families: ["Noto Sans JP"], text })).map((font) => ({ type: "font", font }));
+ },
```
