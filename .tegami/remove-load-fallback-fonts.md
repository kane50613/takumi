---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
---

# `loadFallbackFonts` is removed in favor of `loadFallbacks`

`loadFallbackFonts` and the `FallbackFontsLoader` type are gone. `loadFallbacks` takes each grapheme no font draws, marked `emoji` or `text`, and returns fonts to load and images to draw.

#### Migration

```diff
- loadFallbackFonts: (characters) => googleFonts({ families: ["Noto Sans JP"], text: characters.join("") }),
+ loadFallbacks: async (fallbacks) => {
+   const text = fallbacks
+     .filter(({ type }) => type === "text")
+     .map(({ grapheme }) => grapheme)
+     .join("");
+
+   return (await googleFonts({ families: ["Noto Sans JP"], text })).map((font) => ({ type: "font", font }));
+ },
```
