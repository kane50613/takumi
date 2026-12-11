---
packages:
  takumi-js: minor
  "@takumi-rs/helpers": minor
---

# Emoji stay text while they draw as images

`takumi-js` now draws an emoji image over the space the emoji takes in the text, instead of replacing the emoji with an `<img>` node. Lines wrap and align around the emoji like any other character. Selectors such as `:first-child` and `:empty` match the tree you wrote, and a sequence joined by `U+200D`, such as 👨‍👩‍👧, draws as one image.

- An emoji that a loaded font draws now comes from that font. Only an emoji no font draws fetches an image.
- An emoji whose image fails to fetch now falls back to the fonts instead of leaving an empty space.
- `emoji: false` fetches no emoji image. `"from-font"` still works as a deprecated name for it and prints a deprecation warning once.
- An HTML string goes to the renderer as written, whatever `emoji` says.

`extractEmojis` from `@takumi-rs/helpers/emoji` is deprecated.

#### Migration

```diff
- const prepared = await renderer.prepare(extractEmojis(node, "twemoji"));
+ const prepared = await renderer.prepare(node, { loadFallbacks: defaultFallbacks() });
```
