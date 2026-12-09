---
packages:
  takumi-core: minor
  takumi: minor
---

# Draw images as the glyphs of grapheme clusters

`ImageGlyphs` builds a font that draws a PNG in place of each grapheme cluster it holds, such as an emoji from an image set. Register the font like any other, and its images take part in font fallback, shaping, and line breaking. A ZWJ sequence or a character with `U+FE0F` draws as its one image, and each image is one em tall and as wide as its aspect ratio.

`RenderNeeds::missing_clusters` lists the grapheme clusters that hold a character no font draws, the keys an image set looks up.

```rust
let mut glyphs = ImageGlyphs::default();

glyphs.insert("👋", wave_png)?;
fonts.register(FontResource::new(glyphs.to_font()))?;
```
