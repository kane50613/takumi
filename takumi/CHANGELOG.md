## takumi@2.28.0

### JPEG output blends translucent pixels over black

Semi-transparent elements and antialiased edges on a transparent canvas now blend over black when encoded as JPEG instead of keeping their unmultiplied RGB channels at full brightness. Opaque images stay on the unchanged fast path.

### Animations export faster on one thread

`write_animation` styles each frame once when it has a single thread. A GIF of 60 small cards takes about 14% less time per frame. The output is byte-identical.

### Curves with huge coordinates stay inside their shape

A quadratic curve with coordinates in the hundreds of millions could paint pixels outside its own bounds.

### Render paged documents as one image per page

- Render paginated documents as one PNG, JPEG, WebP, or SVG per page with a `%d` (or zero-padded `%03d`) placeholder in `-o`, matching the PDF layout (`@page` rules, margin boxes, `--page`, `--margin`, `--pages`, `--header`, `--footer`, `--background`, `--dpr`, and `--quality`).

  ```sh
  takumi report.html -o page-%02d.png --dpr 2
  # writes page-01.png, page-02.png, ...
  ```

### PNG rendering on Alpine Linux is up to 1.9 times as fast

On musl Linux, a renderer with the default cache budget or a larger one keeps the large buffers of a PNG render for the next one, for images up to 2.8 megapixels. With four cores, Alpine draws 2,200 images per second instead of 1,200. Use one renderer for all requests to get this.

### Lossless WebP encodes photos and gradients several times faster

Cards with photos or gradients now export to lossless WebP much faster. On one thread, a 1200x630 card with a photo encodes 7 to 9 times as fast and a gradient card 4 times as fast, with files up to 2% larger. In WebAssembly, a whole card with a photo renders 1.6 to 1.9 times as fast. Flat cards keep their bytes.

### Large pages with utility classes resolve styles four times as fast

A page whose stylesheet registers many `@property` rules, as Tailwind CSS v4 writes them, no longer copies a custom property whose value stays the same. The style tree of a large page takes 97 ms instead of 388 ms. The output does not change.

### Broader CSS values, 2D-equivalent 3D transforms, and `clip: rect()`

Stylesheets written for browsers now parse more standard and prefixed values without warnings.

- `align-self`, `justify-self`, and `place-self` accept `auto`, `align-items` and `align-self` accept `first baseline`, and `justify-content` accepts `left` and `right`.
- Linear gradients accept side corners in either order (`to right bottom`), and `@charset` parses without a warning.
- `-webkit-sticky`, `-webkit-calc()`, `-webkit-fill-available`, `-moz-available`, and the `-webkit-` and `-moz-` forms of `min-content`, `max-content`, and `fit-content` work like their standard names.
- `translate3d()`, `translateZ(0)`, `scale3d()`, three-value `scale`, `rotateZ()`, and `matrix3d()` work whenever they equal a 2D transform without perspective or Z depth, and a zero Z scale hides the box.
- `clip: rect()` clips absolutely and fixed positioned elements, matching common screen-reader-only hide rules.

```css
/* Before: ignored, so the absolutely positioned element stayed visible */
/* After: clips the element to an empty box and hides it */
.sr-only {
  position: absolute;
  clip: rect(0, 0, 0, 0);
}
.badge {
  position: -webkit-sticky;
  justify-content: right;
  background-image: linear-gradient(to right bottom, #10b981, #2563eb);
  transform: translate3d(12px, 0, 0) rotateZ(4deg);
  scale: 1.1 1.1 1;
}
```

### Repeated templates export to PNG faster

Large, detailed PNGs can render faster when a template changes text over the same photo or gradient. In a Node WASM dashboard benchmark, each render went from about 12.3 ms to 8.0 ms. Keep the same renderer alive across calls so it can reuse parts of the compressed PNG.

### Cards with a photo draw in half the time on x86

Sampling a photo uses the AVX2 or AVX-512 instructions of the CPU. A card with a JPEG background went from 5.1 ms to 2.4 ms of drawing on one core.

### Images drawn once no longer fill the cache

A server that draws a new photo for every request kept them all until the cache was full. Images nobody has drawn again now share an eighth of `maxBytes`, except for the newest one and images under 64 KiB. In a test with a new photo each time, peak memory went from 164 MB to 52 MB. Images that return stay in the cache as before.

### PNG images encode almost three times as fast

On eight 1200x630 cards, encoding PNG takes 26 ms instead of 70 ms on one native core, and 24 ms instead of 41 ms in WebAssembly. Pixels stay the same and files are about 1% smaller. Animated PNGs that mix flat and detailed frames get up to 15% smaller. The bytes of PNG files change, also inside SVG output, and a GIF can list its colors in another order.

### Warn about CSS that is not supported without blaming its spelling

A real property that Takumi does not draw yet no longer comes with advice about its spelling.

```css
.title {
  writing-mode: vertical-rl;
}
/* Before: ignored the property `writing-mode` …, since takumi does not support it. Check its spelling. */
/* After:  ignored the property `writing-mode` …, since takumi does not support it. */
```

Values that change nothing stay silent, such as `border-image: none`, `zoom: 1`, `background-attachment: scroll`, and `text-rendering: optimizeLegibility`. So does `scrollbar-color`. A missing generic font such as `sans-serif` is not blamed on the name, and a missing monospaced font has a message of its own.

### Large and repeating backgrounds draw only what is visible

Pages with large gradient or blended backgrounds, or with tiny repeating tiles, render faster and use less memory. One wide page went from 8.6 s and 816 MB to 0.44 s and 56 MB. Pixels stay the same.

### Decoded bitmaps are scaled down once

A bitmap passed as decoded pixels is scaled down close to its drawn size once, and later renders draw from that copy. This covers `background-image`, which scaled it again for every image, and `<img>` with an odd width or height.

### Photos resize faster on native and WebAssembly

Image resizing now processes four rows at a time with AVX-512, AVX2, NEON, and WebAssembly SIMD128 instructions, with byte-identical output. Fresh 1200×630 PNG photo cards render 13 to 35% faster on one native core and 8 to 21% faster in WebAssembly.

### Sequence multi-scene films in one HTML file with `data-start` and `data-duration`

Elements carrying `data-start` or `data-duration` now live in layout only during their `[start, end)` window and run a local clock starting at `0` when they enter. Scenes chain automatically in document order when `data-start` is omitted, or reference another element's `id` with an optional offset such as `data-start="intro - 0.5"` for overlaps. Styles, fonts, and persistent untimed layers stay in one HTML document across the CLI (`.mp4`, `.webm`, `.mov`, `.gif`, `.apng`, `.webp`, `--sheet`, `--at`), Node (`@takumi-rs/core`), and Rust. Timed elements are not in the WebAssembly build (`@takumi-rs/wasm`) yet.

```html
<section id="plain" data-duration="3.4">…</section>
<section id="forest" data-start="plain - 0.6" data-duration="4">…</section>
<div class="train"></div>
```

```sh
takumi climb.html -o climb.mp4
```

### Hebrew, Hangul and Indic text shapes more correctly

The font parser and the text shaper are up to date with their sources. Hebrew double yod with patah, Hangul jamo, Indic vowel signs and required kerning draw as the font intends, and damaged font files are rejected earlier.

### Large transparent WebP images take less memory

A lossy WebP with transparency takes less memory and time to decode and scale, most of all when its alpha is stored plainly, as encoders usually do. A page with a large one went from 385 ms and 417 MB to 248 ms and 104 MB. Pixels stay the same.

## takumi@2.27.0

### Render animation frames on several cores

Rust's `render_animation` can draw frames on several cores for both single-scene and multi-scene animations. It returns the frames in playback order.

### `text-box` trims the space above and below text

```jsx
<div style={{ padding: 16, textBox: "trim-both cap alphabetic" }}>Buy now</div>
```

With `textBox` on a button or a title, its text is measured from the cap height of the first line to the baseline of the last. Equal padding then looks equal above and below the label. `text-box-trim` and `text-box-edge` work on their own too.

### Large photos shown small render faster

A photo drawn much smaller than its file is scaled down once and kept in the image cache. A card that shows one 2400 × 1601 photo as six 64px avatars renders in 2.0 ms instead of 27.1 ms on one core.

### Repeated paragraphs render faster

Takumi can reuse the glyphs and positions of a whole paragraph when the text and font settings match. Longer paragraphs take up more of the font’s existing shaping budget.

### Long tables render faster

Rows with the same styles and structure share their layout work, and equal text in a column is measured once. A PDF of a 2,000-row table takes about 6% less time on native and 8% less in WebAssembly.

### Bitmap backgrounds render faster in native builds

Native renders take less time to draw bitmap backgrounds that land between pixels. This can speed up a photo under animated text.

### Images with text render faster

Glyphs now blend all color channels of a pixel at once. Cards and pages with a lot of text gain the most, and the pixels stay the same.

### Animations with a static gradient render faster

Rust's `render_animation` reuses an opaque gradient that covers the frame while other elements move. Streaming encoders keep their existing memory use.

### Animated GIFs encode faster

The GIF encoder looks for pixels to clear only where a frame changed. A 300-frame animation encodes 8 to 21% faster on four threads, with byte-identical output.

### Cards with matching shadows render faster

Takumi reuses blurred shadow masks when cards have the same coverage, blur and crop. It keeps a mask when the same shadow comes twice in a row.

## takumi@2.26.4

### Column flex layout includes table captions

In a column flexbox, a table with `flex: 0 0 90px` and a 10px caption takes 100px in the main axis. The caption no longer takes space away from the grid.

### Frosted glass and backdrop filters render faster

`filter: blur()` and `backdrop-filter` chains now run faster on both single-threaded and multi-threaded native renders. Upright elements produce byte-identical pixels, while a rotated `backdrop-filter` element samples what is behind it with a difference of at most 1 per channel.

### Text indents only once across block children

Set `text-indent: 2em` on a container such as `<div style="text-indent: 2em">First<div>Middle</div>Last</div>`. The text after the block continues without a second first-line indent.

### Full-width spaces can hang at a soft line break

In a narrow block with `white-space: pre-wrap`, a full-width space in `ああ　ああ` can hang past the first line's edge. It stays visible without pushing the preceding characters onto a different line.

### Relative offsets follow the containing block

For a table with a definite height, `tbody { position: relative; top: 100% }` shifts the row group by that height without increasing the space the table takes. Percentage insets also use the containing block when inline markup splits a block into anonymous boxes.

### Read text from each inline fragment

A custom rendering backend reads the text of a run from `TextFragment::text()`, including generated ellipses and hyphens. The byte ranges from `clusters()` are relative to that string instead of the whole paragraph. The stable API in `takumi::prelude` is unchanged.

### Migration

`TextItem::text_range`, `FragmentItems::text()`, and `PaintedInline::text()` are gone.

```diff
-let text = &items.text()[run.text_range.clone()];
+let text = run.text();
```

## takumi@2.26.3

### Lossless WebP encoding is faster

Encoding lossless WebP images now avoids extra pixel copies and uses parallel passes when rayon is enabled, producing identical output bytes.

### Lossless WebP files are smaller and encode on several threads

Our templates encode about 1.4 times as fast on four threads, and the files are 5% smaller. The pixels are the same, but the bytes differ from earlier versions, so update any stored checksums.

### Unknown style object names log a warning

When a React `style` object contains a property name takumi does not support, such as `bakgroundColor` or `msrgin`, the render now warns once telling you to check its spelling. The `unsupported-css` warning matches the code used for stylesheets. Vendor-prefixed names, inert properties such as `cursor`, and entries set to `""` or `false` stay quiet.

```tsx
await render(<div style={{ bakgroundColor: "red" }} />, { width: 100, height: 50 });

// Before: no warning
// After:  takumi: ignored the property `bakgroundColor` in a `style` object, since takumi does not support it. Check its spelling.
```

### Non-sRGB gradients and linear color filters render faster

Color transfer stages now process chunks with inline rounding instead of per-channel `floorf` and `rintf` calls, allowing SIMD vectorization on native and WebAssembly builds while producing byte-for-byte identical pixels and a smaller binary.

### Scaled WebP photos render faster and use less memory

Scaling large WebP images down to card size is faster on both native and WebAssembly with byte-for-byte identical output. On a 2400x1600 photo scaled to 1200x800, a full native render drops from 38 ms to 26 ms for lossy WebP and from 42 ms to 18 ms for lossless WebP, while peak memory for lossless WebP drops by 4.5 MB. In WebAssembly, the same render drops from 53 ms to 37 ms for lossy WebP and from 63 ms to 31 ms for lossless WebP.

### Lossless WebP files from WebAssembly are much smaller

WebAssembly now uses hash-chain matching for lossless WebP instead of encoding only horizontal runs. A 1200x630 docs card drops from 189,988 bytes to 74,630 bytes, and nine public card templates together drop from 370,872 bytes to 207,298 bytes (-44%). Decoded pixels are unchanged, and native output bytes are unchanged.

### Large JPEG photos shrink faster

Drawing a JPEG at a quarter of its size or smaller takes 5 to 20% less time on an Apple M1 Pro and 8 to 65% less in WebAssembly. The pixels are the same.

### CSS angle units match case-insensitively

CSS angle units (`deg`, `grad`, `rad`, and `turn`) now parse in any letter case, matching the CSS Values specification.

```tsx
<div style={{ transform: "rotate(90DEG)" }} />

// Before: ignored
// After:  rotated by 90 degrees
```

### Faster, lower-memory JPEG photo rendering

Rendering a large JPEG photo onto a smaller card takes less time and much less memory, with identical pixels. On x86-64 Linux, drawing a 5.8 MB detailed 4000×3000 photo at 1200×900 drops from 65 ms to 49 ms (and from 58 ms to 40 ms in WebAssembly at 500×375). Peak heap memory for a 4000×3000 photo drops from 79 MB to 34 MB on one thread and 40 MB across eight threads.

## takumi@2.26.2

### Values from `var()` count toward the style memory limit

A long `font-family` or a `marker` URL that comes from `var()` now counts toward the 256 MiB that the styles of one render may copy.

### Large tables lay out and render faster

Tables with single-line cells now reuse measured lines directly and skip empty table decoration work, reducing layout and PDF generation time without changing output.

### Rules under the same `@scope` share their roots

Rules of one style sheet that repeat the same `@scope` now find its roots once.

### Many elements with the same animation render faster

Elements that share an `@keyframes` rule now also share its merged keyframes.

### Scaled photos render much faster

Scaling large PNG and JPEG photos down to card size takes far less time on both native and WebAssembly. On a 2400x1600 photo scaled to 1200x800, a full native render drops from 24 ms to 16 ms for PNG and from 33 ms to 19 ms for JPEG, and the same render in WebAssembly drops from 35 ms to 23 ms for PNG and from 43 ms to 31 ms for JPEG.

Opaque pixels of the photos we measured stay within 1 of 255 per channel of earlier versions. Edges that are almost transparent can change more in their stored color, and some that came out in a wrong color are right now. Update any stored checksums of rendered images that scale bitmaps.

## takumi@2.26.1

### Large tables with collapsed borders take less memory

A large table with `border-collapse: collapse` now stores only the parts of its border grid that it uses.

### Grid items that span many fixed rows or columns are placed faster

A grid with thousands of items at fixed rows or columns now takes much less time to place them.

### Tables with short text in each cell render faster

Large tables take less time to render when the text in each cell fits on one line. Column widths still account for every row.

### Long unbroken text in narrow columns takes less time

Text with thousands of letters and no space now shapes the start of each line once, also where it holds soft hyphens.

### Many CSS counters take less time and memory

Elements that change the same counters now share one list of the changes.

### Table cells that span thousands of rows take less work

Table layout no longer adds up the rows again for each cell that spans them.

## takumi@2.26.0

### Elements that match the same rules share one list of them

Such elements now take less memory. A render holds at most 33,554,432 rules across its different lists. Elements past that keep only their own styles, with a warning.

### A refused `linear()` curve says when a restart helps

A process keeps every `linear()` easing curve it reads, up to 1,048,576 points in all, and ignores new curves after that. The warning about the ignored declaration now says so.

### Image limits account for the work each filter does

A raster image can now use 4,294,967,296 units of drawing work, twice the previous allowance. Backgrounds and offscreen layers count toward the total. SVG convolution and noise filters count their samples. CSS and SVG blurs count the pixels written at each resolution.

A render that exceeds the allowance returns `TooManyPixels`. The largest output image still has 67,108,864 pixels.

### Warnings for skipped selectors and SVG content

A nested selector that is too large, and SVG content past one of the SVG limits, are still left out. Each now reports a warning.

### PNG files are written faster

Writing a PNG takes less time, and the file size stays the same.

### Very large `line-height` values stay finite

A `line-height` that works out too large is now held at the largest finite number, and one that is not a number becomes 0.

### An `inline-flex` box inside a flex item keeps its height

A line that holds an `inline-flex` box with a flex child now sits on the baseline of that child's first line. In a flex item such a line was too tall. With 16px Geist it shrinks from 26px to 21px, the height it already has in a block. A table row with baseline-aligned cells can grow by 5px. PDF pages can break at other places.

### Text in many inline layers paints faster

Each inline layer now reads only its own text and backgrounds.

### The lists in the styles of a document can take 256 MiB

An element whose style differs from its parent's can have its own copy of lists such as `box-shadow`, `filter` or `grid-template-columns`. When the copies of a document take more than 256 MiB, the elements after that are drawn without styles, with a warning.

### An SVG filter reads its number lists once

A long `tableValues` or `values` list of a filter is no longer parsed again for every shape that uses the filter.

### A render that needs too much layout work returns an error

Each layout pass and each page may make 10,000 layout calls plus 4,096 for each box. A render that needs more now returns a layout error.

### Table column spans take less work

Table layout now keeps equal columns of a span together.

### Long documents warn when drawings reach a limit

Text and SVG drawings share four million paint commands per document. Each use counts, even when the drawing comes from the cache. The renderer skips work that exceeds the limit and reports a warning.

### `RenderNeeds` says whether another font file can follow

In Rust, the new `RenderNeeds::more_font_files` field says whether a pending lookup can reach another file, including one from a later font family.

### Boxes that share a path resolve it once

Boxes of the same style and size share the shape of their `clip-path`, and boxes that move along the same `path()` with `offset-path` measure it once. This takes less time and memory.

In `takumi-core`, `ClipKind::Shape` and `ClipKind::ClipPath` hold an `Arc<FillShape>`, and `ClipKind::shape` returns the region of either kind.

## takumi@2.25.1

### Detailed color fonts keep their colors

A PDF or SVG may now draw 67,108,864 path commands of color glyphs, four times as many as before. A PDF that used many different letters of a detailed color font, such as Bitcount Grid Single Ink, drew the later ones in the text color. Text that goes past a color glyph limit now reports a warning.

In the `takumi-core` crate, `ColorGlyph::record` takes the `Warnings` it reports to.

### Migration

```diff
-ColorGlyph::record(&font, location, glyph, &budget)
+let warnings = Warnings::empty();
+ColorGlyph::record(&font, location, glyph, &budget, &warnings)
```

## takumi@2.25.0

### Look up inline boxes directly

Layouts with images, floats or blocks inside a line can find each box from its position in the render tree. They no longer build a table of paths to every box on the line.

### Resume wrapped text from its inline item

When text wraps, layout now keeps the item that supplies the next line's style. It no longer builds a lookup table for the paragraph's styles.

### Cards are written to PNG faster

A 1200 × 630 card of text and flat colors now renders to PNG in about a quarter less time, and its file is about 2% smaller. A page that shows a photo takes about as long as before. The pixels are the same, but the bytes of a file can change.

Takumi now reads and writes PNG with its own code instead of the `png` crate.

### Migration

In `takumi-core`, `PngWriter` replaces `PngEncoding::write` and `png_encoder::write_image_data`. `PngEncoding::encode` returns `Vec<u8>` instead of `io::Result<Vec<u8>>`, and `Pixels::color_type` returns `png_reader::ColorType`.

```diff
- let mut encoder = png::Encoder::new(&mut out, width, height);
- encoder.set_color(pixels.color_type());
- let mut writer = encoder.write_header()?;
- PngEncoding::for_pixels(pixels).write(&mut writer, pixels, None)?;
+ let mut writer = PngWriter::new(&mut out, pixels)?;
+ let data = PngEncoding::for_pixels(pixels).encode(pixels);
+ writer.image_data(&data, None)?;
+ writer.finish()?;
```

### A shared cache stays closer to `maxBytes`

The cache now counts the selectors, conditions and values of the stylesheets and Tailwind classes it keeps, and the spare room of its own index. Tailwind classes longer than 256 bytes are read again for each render instead of being kept.

In Rust, the closure you pass to `Cache::encoded_image` returns only the encoded value, and its type and the variant's implement `HeapSize`.

### Animated text strokes stop at zero width

When an easing curve overshoots, Takumi now clamps negative `-webkit-text-stroke-width` values to `0px`.

### An empty `src` in an HTML string gives a warning

`<img src="">` in an HTML string used to leave out the image without a word. It now logs the warning a node tree already got: "left out the image of an `<img>`, since its `src` is empty." An `<img>` without a `src` stays silent.

The selector `img[src]` now matches such an image too, as in a browser. Its size does not change.

### Variable fonts use their own bold when `@font-face` names no weight

A `@font-face` rule without `font-weight` now offers every weight of a variable font, as browsers do. Bold text used to be the regular weight with a thicker outline. The same holds for `font-stretch` and `font-style`.

```html
<style>
  @font-face {
    font-family: Inter;
    src: url(inter-variable.woff2);
  }
</style>
<h1 style="font-family: Inter; font-weight: 700">Invoice</h1>
<!-- Before: the regular weight with a thicker outline -->
<!-- After: Inter Bold -->
```

Lines set in a weight other than 400 can get wider or narrower. To keep one weight, write it in the rule, such as `font-weight: 400`.

### Renderers count more of what they keep in memory

A server rendering many different stylesheets, Tailwind classes or SVGs could use much more memory than `cacheStats()` reported. The cache now counts the parsed rules, indexes and drawing data it keeps. It can evict older entries sooner at the same `maxBytes` setting.

Registered fonts and fonts in use no longer take space away from cached images and glyphs. `cacheStats()` still includes those fonts, so the total can exceed `maxBytes`. A single image can now use the full cache budget.

### JPEG compression follows the detail in each block

Takumi now leaves out faint detail that a busy block hides. The bytes of a JPEG at the same `quality` change, so compare decoded pixels when you test across versions.

### Fonts leave memory after documents with `@font-face`

A font you unregister, or that a render listed in `fonts`, no longer stays in the cache because an earlier document had an `@font-face` rule with `local()` or a `url()` that had not loaded.

### A picture that draws too many pixels fails

A render now ends with the error "The picture draws too many pixels" when the layers, patterns and filters of an SVG, or the CSS filters of a page, draw more than about 2.1 billion pixels. Such a picture used to keep the render running.

CSS filters can run over a whole 1200 × 630 card about 2,800 times before that.

### Long GIF, APNG and WebP animations render faster

Rendering a video or an animation from a GIF, APNG or animated WebP with many frames no longer slows down as the image plays. Each frame is now drawn on top of the one before it, where every frame used to start over from the first. An animated image takes more of the cache's `maxBytes`, for the canvases kept between frames.

### `plus-darker` blends translucent colors more precisely

Translucent pixels drawn with `mix-blend-mode: plus-darker` or `background-blend-mode: plus-darker` can change by a few levels out of 255.

### Size the list of inline items from the box contents

Layout reserves room for the block’s text, marker and child boxes as it starts collecting inline items. Short table cells can keep their text for layout with less unused space.

### GIF images load faster

Pages with GIFs spend less time decoding images, especially animations with large areas of solid color. The `gif` and `weezl` crates are no longer dependencies.

### SVG markers, nested clips and `context-fill` draw as in Chrome

SVG files that use these features can now look different, both as images and inline:

- Markers on a closed path turn halfway between its last and its first segment, and both the first and the last vertex get theirs.
- A `clipPath` clipped by another one follows its own `clip-rule`.
- `context-fill` and `context-stroke` place gradients correctly in nested `use` elements, in markers and in a `symbol`.
- A `use` of a `symbol` applies its `x` and `y` before its `clip-path` and `filter`.
- An element drawn by `feImage` no longer takes `context-fill` from the filtered element.

### Documents render faster and take less memory

Selector matching, counters, custom properties, grid placement, SVG filters and references, gradients, shape filling, outlines, PNG palettes, PDF output, blurs and image decoding now take less time or memory in many documents.

### Measure text widths as lines break

Layout now measures each line as it breaks. Only lines with floats need to keep their widths for a later pass.

### Draw the same gradient in SVG and PDF as in an image

A PDF ignored the color space of a gradient such as `linear-gradient(in oklab, red, blue)`, and an SVG ignored it for a repeating gradient. Both now mix colors in that space.

In an ellipse such as `radial-gradient(50px 100px, red 25px, blue)`, a stop in pixels is now measured along the horizontal radius, as in an image and in Chrome.

An SVG now writes the stops of a gradient itself instead of 64 samples, and adds stops only where a color or transparency curves. The hard edges of a conic gradient sit where they belong.

`LinearGradient::resolve_geometry`, `RadialGradient::resolve_geometry` and `ResolvedGradientStop` are no longer in `takumi::prelude`. They described a gradient for the renderers and changed nothing in what you render. `LinearGradient::end_points` stays. `ConicGradient::resolve_center` and `ResolvedGradientItem::resolve` stay too, and take a `zoom` in place of the `SizingContext`.

`takumi_core::paint` has one `ResolvedGradient` for every output. `ConicGradientTile`, `ColorLut`, `SrgbStop`, `LinearGradientGeometry`, `RadialGradientGeometry` and `ResolvedGradientStop` are gone.

`image` is the `BackgroundImage` that holds the gradient, and `zoom` the number of device pixels per CSS px.

```diff
- let geometry = gradient.resolve_geometry(width, height, &sizing, current_color);
- let stops = SrgbStop::sampled(geometry.stops(), geometry.axis_length, gradient.interpolation);
+ let gradient = ResolvedGradient::new(&image, size, zoom, current_color);
+ let stops = gradient.map(|gradient| gradient.even_stops());
```

### Use the requested animation time in SVG exports

When you set `timeMs`, `renderSvg` embeds the frame an animated GIF, WebP or APNG shows at that time. It used to embed the first frame, or the whole file when the image was passed as bytes.

An image node of raw RGBA pixels, which SVG exports left out, is drawn.

### Warn when no font provides `monospace`

Takumi warns when a font stack you wrote reaches `monospace` and no font provides it. A direct `@takumi-rs/core` or `@takumi-rs/wasm` render checks this only with `loadFallbacks` or `loadFallbackFonts`. Rust callers read the missing families from `RenderNeeds::unresolved_families`. The default style of elements such as `<code>` and `<pre>` does not warn. It also stops warning about missing named families after the first available family. For example, `'Geist Mono', Courier, monospace` produces no warnings when Geist Mono is available. Assign the keyword to a fixed-width font to clear the warning. Registering a font again with `generic` now assigns it too.

```ts
// Before
const fonts = [{ data }];

// After
const fonts = [{ data, generic: "monospace" }];
```

### Describe a document once for every output

`RenderOptions` now lives in `takumi-core`, and PNG, SVG, PDF and the paint tree all take it. Build it once and pass a clone to each output. Calls to `takumi::render`, `render_svg` and `measure` with a builder compile as before.

### Migration

A PDF takes the document in `PdfOptions::document`. `MeasureOptions` is gone, and `measure` and `needs` take the document and an optional page.

```diff
- render(PdfOptions::builder().fonts(&fonts).node(node).page(PageOptions::A4).build())?;
- measure(MeasureOptions::builder().fonts(&fonts).node(node).page(PageOptions::A4).build())?;
+ let document = RenderOptions::new(&fonts, node);
+ render(PdfOptions::builder().document(document.clone()).page(PageOptions::A4).build())?;
+ measure(document, Some(PageOptions::A4))?;
```

A PDF with neither a page nor a viewport is now one page the size of its content, and `PdfError::MissingViewport` is gone.

In `takumi`, `viewport()`, `node()`, `fonts()`, `stylesheet()`, `images()` and `grapheme_images()` of `RenderOptions` still work but are deprecated. Read the field of the same name.

```diff
- let viewport = options.viewport();
+ let viewport = &options.viewport;
```

In `takumi-core`, pass `RenderOptions` to `paint_tree` instead of `PaintTreeOptions`.

### Reuse measurements after whitespace collapses

Table cells can now use the width and height of the text that layout prepared, even when collapsing spaces changed the string. Text that needs another line still wraps to the available width.

### Lossy WebP animations keep transparent pixels

Native WebP animations now preserve each frame's alpha channel when you set `quality`.

Native builds now read and write WebP with Takumi's own code instead of libwebp. A lossless file holds the same pixels as before. A lossy file at the same `quality` looks slightly different. The bytes of both change, so compare decoded pixels when you test across versions.

In Rust, `AnimatedWebpOptions::speed` still exists, but the encoder ignores it.

```rust
let mut options = AnimatedWebpOptions::default();
options.speed = Some(0);

// Before
// The encoder spent less time and wrote a larger file.

// After
// The file is the same at every speed.
```

### WebAssembly renderers keep a smaller cache by default

The default `cache.maxBytes` drops from 128 MiB to 32 MiB per WebAssembly renderer. This leaves more memory for drawing on workers with limited memory. If you reuse many large images or fonts, the renderer may have to load them again sooner. Native renderers still default to 128 MiB. Your own `cache.maxBytes` setting still takes precedence.

### JPEG files take about 30% less time than in 2.24.2

A photo takes 30% less time to render to JPEG at quality 75, with files 2% smaller. In Rust, an application built for size now keeps the encoders at full speed.

### A deeply nested `calc()` no longer overrides a valid width

If a `calc()` expression without variables nests more than 75 levels deep, Takumi ignores the declaration and lists it in `ignoredDeclarations`. For example, a preceding `width: 10px` now stays at 10px instead of reverting to `auto`.

### Draw a scene from one list of boxes

If you draw scenes with `takumi-core`, a document's boxes are now in one `Boxes` list. `BoxRef` borrows a box and finds its parent, children and descendants. Each `NodePaint` carries its box, position and transform, so you can visit paints in any order.

### Migration

`RenderContext` is now `BoxStyle`, and its fonts, images and clock are in `RenderResources`. `Boxes` replaces `RenderNode`, and `LayoutResults` replaces `LayoutView`.

```diff
- let context = RenderContext::builder().fonts(fonts).sizing(sizing).build();
- let scene = Scene::lay_out(RenderNode::from_node(&context, node), viewport, false)?;
+ let context = BoxStyle::root(RenderResources::builder().fonts(fonts).build(), sizing);
+ let scene = Scene::lay_out(Boxes::from_node(&context, node), viewport, false)?;
  let view = scene.view();

  view.for_each_paint(|paint| {
-   let Some(node) = view.root.node_at_path(&paint.path) else {
-     return;
-   };
-   let Ok(layout) = view.enter(paint) else {
+   let node = paint.resolve(view.boxes);
+   let Ok(layout) = paint.layout(view.results) else {
      return;
    };
-   let content = OwnContent::of_paint(view.root, node, paint);
+   let content = OwnContent::of_paint(view, node, paint);
    let style = content.font_style(&node.context);
-   let origin = node.context.box_paint_offset(layout);
+   let origin = paint.paint_offset;

    if let Some(Ok(text)) = content.lay_out_inline(&style, layout) {
-     text.paint(&style, origin, device);
+     text.paint(origin, device);
    }
  });
```

`GlyphDevice` receives a `TextFragment`, which borrows its glyphs, box and style. `draw_glyph_run` no longer takes the style.

```diff
- fn draw_glyph_run(&mut self, run: &PositionedInlineRun, style: &SizedFontStyle, fill: GlyphFill, frame: BoxFrame) {
-   let offset = run.glyph_offset(frame.layout);
-   let color = run.glyph_run.brush.color;
+ fn draw_glyph_run(&mut self, run: &TextFragment<'_>, fill: GlyphFill, frame: BoxFrame) {
+   let offset = frame.layout.content_box_offset();
+   let color = run.style.color;

-   for (glyph, bytes) in run.glyph_run.glyphs.iter().zip(&run.glyph_run.cluster_ranges) {
-     let outline = run.resolved_glyphs.get(&glyph.id);
+   for (glyph, bytes) in run.glyphs().zip(run.clusters()) {
+     let outline = run.resolved_glyph(glyph.id);
```

A streamed page lends its scene, so read the page's size first. `PagedLayout::into_results` returns the sizes too.

```diff
- let scene = stream.window(index)?;
  let size = stream.sizes().size(index);
+ let scene = stream.window(index)?;

- let sizes = layout.sizes().clone();
- let results = layout.into_results();
+ let (results, sizes) = layout.into_results();
```

| Before                              | After                                    |
| ----------------------------------- | ---------------------------------------- |
| `context.style.as_ref()`            | `&context.style`                         |
| `context.transform`                 | `paint.transform`                        |
| `context.fragment_index()`          | `paint.fragment_index`                   |
| `context.box_id()`                  | `paint.node_id`, or `id` of a `BoxRef`   |
| `resolve_image(url, &context)`      | `resolve_image(url, &context.resources)` |
| `results.box_children(id)`          | `results.children_of(node)`              |
| `results.hoisted_cb(parent, child)` | `results.hoisted_cb(child.id)`           |
| `table.node_at_path(&column.path)`  | `column.node`                            |
| `Scene::root`, `PageFragment::root` | `Scene::boxes`, `PageFragment::boxes`    |

`resolve_inline_box` and `VisualInlineBox` are gone. An image or other replaced box inside a line has a paint of its own.

### Very long dashed lines render faster

A dashed line that runs far outside the picture now draws only the dashes near it. Takumi used to outline every dash first, up to a million of them.

### Migration

In `takumi-core`, `Path::stroke` takes a third argument, the part of the path's space that is visible. Pass `None` to outline every dash.

```diff
- path.stroke(&stroke, resolution_scale)
+ path.stroke(&stroke, resolution_scale, None)
```

### Keep text and links on the right PDF page

A page break in a table could repeat text and its link on the next page. A floated `<input>` inside a block nested in an inline element could also lose its value at a page break. Both now appear once on the page where they belong.

An ellipsis now uses the line’s text style, even when the first inline box is hidden. In `takumi-paint`, a hyphen added at a line break has no `cluster` because it has no character in the run’s source text.

### Migration

In `takumi-core`, replace the deprecated SVG aliases with the types shared by SVG and CSS.

```diff
- use takumi_core::resources::image::{SvgLineCap, SvgLineJoin, SvgSpreadMethod};
+ use takumi_core::style::{LineCap, LineJoin};
+ use takumi_core::paint::SpreadMethod;
```

### Even dithering behind text

With `dithering: "ordered-bayer"`, the gradient behind an inline element now dithers on the same pixel grid as the rest of the picture, wherever the element sits. Without dithering, such a gradient can differ by one colour step at a few pixels.

### Share fonts across text boxes

Paragraphs and table cells that use the same font can reuse it across a render. Text with different spacing, language or font features still shapes separately.

### Generated images sit in the line like any other image

An image from `content: url()` lays out and paints as an `<img>` in the same place would.
`takumi-core` no longer has `ReplacedInlineBox`, `VisualInlineBox`, `InlineBoxKind`, `MeasuredInlineBox` or `PaintedInline::inline_boxes`.

Measuring a render no longer lists an absolutely positioned box among text a second time, with no size.

### Wide dashed lines with round caps render faster

A dashed line much wider than the picture no longer draws the detail of round caps that lie outside it.

### Read finished layouts directly

Painting an image and drawing a PDF page now read the same geometry that layout committed. Finishing a document no longer copies every box into a second output array.

### `needs` reports the font URLs a document names

When several URLs supplied the same font, `needs` could omit a newly loaded URL or keep reporting one you had removed. It now lists the loaded URL that each `@font-face` rule of the document uses, and leaves out other URLs that gave the same file. A document no longer keeps the file in memory after you forget its last URL and the renders using it finish.

```rust
// The document names original.ttf, and copy.ttf gave the same file.
let urls = needs(options).loaded_font_files;
// Before: ["copy.ttf", "original.ttf"]
// After: ["original.ttf"]
```

### Keep text and positioned boxes with the layout that placed them

When a container tries more than one width or page break, the selected layout now supplies its child positions, text and table geometry together. Repeated headers and fixed boxes reuse those results on later pages.

### Keep one layout candidate per box

When a box continues onto another page, its parent already holds the fragment it chose. Layout now keeps only the latest candidate for reuse. A box that resumes at a different break still lays out again.

### Long tables render in about half the time

A PDF of a table with 2,150 rows renders in 158 ms in WebAssembly, down from 298 ms, and its file is 11% smaller. In Node.js and Bun, where `takumi-pdf` now uses the native binding, it takes 67 ms. The same table with inline styles, drawn as an image, takes 110 ms instead of 214 ms.

### Resolve computed lengths with a zoom

A computed style holds only CSS px, percentages, and calculations of the two, so `Length::used_px(zoom, basis)` resolves one with the number of device pixels per CSS px. Functions that read computed values now take that `zoom` in place of a `SizingContext`. `ResolvedStyle` gives it as `zoom()`, next to `font_size()` and `current_color()`.

`used_px` reads computed lengths only. The lengths in the `style` of a `ResolvedStyle` are computed. A length you build or parse yourself is not, and a unit such as `em` would read as zero there. Call `Length::to_px` for those, which takes a `SizingContext` as before.

```rust
// From a box's computed style
let left = context.style.box_data.padding_left.used_px(context.zoom(), basis);

// From a length of your own, such as `Length::Em(2.0)`
let indent = length.to_px(&sizing, basis);
```

### Migration

| Before                                          | After                                       |
| ----------------------------------------------- | ------------------------------------------- |
| `context.sizing.font_size`                      | `context.font_size()`                       |
| `context.current_color`                         | `context.current_color()`                   |
| `style.local_transform(width, height, &sizing)` | `context.local_transform(width, height)`    |
| `source.size(&sizing)`                          | `source.size(zoom)`                         |
| `intrinsic.scale(&sizing)`                      | `intrinsic.scale(zoom)`                     |
| `conic.resolve_center(width, height, &sizing)`  | `conic.resolve_center(width, height, zoom)` |
| `anchor.resolve(&sizing, width, height)`        | `anchor.resolve(zoom, width, height)`       |
| `pair.to_px(&sizing, width, height)`            | `pair.used_px(zoom, width, height)`         |
| `align.resolve(&sizing, line_height)`           | `align.resolve(zoom, line_height)`          |

`Filter::reach` is gone. `Size::as_length` and `MaxSize::as_length` return `Option<&Length>`. `Filter::map_bounds`, `expand_filter_bounds`, `map_filter_bounds`, and `map_filter_bounds_in_layer` still take a `SizingContext`, but are deprecated for the functions with the same name and `_at`.

### Reuse the text that measured a table cell

When a table cell holds one unbroken line, layout can use the glyphs and font data from column measurement. This saves work on tables with many short cells.

### Use less temporary memory when measuring text

Takumi now reads the glyph runs it needs directly from shaped text. Short lines can be measured without allocating a list of runs and another list of their fonts.

### Look up positioned boxes by their document order

When a page may still receive content from a positioned box, Takumi now checks that box directly. It no longer scans each new layout node to find the one it was waiting for. Inline spans share their block's layout storage as before.

### Keep table columns aligned with the rows on each page

When a page break moves a row, Takumi uses the sections the table kept on that page to position its column backgrounds. The expected PDF and image output stays the same.

### Set image decode limits per renderer

Set `imageLimits` on a `Renderer`, `PdfRenderer`, or `Painter` to skip large images, shorten animations, or accept panoramas wider than 8,192 pixels. Single-frame GIFs follow the same limits as still PNGs and JPEGs. Rust callers can pass `ImageLimits` to `CacheOptions::builder().image_limits(...)`.

```ts
// Before
const renderer = new Renderer();

// After
const renderer = new Renderer({
  imageLimits: { maxDimension: 12000, maxPixels: 24_000_000, maxAnimationFrames: 30 },
});
```

### The background of `<body>` covers the whole picture

The background of `<html>` now covers the whole image. If `<html>` has no background, Takumi uses the background of `<body>` unless either element has CSS containment. It used to stop at the element's box, so a `<body>` with a margin, rounded corners, or little content left the rest of the image transparent.

In a paged PDF it covers the area inside the margins of every page. A gradient or an image takes its size and position from the box of `<html>` and repeats from there.

Node trees and JSX without `<html>` or `<body>` render as before.

If you draw a scene with `takumi-core` yourself, handle the new `ChunkPart::Canvas`, which paints this background. `BoxPainter::of_canvas` prepares it.

### An SVG image draws with the font its `@font-face` rule loaded

An SVG image whose own `<style>` loads a font kept the picture of an earlier render when the same URL gave another font file later. The picture now depends on the files that `@font-face` rules read.

### A shared cache finds entries by 128-bit keys

A shared cache now finds images, stylesheets, fonts and glyphs by a longer key that each process makes for itself. For images and Tailwind classes it also compares the content it holds with the content you passed. Your output stays the same.

`FontResource::id()` now differs from one process to the next, so do not store it. When an optional font passed as bytes fails to load, the warning gives its size instead of an internal key.

### Share line breaks across layout passes

Measuring and wrapping the same text now share one allocation for its break positions. Layout creates a shaper only when a line break requires new glyphs.

## takumi@2.24.2

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

## takumi@2.24.0

### The Rust crates need Rust 1.101

The minimum was 1.91. Run `rustup update stable` before you upgrade. If you cannot, stay on the Takumi version you use now. The npm packages and the prebuilt CLI binaries need no Rust.

### `<hr>`, `hidden`, `<dialog>`, and list `type` draw as in Chrome

HTML and JSX now follow Chrome in these places:

- `<hr>` draws a line. It took up space but drew nothing.
- An element with `hidden` and a `<dialog>` without `open` draw nothing, except `hidden="until-found"`, which draws as before. An open `<dialog>` is a framed box over the content.
- `type` on `<ol>`, `<ul>`, and `<li>` picks the marker, such as `<ol type="a">`.
- `<var>` is italic. In HTML, `<strike>`, `<tt>`, and `<nobr>` have their styles too.

An `<hr>` you styled with only `height` and `background` gains a 1px border on each side, as it has in Chrome. Add `border: 0` to remove it.

### A tree nested as deep as the limit renders natively

A document nested about 200 levels or deeper crashed the Node.js process, since each level of layout and paint takes about 10 KB of stack and the render threads had 2 MiB. They now have 8 MiB, enough for the 512 levels the nesting limit allows, and a deeper document fails with the limit's error.

Rust callers that render on their own threads can size them with `RENDER_STACK_SIZE`, which `takumi::prelude` exports:

```rust
use std::thread::Builder;
use takumi::{prelude::*, render};

let image = Builder::new()
  .stack_size(RENDER_STACK_SIZE)
  .spawn(move || {
    let options = RenderOptions::builder()
      .viewport(viewport)
      .fonts(&fonts)
      .node(node)
      .build();

    render(options)
  })?
  .join();
```

WebAssembly still runs out of stack at about 300 levels, since its frames run on the JavaScript engine's own stack, which a library cannot enlarge. It fails with an error rather than ending the process.

### Checkboxes, radio buttons, `<progress>`, and `<meter>` draw

These took up no space and drew nothing. They now draw as Chrome's light theme does, as vector shapes, from HTML and JSX. JSX `defaultChecked` checks the box.

- `checked`, `disabled`, and `accent-color` change a checkbox or radio button. `appearance: none` leaves your own CSS box.
- `<progress>` reads `value` and `max`, and draws an indeterminate bar at its start. `<meter>` also reads `min`, `low`, `high`, and `optimum`.
- `appearance`, `accent-color`, and the `appearance-none`, `appearance-auto`, and `accent-*` utilities are new.
- The content inside `<progress>` and `<meter>` is hidden, as in browsers that support them.
- A translucent stroke, such as a translucent `circle` list marker, keeps its alpha in PDF.

### `overflow: auto`, `word-wrap`, and `position: sticky` work

- `overflow: auto` and `scroll` clip like `hidden`. No scrollbar is drawn. They were ignored, so the content spilled out of the box.
- `word-wrap` is read as `overflow-wrap`, the property it was renamed to.
- `position: sticky` keeps the box where it lays out and holds the absolute boxes inside it. `top` and the other offsets do nothing.
- `min-width` and `min-height` accept `min-content`, `max-content`, `fit-content`, and `stretch`, as `width` and `height` do.
- In a table that names a height, a percentage-height box with `overflow: auto` or `scroll` takes its `min-height` while the rows are sized.
- A wrapped inline span with `background-clip: text` no longer paints the glyphs of one line with the background of the next.

The Tailwind classes `overflow-auto`, `overflow-scroll`, and `sticky` work too.

A box with a fixed height and `overflow: auto` now cuts off what does not fit. Set `overflow: visible` to keep it.

## takumi@2.23.0

### Colours keep their colour space until they are painted

A colour now keeps the space it was written in, its float values, and any `none` component. It becomes 8-bit sRGB when it is painted. `color-mix()` and relative colours now read their inputs unclipped:

- `color-mix()` and relative colours read an out-of-gamut colour such as `color(display-p3 0 1 0)` without clipping it first.
- A `none` component in `color-mix()` takes the other colour's value, and stays `none` when both colours lack it.
- `color(from …)` now parses, for example `color(from red display-p3 r g b)`.
- `color()` accepts `display-p3-linear`.
- Animating between colours interpolates in Oklab unless both are legacy `rgb()`, `hsl()` or `hwb()` colours, as in Chrome.
- Computed colours serialize as Chrome does, for example `oklch(0.7 0.15 none)` and `color(display-p3 0 1 0)`.

Some colours still become 8-bit earlier:

- Gradient stops become 8-bit before the gradient interpolates them.
- The alpha of a legacy comma `rgba()` rounds to 8 bits when it is parsed, as in Chrome.
- A translucent colour outside sRGB can paint 1 off from Chrome, for example 127 where Chrome paints 128.

### Migration

`ColorInput::Value` holds an `AbsoluteColor`, and `ColorInput::resolve`, `Animatable::interpolate` and `RenderContext::current_color` use `AbsoluteColor` in place of `Color`. Convert an 8-bit colour with `.into()`, and call `to_rgba8()` for the painted 8-bit colour.

```diff
- let fill = ColorInput::Value(Color([255, 0, 0, 255]));
- let painted: Color = fill.resolve(Color::black());
+ let fill = ColorInput::from(Color([255, 0, 0, 255]));
+ let painted: Color = fill.resolve(AbsoluteColor::BLACK).to_rgba8();
```

### 3D borders and outlines shade colours as Chrome does

`groove`, `ridge`, `inset` and `outset` borders and outlines now compute their light and dark edges from the colour's exact value, as Chrome does. Before, the colour was rounded to 8-bit sRGB first, so these cases painted different shades from Chrome:

- A colour outside sRGB, such as `color(display-p3 0.1 0.9 0.2)`, or one written in `lab()` or `oklch()`.
- A colour with fractional channels near the dark threshold, such as `rgb(32.4 32.4 32.4)`.
- A 1px `groove` or `ridge` outline around an inline element that wraps.

Translucent border sides also layer by their exact alpha.

### Migration

`BorderProperties::color` holds `AbsoluteColor` values in place of `Color`. Convert an 8-bit colour with `.into()`.

```diff
- color: Sides([Color([255, 0, 0, 255]); 4]).into(),
+ color: Sides([AbsoluteColor::from(Color([255, 0, 0, 255])); 4]).into(),
```

### `color-mix()` and relative colours can read `currentColor`, and system colours render

These declarations used to be dropped as invalid and now render as they do in Chrome:

- `color-mix()` and relative colours with `currentColor`, which resolve against the colour of the element that uses them. In `color` itself, `currentColor` is the parent's colour.
- System colours such as `Canvas`, `CanvasText`, `ButtonFace` and `LinkText`, with Chromium's light and dark values.

A relative colour whose origin is `light-dark()` now takes the origin in the element's used color scheme instead of the light one.

`color-mix()` percentages follow Chrome too. A number or a percentage below 0% or above 100% makes the declaration invalid, and percentages that sum to zero mix to transparent.

### Migration

`ColorInput` is no longer `Copy`, since `color-mix()` and relative colours keep their arguments, and neither are `Border`, `BoxShadow`, `TextShadow`, and `TextStroke`, which hold one. Clone a value you move twice.

```diff
- let fill = color;
+ let fill = color.clone();
  let stroke = color;
```

### Colour channels accept `calc()` and other math functions

Colour functions now take math functions in their channels and alpha. Before, any colour with one was invalid.

```css
.swatch {
  background: rgb(calc(255 / 3) 0 0);
  color: oklch(from var(--brand) calc(l * 0.9) c calc(h + 120));
  border-color: rgb(from red r g b / calc(alpha / 3));
}
```

A relative colour's channels can use the origin's channel keywords inside the function, such as `r`, `l` or `alpha`. An absolute colour computes its channels in double precision, and a relative colour in single precision. A relative colour that divides by a number can differ from Chrome in the last bit of a channel. A channel that computes to `NaN` becomes 0, and an infinite channel computes as in Chrome:

- In `rgb()`, positive infinity becomes 255 and negative infinity becomes 0.
- An infinite hue becomes `0deg`.
- The lightness of `lab()`, `lch()`, `oklab()` and `oklch()` clamps to its range.
- A channel of `color()`, the chroma of `lch()` and `oklch()`, and the `a` and `b` of `lab()` and `oklab()` stay infinite and serialize as `calc(infinity)`.

```css
/* rgb(255, 0, 0) */
color: rgb(calc(infinity) calc(-infinity) calc(NaN));
/* oklch(0.5 0.1 0) */
color: oklch(0.5 0.1 calc(infinity * 1deg));
/* color(srgb calc(infinity) 0 0) */
color: color(srgb calc(infinity) 0 0);
```

A `color-mix()` percentage now keeps double precision, so `calc(100% / 3)` mixes the same shares as Chrome.

## takumi@2.22.0

### `@media (prefers-color-scheme)` matches, and `takumi --color-scheme dark` renders the dark variant

`prefers-color-scheme` used to match nothing. It now matches `light` by default, and `dark` when the viewport asks for it, so a page that keeps its dark colors in a `prefers-color-scheme: dark` rule renders them.

```sh
takumi image email.html -o email-dark.png --width 600 --color-scheme dark
```

```rust
let viewport = Viewport::new((600, 400)).with_color_scheme(ColorScheme::Dark);
```

- `takumi image` and `takumi paint` take `--color-scheme light` or `dark`.
- In Rust, `Viewport::with_color_scheme` sets it, and `ColorScheme` is in the prelude. `Viewport` gains the `color_scheme` field, so a `Viewport { .. }` literal needs it. `Viewport::new` and its `with_*` methods need no change.
- A rule under `prefers-color-scheme: light` now applies by default, as in a browser.
- `light-dark()` still takes its first color.

### Migration

A `Viewport` struct literal names the new field, unless it copies the rest with `..`:

```diff
  let viewport = Viewport {
    size: (1200, 630).into(),
    font_size: 16.0,
    device_pixel_ratio: 1.0,
    media_target: MediaTarget::Screen,
    unit_reference: None,
+   color_scheme: ColorScheme::Light,
  };
```

## takumi@2.21.0

### See what a renderer's cache holds

`Renderer`, `PdfRenderer`, and `Painter` have `cacheStats()`, which reports the bytes the pool holds and how lookups of each kind went.

```ts
const { memory, images } = renderer.cacheStats();
console.log(memory.current, memory.high);
console.log(images.hits, images.misses, images.evictions);
```

`takumi-js` exports `cacheStats` for the renderer that `render` and the other functions share. It returns `undefined` until the first render creates that renderer. In Rust, `Cache::stats` does the same for a `Cache`.

### The paint tree lists the CSS a render dropped

A declaration or at-rule that takumi drops no longer vanishes without a trace. The paint tree lists each one once, with its property and value as written, why takumi dropped it, and where it was written. The image stays the same.

```ts
const tree = await paint(html, { width: 600, height: 200 });

console.log(tree.ignoredDeclarations);
// [{ property: "writing-mode", value: "vertical-rl", reason: "unknown-property", origin: "style-attribute" }]
```

- `reason` is `unknown-property`, `invalid-value`, or `unknown-at-rule`.
- `origin` is `style-attribute`, `style-sheet`, or `style-object`.
- `takumi paint` prints the list under `ignored`, and its JSON output holds it as `ignoredDeclarations`.
- `needs()` in `@takumi-rs/core`, `@takumi-rs/wasm`, and `takumi-pdf` returns the same list as `ignoredDeclarations`.
- In Rust, `RenderNeeds::ignored_declarations` and `PaintDocument::ignored_declarations` hold the same list, and `StyleSheet::ignored_declarations` holds what one style sheet dropped.

### One `Cache` holds what renders reuse, in one pool of bytes

`Cache` replaces `ResourceCache` in the Rust crates. Everything it keeps shares `max_bytes`, 128 MiB by default. Setting `images` or `glyphs` to `ImageCacheMode::None` keeps none of that kind.

```rust
let cache = CacheOptions::builder()
  .max_bytes(256 << 20)
  .images(ImageCacheMode::None)
  .build();

let options = RenderOptions::builder()
  .viewport(viewport)
  .node(node)
  .cache(cache.clone())
  .build();
```

`RenderOptions`, `SvgOptions`, `PdfOptions`, `MeasureOptions`, and `PaintTreeOptions` take it as `cache`. A render without one shares `Cache::shared()`. PDF renders now reuse decoded images, and SVG and paint renders cache `data:` images.

### Migration

`ResourceCache` and the `resource_cache` setter of `RenderOptions` and of the `takumi-pdf` options are removed. Pass the cache as `cache`.

```diff
- let cache = ResourceCache::new(256 << 20);
- let image = cache.get_or_decode(&bytes, ImageCacheMode::Auto)?;
- let sheet = cache.get_or_parse_stylesheet(sources);
+ let cache = CacheOptions::builder().max_bytes(256 << 20).build();
+ let image = cache.decode_image(&bytes, ImageCacheMode::Auto)?;
+ let sheet = cache.parse_stylesheet(sources);
```

### Renders warn about what they could not draw, and load fonts for missing characters

A render now warns when it goes without a character's glyph, a font family, an optional font, or an image under `images.throwOnError: false`. Each warning prints through `console.warn` as `takumi: <message>`, the same form as the warnings for unsupported CSS, every time a render raises it. To collect the warnings somewhere else, wrap `console.warn`.

```txt
takumi: No font draws "世界". Add a font that covers them to `fonts`, or return one from `loadFallbackFonts`.
```

- `prepare()` prints the warnings it finds, and a later render of the prepared source warns only about a font that fails when it loads again.
- A `render()` without `prepare()` checks glyphs and families only when it passes `loadFallbackFonts`.
- `loadFallbackFonts(characters)` runs once when characters have no font, and the fonts it returns load with the render.
- In Rust, `RenderNeeds` has `missing_characters` and `unresolved_families`, and is now `#[non_exhaustive]`.

### `takumi image` warns of the characters no font draws

`takumi image` used to draw an empty box for a character no loaded font draws, without a word. It now prints a warning that names each one.

```sh
$ takumi image hello.html -o hello.png
warning: no font draws 你 (U+4F60), 好 (U+597D), so each shows as an empty box. Pass a font that does with `--font`, or check the `font-family` of that text.
```

The rest of the command line says more when something is off:

- `--list-resources` lists a file that is not there as `missing`, where it said `blocked`. Scripts that read the status column see the new value.
- `--margin` and `--page` refuse a number without a unit, such as `--margin 5`.
- An error that `--font`, `--root`, or `takumi pdf` fixes now names that flag or command, such as "`takumi image` writes images, but the output ends in `.pdf`. Use `takumi pdf`."

```diff
  $ takumi image page.html --list-resources
- image	blocked	file:///site/gone.png	…
+ image	missing	file:///site/gone.png	…
```

In the `takumi` crate, `uncovered_characters` returns the characters no registered font draws for a render, each once.

```rust
let missing: Vec<char> = takumi::uncovered_characters(options)?;

if !missing.is_empty() {
  eprintln!("no font draws {missing:?}");
}
```

### `takumi pdf` takes a whole HTML file as a header or footer

A `--header` or `--footer` file that opens with a doctype or `<html>` now fills the band with its body's content, as Chromium does with a header template. Before, the file brought its body's margin into the band.

- A page and its header that both write `<img src="logo.png">` for different files now each draw their own image.
- `takumi pdf --pages 1,-` is refused with "`-` names no page. Write a page on at least one side of `-`."
- An empty `url()` in a style sheet loads nothing.
- `takumi image --dpr` with an `.svg` output is an error, since an SVG has no pixels to scale.

In Rust, `FromHtmlOptions::fragment` parses a source as a fragment even when it opens with a doctype or `<html>`, dropping its `html`, `head`, and `body` tags.

```rust
let options = FromHtmlOptions::builder().fragment(true).build();
// The node is the <p> alone
let node = parse_html("<!doctype html><html><body><p>hi</p></body></html>", options)?.node;
```

### `takumi` loads the `@import` rules of a `<style media>` element

The `takumi` command used to drop the `@import` rules of a `<style>` element with a `media` attribute. It now loads them and applies them under that media, as Chrome does.

```html
<style media="print">
  @import "print.css";
</style>
```

- `ParsedHtml::styles` lists each non-empty CSS `<style>` element in the HTML namespace that applies, so not one inside an inline `<svg>`, with its `text` and `media` apart. That is every untitled one, plus the titled ones in the preferred style sheet set.
- `StyleElement::css` returns the text inside the `@media` rule that `ParsedHtml::css` holds.

### `parse_html` reports the style sheets a document links

A host can now fetch the CSS a document links and resolve it as a browser does.

```rust
let parsed = parse_html(html, FromHtmlOptions::default())?;
// `fetch_css` is your own loader, which returns `Option<String>`
let css = parsed.css_with_links(|link| fetch_css(&link.href));
```

- `ParsedHtml::links` lists each `<link rel="stylesheet">` that would load, with its `href` and `media`. It leaves out a `disabled` link and one whose `type` is not CSS.
- `ParsedHtml::base_href` holds the `href` of the first `<base>` that has one.
- `ParsedHtml::css_with_links` returns, in document order, the CSS of each non-empty CSS `<style>` element and each fetched link, and wraps a link's `media` in an `@media` rule.
- Titled and alternate style sheets follow the preferred style sheet set, as in Chrome. Untitled sheets that are not alternate always apply. Of the titled ones, only the preferred set applies. The set is named by whichever comes first in the document, a `<meta http-equiv="default-style">` with a non-empty `content` or a titled sheet that is not alternate.

### Evict fonts one file at a time from the renderer's cache

Font files that renders load now share the renderer's `maxBytes` pool and leave it one file at a time, least recently used first. A family that keeps gaining files, such as one Google Fonts `text=` subset per title, now stays within `maxBytes`. A render keeps the fonts it uses until it finishes, and fonts from `registerFont` still stay. With `cache.fonts` set to `"none"`, each file goes as soon as the last render using it finishes.

```ts
const renderer = new Renderer({ cache: { fonts: "none" } });
```

`fontCacheMaxBytes` no longer bounds the fonts apart. A value of `0` still keeps none, as `"none"` does.

Among equally matching faces of one family, the one listed last now wins every time.

## takumi@2.20.0

### Load fonts from `@font-face` rules

With the `font-face` feature, on by default in `takumi`, `@font-face` rules add fonts to a render. `needs` reports the files the text uses in `RenderNeeds::font_files`. Pass each to `Fonts::load_font_file`, or to `Fonts::fail_font_file` to fall back to the next `src`.

## takumi@2.18.0

### Style inline `<svg>` elements with the page's stylesheet

An inline `<svg>` in HTML now inherits the style of the element it sits in, so `fill`, `stroke`, and font properties set on an ancestor reach its shapes and text. The page's stylesheet also matches the elements inside it, before the `<svg>`'s own `<style>` rules. Selectors that need an HTML ancestor of the `<svg>`, such as `.card path`, still do not match.

### Draw an outline that sets only `outline-style`

An element with `outline-style: solid` and no `outline-width` now draws a `medium` (3px) outline, as browsers do. It used to draw no outline unless another outline longhand, such as `outline-color`, was also set.

### Apply the dimension limit to each GIF frame

A GIF frame wider or taller than 8192 pixels now fails to decode, as a GIF whose canvas is that large already does.

## takumi@2.17.1

### Skip an SVG too large to rasterize instead of failing the render

An SVG image or background that would rasterize past the pixel budget, such as `background-size: cover` on an SVG with an extreme `viewBox`, is now left undrawn. The whole render used to fail with `InvalidPixmapSize`.

### Clip a repeated background to its box

A repeated `background-image` whose tiles do not divide the box evenly, such as 15px tiles in a 96px box, now stops at the box's edge. Its last row and column of tiles used to paint past it.

### Scale images up faster

A magnified image lerped every source row across the destination width again for each destination row that read it. Each source row is now lerped once and reused, so drawing a small image across a large box takes about 40% less time. The output is unchanged.

### Blur what lies past the canvas edge

Since 2.15.0, an element with a pixel-moving filter such as `blur()` that reached past the canvas's top or left edge lost that part before filtering, so its blur faded toward the edge. The filter layer now takes in what the filter reads past the canvas, as Chrome's compositor does.

## takumi@2.17.0

### Release fonts a renderer no longer needs

`unregisterFont({ name })` removes a family with all its `unicodeRange` subsets, and `clearFonts()` goes back to the bundled fallback font. A later render that lists a released font registers it again. In Rust, use `Fonts::unregister_family`.

## takumi@2.16.0

### Register font subsets with `unicodeRange`

A font now takes `unicodeRange`, the codepoint ranges its `@font-face` declares. It serves only those codepoints, as in Chrome, so each subset of a family registers under the same `name`:

```ts
const fonts = [
  { name: "Inter", data: latin, unicodeRange: [[0x0000, 0x00ff]] },
  { name: "Inter", data: cyrillic, unicodeRange: [[0x0400, 0x045f]] },
];
```

`googleFonts` returns its subsets this way. `subsetOf` and `subsetRank` are deprecated: `subsetOf` now only sets the family name, and `subsetRank` does nothing. In Rust, use `FontResource::unicode_range`.

### Turn off contextual alternates under letter spacing

Non-zero `letter-spacing` now also turns off contextual alternates (`calt`), as Chrome does. `font-variant-ligatures` can no longer turn ligatures back on while letters are spaced. `font-feature-settings` still overrides both.

### Upgrade taffy to 0.15

Layout runs on taffy 0.15, whose grid and flexbox passes are faster. The root box now sits at its own margins, as Chrome places it, instead of at the top left corner.

### Measure text ink once per text node

A text node with its own `display`, such as `flex`, no longer shapes and breaks its text a second time to measure ink bounds while the scene is built. Dashboards with many styled text labels render about 30% faster.

### Move inline elements by `position: relative`

An inline element with `position: relative` now moves by its `top`, `left`, `bottom` and `right`, along with its background, border, text decorations and inline-block children, as in Chrome. Tailwind's Preflight relies on this to raise `<sup>` and lower `<sub>`.

### Read Preflight from every Tailwind entry point

`@import "tailwindcss"` now turns Preflight on when it carries modifiers such as `source(none)` or `important`. `@import "tailwindcss/preflight.css"` turns it on too, while `tailwindcss/theme.css` and `tailwindcss/utilities.css` leave it off, as in Tailwind's setup without Preflight.

### Keep images at their natural size in grids and between insets

An image or SVG in a grid cell no longer stretches to the cell under the default alignment, and an absolutely positioned one no longer stretches between its insets. Both keep their natural size, as Chrome draws them.

### Lay out text with parley 0.12

Text layout moves to parley 0.12. Letter spacing turns off ligatures as browsers do, and text beside floats, cloned box decorations, list markers, and `text-fit` lines sit closer to where Chrome puts them. A family's coverage subsets now load together, which lets later releases drop the per-subset family names.

### Stop leaking a direction mark into PDF text

Paragraphs set their direction directly instead of starting with an invisible U+200E or U+200F mark, so text extracted from a PDF no longer contains it. A right-to-left paragraph that starts with an inline box before any text still gets the mark.

### Keep the line strut when no font family matches

A line that holds only an image or another inline box keeps the default font's strut when its `font-family` matches no registered font, as Chrome does. Such lines used to come out a few pixels short.

### Support `font-optical-sizing`

Variable fonts with an `opsz` axis now set it to the font size, as Chrome does, so fonts like Inter draw their display cut at large sizes. `font-optical-sizing: none` or an `opsz` value in `font-variation-settings` turns this off.

### Keep the static position of absolute boxes whose containing block is further up

An absolutely positioned box without insets now starts where it would have sat in its parent's flow, padding included, even when its containing block is an ancestor further up. It used to start at that ancestor's content edge. Chrome places it the same way.

### Synthesize small caps for fonts without them

`font-variant-caps` now synthesizes small capitals when the font lacks the caps feature, as Chrome does. Lowercase letters render as capitals at 70% size, so `small-caps` works with fonts like Geist. `font-synthesis: none` or the new `font-synthesis-small-caps: none` turns this off.

### Check small-caps support in each run's own font and script

`font-variant-caps` now checks the font that draws each run, and that font's caps features for the run's script, as Chrome does. A fallback font keeps the small capitals it ships, and a font that lists them only for some scripts synthesizes them for the rest.

## takumi@2.15.2

### Keep no fragment items for hidden subtrees

Laying out a `display: none` box no longer keeps fragment items for the boxes under it, which paint never reads. A hidden 48-card panel costs 0.3 ms instead of 2.1 ms per render.

### Shape repeated text once per render

Text that several boxes repeat with the same style is shaped once per render again. A box that reused another's measurement used to drop the shared shape after drawing, so every later box shaped it anew.

### Parse repeated inline styles once

`from_html` parses each distinct `style` attribute once per document and reuses it for every element that repeats it. A dashboard of 48 cards with shared styles builds in half the time.

### Scale images faster

Bilinear image scaling mixes eight pixels at a time in vector lanes, with the same pixels as before. Real templates render about 5% faster.

### Composite pixels faster

Blending, masking and PNG scanline work run in 16-bit vector lanes, with the same pixels as before. Real templates render about 3% faster.

### Read repeated style values once

Reading a node tree parses each distinct style value once per property and reuses it wherever the tree repeats it. A 48-card dashboard reads its styles in 0.16 ms instead of 0.26 ms.

### Redraw rounded boxes faster

A rounded background drawn at the same place and size as in an earlier render reuses its rasterized mask from the glyph cache. A mask may take at most `glyph_cache::max_entry_bytes`, a 32nd of the budget. `PathCommand::digest` hashes a path for such keys.

### Rasterize inline SVG images once

An `<img>` whose `src` is SVG markup now goes through the render's image cache, as `data:` URIs already do. Repeated renders reuse its parsed tree and rasters instead of redrawing them. Real templates render about 3% faster.

### Parse inline styles faster

A CSS value that fails one way of parsing no longer builds an error message before trying the next. Building nodes from HTML with inline styles takes about 40% less time.

### Encode lossless WebP faster

Lossless WebP encodes about 40% faster, for files about 11% larger. The pixels are the same.

## takumi@2.15.1

### Lay out text faster

The glyph cache and per-render font metrics hash their keys with a faster hasher. Text-heavy layouts take about 6% less time.

### Lay out paragraphs with inline elements faster

A paragraph holding spans no longer lays its text out a second time to find its baseline. Large documents lay out about 8% faster.

### Lay out inline spans faster

An inline span works out its strut from its line height alone, without building its whole text style. Large documents with many spans lay out about 5% faster.

### Lay out Latin text faster

Text below U+02C7, such as Latin, no longer scans the CJK tables to decide whether underlines skip its ink. Large documents lay out about 3% faster.

### Look up glyphs faster

Each glyph's cache key now hashes 12 bytes instead of copying a 600-byte hasher. Large documents lay out about 2% faster.

### Expand each font stack once per render

A `font-family` stack is matched against registered font subsets once per render, not on every text style. Large documents lay out about 4% faster.

### Write SVG output faster

SVG output and the paint tree's glyph outlines write numbers below 1,000 without float formatting, with the same bytes. A text-heavy SVG renders about twice as fast.

### Read each glyph's ink box once

A glyph's ink box is worked out when the glyph is resolved, not on every use. Large documents lay out about 7% faster.

`ResolvedOutlineGlyph::Plain` and `ResolvedOutlineGlyph::Color` gain an `ink` field, which `outline_ink` computes from their paths.

## takumi@2.15.0

### Blend `color-dodge` and `color-burn` the same on every platform

### Apply filters as Chrome does

- `blur()`, `backdrop-filter` and `text-shadow` blur with Chrome's Gaussian, at full resolution up to a 135px standard deviation.
- `drop-shadow()` reads its blur as the standard deviation, as CSS defines it. Image output used to halve it.
- A colored `drop-shadow()` fades out instead of painting an opaque halo.
- `drop-shadow()` rounds a fractional offset down, so `10.5px` lands where Chrome puts it.
- `grayscale()` and `sepia()` above 100% act as 100%.
- SVG keeps a fractional `hue-rotate()` angle.

### Paint backgrounds as Chrome does

- `background-repeat: space` puts the first and last tiles on the edges. `round` rounds to the nearest tile count.
- Shorter `background-size`, `-position`, `-repeat` and `-blend-mode` lists cycle over the layers.
- `background-blend-mode` in image output blends only with the box's own layers, not with what is behind it.
- Gradient hard stops land on Chrome's pixels.
- A repeating gradient with all stops at one position paints its last color.
- A tile smaller than 1/64px paints nothing.
- SVG places tiles at exact positions. PDF no longer repeats a layer along an axis that does not repeat.
- A stray token, as in `background-repeat: repeat bogus`, makes the declaration invalid.

### Draw text decorations as Chrome does

- Underlines, overlines and line-throughs sit and size as Chrome draws them, on whole pixels.
- `text-underline-position`, `text-underline-offset` and `text-decoration-thickness: from-font` follow Chrome.
- `text-decoration: overline 12px red` keeps its thickness.
- A decoration reaches the text of every in-flow box inside its element, and nested decorations all draw.
- An underline uses the baseline and font of the element that sets it.
- `text-decoration-skip-ink` also cuts overlines and wavy lines. It no longer cuts around CJK, Hangul, emoji, `/`, `\` or `_`.
- Text under `opacity`, `filter` or a blend mode keeps decorations that reach past its box.
- PDF applies a span's `opacity` to its decorations.

### Measure content widths as Chrome does

- A box sized to its content rounds its text width up to 1/64px, as Chrome's `LayoutUnit` does, not to a whole pixel.
- A shrink-to-fit box whose text wraps, such as a flex item, takes the width it wraps at.
- `width`, `height` and `flex-basis` ignore `fit-content(<length-percentage>)`, which Chrome allows only in grid tracks.

### Support `background-blend-mode` in SVG output

Each background layer blends with the layers and color beneath it, and nothing behind the box takes part.

### Skip text in `:first-child` and sibling selectors

`:first-child`, `:last-child`, `:nth-child()`, `+` and `~` skip text nodes, as browsers do. `td:first-child` now matches in indented HTML.

### Draw outlines as Chrome does

- An inline element's outline draws `double`, `groove`, `ridge`, `inset` and `outset`.
- An inline outline wraps the element's border box on each line, nested elements included. `plain <b>bold</b> text` now gets one.
- A wrapped inline outline follows Chrome's shape, rounds by `border-radius`, and shades 3D styles per edge.
- A one-line inline outline paints like a box outline.
- Inline outlines are no longer 1px narrower than Chrome's.
- Dashed and dotted outlines start each edge on a dash, and translucent ones no longer darken at the corners.
- A box without `border-radius` keeps square outline corners.
- PDF draws an inline outline as one contour across lines, at the element's opacity.

### Rotate by quarter turns exactly

`rotate: 90deg`, `180deg` and `270deg` build an exact matrix, as Chrome does. A card with an upside-down image renders 36% faster. A few edge pixels change by one level.

### Paint borders on inline spans

A `display: inline` span paints its `border` on each line. A wrapped span leaves out the side at each break, as browsers do.

### Decode `data:` images once per renderer

A template that inlines its logo or background as a `data:` URI decodes it once, not on every render. Real cards with inlined images render up to 92% faster.

Rust callers pass their `ResourceCache` to `RenderOptions::builder().resource_cache(...)`. `ResourceCache` now implements `Clone`, and clones share one store.

### Start a stacking context for any transform and `position: fixed`

Any transform property, even `translate: 0 0`, and `position: fixed` start a stacking context, as in Chrome. The box paints above later in-flow boxes and keeps its `z-index: -1` children above its background.

### Skip unknown at-rules in `StyleSheet::parse`

An at-rule takumi does not implement, such as `@font-face` or `@page`, is dropped instead of failing the whole sheet.

### Apply `backdrop-filter` as Chrome does

- The filtered backdrop draws over the original, so `opacity()` no longer punches a hole.
- With both `clip-path` and `mask-image`, the backdrop shows only where both let it through.
- A blurred backdrop reads only what is inside the element, so content just outside no longer bleeds in.

### Escape text inside JSX `<svg>` elements

`fromJsx` escapes text inside `<svg>`, so it cannot inject markup. It throws on invalid XML names and on `style` values that would end their own declaration, such as `fill: "red;stroke:blue"`.

### Paint SVG and PDF output like the image output

- A block's background no longer paints twice, so a negative `z-index` child behind it shows.
- Spans with their own `font-size` inside a `font-size: 0` block paint.
- PDF paints text that overflows a zero-sized box, and content that overflows a `height: 0` inline-block.
- SVG path data no longer turns a second moveto into a stray line.

### Paint in CSS paint order, as Chrome does

- Positioned boxes and `z-index: auto` stacking contexts paint above later in-flow siblings. A `position: relative` box nudged over the next block stays visible.
- Floats paint above in-flow block backgrounds, and before the text they sit in.
- Text paints above every block background in its stacking context, so overflowing text stays visible.
- A box with `overflow: hidden` paints its text above later siblings' backgrounds.
- A positioned box whose containing block is outside a clip escapes the clip.
- A filtered box inside an `overflow: hidden` parent stays inside the parent.
- PDF applies a scaled or rotated clipping box's transform once, not twice.

### Get what to draw from JSX, HTML, or a node tree

`paint()` lays out the input and returns a `PaintTree` instead of pixels. `nodes` lists each box, text run and image with its CSS resolved. `steps` lists what to draw, in paint order.

### Write smaller JPEG files

JPEG output uses optimized Huffman tables. Text and UI images come out about 29% smaller at the same quality, and photos about 4% smaller.

### Show `background-clip: text` through the text Chrome shows it through

- The background shows through the text of child blocks, inline-blocks, floats and positioned children, not just the box's own text.
- Nested `background-clip: text` spans each show their background, outer span first.
- The background shows through underlines, overlines and line-throughs too.
- It shows through text at `opacity: 0` or `scale(0)`, and skips the floats and positioned boxes Chrome skips.
- `text-shadow` paints on top of the clipped background, and a child's own background covers it.
- A clipped background renders about 30% faster and peaks 35% lower in memory.

### Register WOFF2 fonts faster

Registering a WOFF2 font takes about 25% less time, so a cold start with a large CJK font is ready sooner.

### Write smaller lossy WebP

Lossy WebP files are about a quarter smaller at the same quality, with libwebp's method 2. It encodes about a quarter slower, then 13% faster again on two threads.

### Build `takumi` with fewer Cargo features

- `ImageSource::Animated` needs `gif`, `png`, or `webp`. A GIF still reports its size without its decoder.
- `png` is on by default through `image-decoding`. Without it, PNG sources report their size but cannot draw, PNG bitmap glyphs are skipped, and `ImageBuffer::encode_png` is gone.
- `svg-sizing` reads an SVG's `width`, `height`, and `viewBox` without the renderer. `svg` includes it.
- The raster backend builds without `svg`. Only SVG sources need it.

### Fit text with `text-fit` as Chrome does

- Fixed `letter-spacing`, `word-spacing` and `line-height` keep their size when a line scales.
- Text strokes, shadows and decorations scale with the line.
- A line within 2px of its box stays unscaled, and so does one that spacing already fills.
- `grow` limits under 100% and `shrink` limits over 100% stop scaling.
- Indented, centered, right-aligned and right-to-left lines land where Chrome puts them, on the same baseline.
- Span offsets and backgrounds no longer scale twice.
- With `text-overflow: ellipsis`, a line that fits once scaled gets no ellipsis.

### Share computed styles between boxes

Boxes share the parts of their computed style they leave unchanged, as Chrome's do. An 11,000-row table takes about a quarter less memory.

`ComputedStyle` fields now sit in groups named after Blink's, each behind an `Rc`. `RenderContext::style` is an `Rc<ComputedStyle>`, and `RenderContextBuilder::style` still takes a `Box<ComputedStyle>`.

```rust
let width = style.box_data.width;
let color = style.inherited_data.color;

Rc::make_mut(&mut style.box_data).width = Size::default();
```

### Snap boxes to pixels as Chrome does

- Layout keeps exact positions and sizes. Backgrounds, borders, shadows, outlines, images and clips snap to whole pixels as they paint. `measure` reports the exact sizes.
- A line keeps its exact height: `line-height: 1.2` at 32px is 38.39px, not 39px.
- Background and mask tiles land on Chrome's pixels, including `round`, `space`, `cover` and `contain`.
- A tile outside the box, or under an opaque border, no longer paints.
- An image drawn through a rounded or clipped shape no longer shifts half a pixel and blurs.
- A solid edge between pixels, such as a decoration line, covers its edge pixels in proportion.
- A root with `display: flex`, `grid` or `flow-root` and no width fills the viewport.
- An ellipsis follows the last word, not the trailing space.
- In PDF, a repeating layer behind `background-clip: text` repeats across the whole text.
- A `background-clip: text` background no longer shows past its box through a text stroke, and no longer scales with `text-fit`.

### Encode GIF and decode WebP animations faster

- Native builds pick GIF palettes in parallel. A 24-frame 1200x630 GIF encodes 2.5x faster, byte for byte the same.
- Native builds decode animated WebP with libwebp, about 2.5x faster. The Node.js binary is 180KB smaller.

### Mix absolute units in `calc()`

`calc()` now adds `cm`, `mm`, `in`, `pt`, `pc` and `q` together, so mixing them no longer fails to parse.

### Draw glyph outlines through `draw_outline`

`base::resources::glyph::draw_outline` replaces `ErasedPen`. It draws a skrifa `OutlineGlyph` through `&mut dyn OutlinePen`.

### Read node trees faster

Each node's keys are read once. A key that belongs to another node type and comes before `type` is now parsed, so a malformed one is an error.

### Paint visible children of `visibility: hidden` elements

A `visibility: hidden` element hides only itself, so children with `visibility: visible` paint. `opacity: 0` and `display: none` still hide the whole subtree.

### Place absolutely positioned boxes as Chrome does

- An `auto`-width absolute box wraps to the space its insets and margins leave, so `left: 50%` text stays inside the edge.
- An absolute box inside a paragraph starts where it sits in the line, and the text around it stays on one line.
- An absolute box inside a `position: relative` span takes its offsets from the span and no longer breaks the word around it.

### Collapse white space as Chrome does

- `&nbsp;`, U+3000 and other non-CSS spaces keep their width.
- Spaces at the start and end of a paragraph drop out, as in `<span>Label </span>` inside a flex row.
- A float at the start of a line no longer keeps the space after it.
- `<br>` always starts a new line.
- Under `pre-wrap`, `"A \nB"` renders as two lines.
- A mixed-direction line hangs its trailing space past the edge.

### Refuse node trees nested deeper than 512 levels

A deeper tree now fails with `nodes nest deeper than 512 levels`, Blink's parser limit, instead of crashing the process. `takumi_html::DEFAULT_MAX_DEPTH` is now `takumi_core::layout::node::MAXIMUM_DOM_TREE_DEPTH`. `takumi::DEFAULT_MAX_DEPTH` keeps its name.

### Lay out inline boxes as Chrome does

- A span's background, border and outline cover its font's ascent and descent, not the whole `line-height`.
- A span's background and outline stop at the last glyph before a line break.
- A span's side margins push the text beside it apart. Negative margins overlap it.
- Each line is at least the block's own `line-height`. Under `line-height: normal`, a fallback font such as emoji grows the line.
- A span with a larger font makes its line as tall as Chrome does.
- `vertical-align` on a span moves its text, background and children, and grows the line to fit.
- Text in a `sub` or `super` span no longer kerns against the text around it.
- A span's `background-image` paints as one strip across its lines, so gradient text inside a heading shows.
- `box-decoration-break: clone` repeats a span's border, padding and corners on every line.
- A `direction: rtl` span puts its start padding, border and margin on the right.

### Drop WOFF1 from the wasm packages

`@takumi-rs/wasm` and `takumi-pdf` load TTF, OTF, and WOFF2, but not WOFF1. `@takumi-rs/core` keeps WOFF1.

### Clip as Chrome does

- An element with more than one of `clip-path`, `mask-image` and a clipping `overflow` applies all of them.
- A `path()` clip that fails to parse no longer hides the element.
- A rounded image clips to the curve of its content box.
- In `circle()`, a percentage radius and `closest-side` or `farthest-side` resolve as CSS defines them.
- SVG resolves a percentage vertical radius in `inset(... round ...)` against the box height.

### Paint `box-shadow` as Chrome does

- The first shadow in the list sits on top in every output.
- A spread shadow follows Chrome's corner radius, so square corners stay square.
- Shadows of scaled or rotated boxes blur by the transformed radius.
- Image output keeps fractional offsets.
- SVG no longer paints an outer shadow under a translucent box.
- PDF shadows no longer leave a hairline, fill a box they moved off, or stack their alpha when blurred.

### Lay text out once

Painting, page breaking and PDF output reuse the lines layout made instead of shaping text again. A 1,500-page document renders in about a sixth less memory and a tenth less time.

`FragmentItems`, `OwnContent::fragment_items` and `RenderContext::release_shaped_text` are new.

### Paint text shadows as Chrome does

- A `text-shadow` on a `<span>` paints.
- Shadows cover text decorations too, and the first listed shadow sits on top.
- Color emoji cast a shadow in their own shape.
- Each run paints underline, text, then line-through, as CSS orders them.
- Wavy, dotted and dashed underlines keep their shadows.
- PDF blurs text shadows, colors emoji shadows, and no longer repeats shadowed words when text is copied.

### Lay out tables as Chrome does

- An `auto`-width table shrinks to fit its content.
- Columns share the width through the CSS table algorithm. Percentage, `min-width` and `max-width` cell widths size their columns.
- `width: min-content`, `max-content`, `fit-content` and `stretch` size a table from its columns.
- `thead`, `tbody` and `tfoot` default to `vertical-align: middle`, as in Chrome.
- `vertical-align: baseline` cells line up on the row's deepest baseline.
- A non-cell inside a row gets wrapped in an anonymous cell.
- Tables with more than 10,000 rows lay out every row. Rows past the 10,000th used to pile up.

### Draw double, dotted, dashed, and wavy text decorations

`text-decoration-style` accepts `double`, `dotted`, `dashed`, and `wavy`, drawn as Blink draws them. Tailwind gains `decoration-solid`, `decoration-double`, `decoration-dotted`, `decoration-dashed`, and `decoration-wavy`.

### Render faster

Real cards render up to:

- 69% faster with downscaled photos, and 3 times faster with photos cropped by `object-fit: cover`.
- 65% faster with translucent overlays.
- 50% faster with nested clips or large blurred backgrounds.
- 30% faster when text-heavy.
- 14-32% faster with big blurred backgrounds, which blur on several threads in native builds.
- 11% faster when the card ends translucent.

Also:

- Text is shaped and measured once per node.
- Rotated and scaled glyphs come from the glyph cache. Their edges may move by up to 1/8px, as they now snap the way Chrome's do.
- Shapes and glyphs outside the image are skipped.
- A stylesheet is indexed once when parsed, so passing a whole site's CSS no longer slows every render.

### Cascade custom properties as browsers do

- `--gap: 8px !important` marks the declaration important instead of substituting `8px !important`.
- An `@property` rule with a typed `syntax` and no `initial-value` is ignored. `syntax` no longer keeps its quotes.
- An author's own `--tw-` property inherits like any other.
- A `--tw-*` property registered with `@property` keeps its initial value, so Tailwind's compiled gradients paint.

### Read painted values from a node tree

- With takumi-core's `paint-tree` feature, `takumi_core::paint_tree::paint_tree` returns decorations, image placement and shaped text in paint order, in device pixels.
- `SceneRequest::build` replaces `build_stacking_contexts`. Set `paint_bounds: false` to skip paint bounds and the text shaping they need.
- `Fonts::face_family` names a shaped run's registered family.

### Apply `text-overflow` only to a box that clips

`text-overflow: ellipsis` needs `overflow` other than `visible`, as in Chrome. Add `overflow: hidden` where you relied on an ellipsis without it. `line-clamp` still adds its own.

### ⚠️ Reach custom properties through one type on `ComputedStyle`

`custom_properties` and `registered_custom_properties` are now one `custom_properties: CustomProperties` field. Read a value with `style.custom_properties.get(name)`, which returns `Option<&str>`. `..Default::default()` still works.

### Render in less memory

- An 11,000-row table renders in about 110MB less memory, since the layout tree is freed once layout finishes.
- Anonymous boxes share one layout style, and scenes give back unused list room, so large tables use less memory.
- A clip that covers the whole image, such as `overflow: hidden` on the root, no longer keeps a second mask.
- A full-width `blur-3xl` on a 1200×630 image peaks 38% lower.

### End clamped text with an ellipsis

`line-clamp` and `-webkit-line-clamp` end the last line with `…`, as Chrome does, so Tailwind's `line-clamp-*` looks as it does in a browser. `line-clamp: 2 none` cuts without one.

### Encode PNG faster and smaller

- A PNG of at most 256 colors, as most text cards are, is stored with a palette. Real cards come out about 37% smaller, with the same pixels.
- Large PNGs deflate in up to eight segments at once. A 1200×630 card encodes about 2.5 times as fast, and a 1200×630 photo in 6ms instead of 18ms.
- Every machine writes the same bytes.
- APNG uses the same path. A 24-frame 1200x630 animation encodes 5x faster and comes out slightly smaller.
- A shorter match search and a truer settings sample cut encoding time by 10% and 4% across real templates. Files stay within 0.2% of their size.

### Paint borders as Chrome does

- Sides of different colors or styles meet on the corner diagonal, with Chrome's miters and no seams.
- Rounded borders with mixed sides clip each side and cut corners as Chrome does.
- Dashes start at the corners.
- `dotted` up to 3px wide draws square dots that end on a whole dot. Wider ones draw round dots.
- `inset`, `outset`, `groove` and `ridge` shade like Chrome and stay visible on very dark colors.
- A `double` side under 3px and a 1px `groove` or `ridge` paint solid.
- `corner-shape` values such as `bevel`, `scoop` and `notch` keep the border's thickness around the corner.
- A collapsed table border stays square, even with `border-radius`.
- `background-clip: border-area` follows dashed, dotted and double borders.
- PDF draws dashed and dotted sides next to sides of other styles.

### Shrink the wasm packages

`@takumi-rs/wasm` is about 18 KB smaller gzipped, and `takumi-pdf` about 7 KB.

## takumi@2.14.0

### Clip overflow at the padding box

`overflow: hidden`, `overflow: clip` and `contain: paint` now clip at the padding edge, as CSS specifies. Content that spilled into a padded box's padding used to be cut at the content edge.

### Size boxes from their content or available space

`width` and `height` now accept `min-content`, `max-content`, `fit-content`, `fit-content(<length-percentage>)`, and `stretch`.

```css
.card {
  width: fit-content(20rem);
}
```

This fits the card to its content with a preferred limit of `20rem`. Its min-content size remains the lower bound.

`flex-basis` accepts the same values, plus `content` to size a flex item from its content regardless of its main size property.

Tailwind utilities map to the new values:

| Value         | Utilities                    |
| ------------- | ---------------------------- |
| `min-content` | `w-min`, `h-min`, `size-min` |
| `max-content` | `w-max`, `h-max`, `size-max` |
| `fit-content` | `w-fit`, `h-fit`, `size-fit` |
| `content`     | `basis-content`              |

`min-width`, `max-width`, `min-height`, and `max-height` do not accept the new keywords. Their existing length and percentage values still work.

### Text wraps at the width layout measured

A box with a fractional width wrapped its text against the pixel-snapped content box at paint, so a nearly full line pushed its last word onto a line the layout never reserved and it overlapped the block below.

### Upgrade taffy to 0.14

Layout picks up taffy's flexbox, grid and block fixes from 0.12 through 0.14.

### Paint text that overflows a zero-size box

Text inside a zero-size box now renders in SVG output like it does in raster output.

### Add balanced flex wrapping, flow-root, self-alignment, and containment

Spread flex items across balanced lines and set a minimum line count:

```css
.cards {
  display: flex;
  flex-wrap: balance;
  flex-line-count: 2;
}
```

`balance` also combines with `wrap` or `wrap-reverse`, in either order. It cannot combine with `nowrap`.

- `display: flow-root` makes the box a block formatting context root.
- `align-items`, `align-self`, `justify-items`, and `justify-self` accept `self-start` and `self-end` to align to the item's own start or end. `justify-content` and `align-content` reject them.
- `contain` accepts `none`, `content`, or a space-separated combination of `layout`, `style`, and `paint`, without duplicates. `content` means `layout style paint`.

`contain: paint` clips descendants to the padding box. Either `layout` or `paint` creates a stacking context and a containing block for absolute and fixed descendants.

Size containment is not implemented, so `size`, `inline-size`, and `strict` cause a parse error. `style` parses but has nothing to scope: Takumi has no author-facing counters, and list-item ordinals do not restart at the boundary.

Containment is a correctness feature here, not a performance hint. Takumi renders once, so there is no relayout to skip. Paint containment adds a stacking context and a clip layer per box.

### Take an anonymous box's border width down to its used value

An anonymous box skipped the used-value pass, so it reported the initial `medium` border width even though it has no border style to render it with.

### Place a measured inline box against its parent's content box

An inline box's transform omitted the parent's border and padding, so it was reported at the border-box origin while every other measured node carries an absolute transform.

### Align flex items to the first line of a wrapped item

A flex item that wraps onto several lines now offers the baseline of its first line to `align-items: baseline`, instead of its bottom edge.

### Reject repeated alignment overflow prefixes

Reject repeated `safe` and `unsafe` prefixes in CSS alignment values.

### Decode character references in `fromHtml` image sources

An `img` whose `src` holds `&amp;` now yields the decoded URL, matching `attributes.src`.

### Size a replaced element the way its source states it

An `<svg>` carrying only a `viewBox` states a ratio and no size, and as an inline box it took a size the ratio never stated. `box-sizing: border-box` counted an image's padding and border twice, so the picture came out taller than its box. A source stating neither a size nor a ratio had one synthesised from the default object size, so `width` alone moved `height` with it.

### Keep balanced lines aligned within the container

`text-wrap: balance` aligned lines against the narrowed balancing width, so RTL, `text-align: right`, and centered paragraphs drifted toward the left edge.

### Render canvases up to 64 megapixels

The canvas budget is now 64 megapixels, up from 16. A 7680 × 4320 banner or a 4096 × 16384 page fits.

Over the budget, `render` fails with `InvalidViewport`. The message now states the limit.

### Keep decoded photos in the resource cache

The default `cacheMaxBytes` is now 64 MiB, and one decoded image can use the whole budget. The cache used to split its budget into many small shards and never kept an image larger than one shard, so most photos were decoded again on every render.

### Size a table's remaining auto columns by their content

Auto columns next to a column with a declared width now share the free width in proportion to their max-content widths, as they already did when every column was auto.

### Encode photographic PNG output faster and smaller

PNG output now picks its encoder settings from the image. Photo backgrounds encode about twice as fast and around 30% smaller. Flat art keeps its bytes. Animated PNG picks its settings from the first frame.

### Stop anonymous boxes inheriting their parent's box model

Bare text inside a padded `display: flex` container measured against a content box narrowed by the parent's padding again, so a line that fit was laid out as two.

### Balance text beside floats against the container

`text-wrap: balance` searched for its width with the floats squeezed into that narrower width, so paragraphs beside a float ended up barely balanced.

### Resolve viewport units against the page area in paged output

`100vh` in paged content was `0` because the content column lays out at unbounded height; it now equals the page area height, as in print media.

## takumi@2.9.1

### Place an inset `box-shadow` in the padding box

An inset `box-shadow` was placed against the border box instead of the padding box. On a box with a border the shadow fell at the border's position, where the opaque border covered it. The shadow is now placed against the padding box and appears just inside the border.

## takumi@2.7.0

### Restore JPEG, WebP and GIF decoding

`takumi` disables `takumi-core`'s default features and never re-enables image decoding, so every build decoded PNG and ICO only. A WebP source failed with `The image format could not be determined`. `image-decoding` is now a `takumi` feature as well, on by default, and it splits into `jpeg`, `webp` and `gif` for a build that wants one format and not the others. The napi and wasm bindings turn it on too.

## takumi@2.5.2

### Export `FontSource` from the prelude

`FontResource::new` takes anything that converts into a `FontSource`, and naming that type is the only way to reach `FontSource::from_static` or `from_shared`. It was missing from the prelude, so registering an `include_bytes!` face meant going through the semver-exempt `unstable` module.

## takumi@2.3.0

### Accept raw RGBA pixels as an image source

An image node's `src` takes `{ width, height, data, premultiplied? }` and renders the pixels without decoding; the `Bitmap` JSX helper wraps it as an `<img>`.

## takumi@2.0.0

### Refactor `font_families` and `lang` option type

Now both option takes resolved value instead of raw strings.

### Make the embedded font a true last resort

Both bindings now embed one font: a Latin Geist subset with a 400 to 700
weight axis (Geist Mono and Manrope are gone). It no longer claims the
`sans-serif` generic family and always sorts after registered fonts in
fallback selection, so generic families and unstyled text resolve to the fonts
you load. The new `FontResource::last_resort` marks a font's families to sort
after every normal registration.

### Cap animation frame rate per format

Browsers clamp any animation frame of 10ms or less to 100ms, so a high frame
rate stalls instead of playing fast. `write_animation` now rejects a frame rate
above `AnimationFormat::max_fps` with the new `AnimationFrameRateTooHigh` error:
90 fps for WebP and APNG, 50 fps for GIF (centisecond delays). The napi and WASM
`renderAnimation` bindings surface the error.

### Fix `fontFamilies` order being ignored

`fontFamilies` only fed the fallback bucket, never the root style, so text
picked whichever registered font resolved first instead of the requested
order. `FontFamily`'s default is now empty instead of a generic `sans-serif`
token, so an empty root style falls through to the fallback bucket directly.

### Fix buffer pool bucket capacity invariant

Release now buckets a buffer by the floor power of two its capacity guarantees,
and `acquire_dirty` reserves before `set_len`. A pooled buffer can no longer be
lengthened past its allocation.

### Skip mask copies and per-pixel mask lookups in canvas fast paths

Borrow the combined constraint mask directly when it already matches the
canvas viewport instead of copying it per draw, and hoist mask lookups out of
the per-pixel blit loops. Output is unchanged.

### Fix gradient stop snapping panic for oversized stop lists

Gradients with more color stops than the LUT can hold no longer panic. The
sample-index clamp and normalization passes stay within LUT bounds.

### Reuse per-scene state across animation frames

Compute each scene's font snapshot once and share its image and stylesheet
handles across frames instead of re-snapshotting and deep-cloning the whole
option tree per frame. Frame output is unchanged.

### Seal `parley::Layout` out of the inline-layout boundary

`BuiltInlineLayout::{layout, custom_inline_boxes}` are now private; the
measure-only walk moves into `BuiltInlineLayout::measure_runs`, returning
core-owned `MeasuredInlineRun`/`MeasuredInlineBox` (run text borrows the
layout). `get_parent_font_metrics`, `resolve_inline_line_metrics`,
`resolve_inline_line_states`, and `scale_text_fit_x` are no longer public.

### Add `takumi-html` for parsing HTML into a node tree

New `takumi-html` crate parses HTML + Tailwind markup into a node tree with
`from_html(source, FromHtmlOptions)`, mirroring the JS `fromHtml`. The `tw`,
`style`, `class`, `id`, `dir`, and `lang` attributes map to node styling and
metadata; `FromHtmlOptions` sets the `StylePresets` table and a `max_depth`
nesting cap. The `takumi` umbrella re-exports it under the `from-html` feature
as `takumi::from_html`, plus `Node::from_html` via the `FromHtml` prelude
trait.

### Stream animation frames straight into the encoder

Add `write_animation`, which renders a timeline and feeds each frame to the
encoder as it arrives, holding one raw frame at a time instead of the whole
sequence. Both the napi and WASM `renderAnimation` bindings use it, so a high
frame rate or a long duration no longer exhausts memory. On native the WebP
encoder still runs frames in parallel, now over bounded chunks. The WASM WebP
encoder now merges runs of identical frames like the native one, so a static or
slow animation encodes and stores far less. The eager `render_animation` +
`write_animated_*` path stays for callers that want every frame at once.

### Guard shadow and blur buffer sizing against overflow

Extreme blur radii could overflow the `u32` shadow-buffer area and panic or
over-allocate. Sizing now uses saturating math and skips shadows above a 256
Mi-pixel budget.

### Drop `background-blend-mode` from the `background` shorthand

The `background` shorthand parsed a blend-mode token and reset
`background-blend-mode`, unlike browsers, where the shorthand touches neither. It
now leaves `background-blend-mode` alone; set it through the longhand. The
`blend_mode` field is gone from the `Background` shorthand value.

### Rename the `svg` feature to `svg-source`

`svg` and `svg-backend` read as the same thing at a glance despite gating
opposite directions (image-source input vs. render output). The umbrella's
input-side feature is now `svg-source`; `svg-backend` is unchanged.

### Make `:lang()` actually match

`:lang()` parsed but never matched, like every other pseudo-class the engine treats as
stateful. It needs no live state, only the `lang` attribute inherited up the tree, which a
static render already has. It now matches BCP-47 basic filtering (`:lang(zh-Hant)`, comma-separated
ranges, `*`) against the nearest ancestor-or-self with a `lang` set — the standards-based way to
route different fonts to different languages on the same page, e.g. `:lang(ja) { font-family:
"Noto Sans JP" }` alongside `:lang(zh-Hant) { font-family: "Noto Sans TC" }`.

### Represent the `none`/`normal` initial values of `max-*` and gaps

`max-width` and `max-height` are now a `MaxSize` value whose initial is `None`
(unbounded), instead of borrowing `Length`'s `auto`. `column-gap`, `row-gap`, and
the `gap` shorthand are now a `Gap` value whose initial is `Normal`. Rendering is
unchanged — `none` resolves like the old unbounded default and `normal` computes
to `0` — but the values now round-trip through `to_css` as `none`/`normal`.

### Cap image decode dimensions and GIF frame volume

Decoders reject images beyond 8192x8192 (via `image::Limits` for PNG and JPEG,
dimension checks for WebP) and GIFs beyond a total-frame pixel budget, stopping
decode-bomb OOM.

## takumi@2.0.0-rc.16

### Make the embedded font a true last resort

Both bindings now embed one font: a Latin Geist subset with a 400 to 700
weight axis (Geist Mono and Manrope are gone). It no longer claims the
`sans-serif` generic family and always sorts after registered fonts in
fallback selection, so generic families and unstyled text resolve to the fonts
you load. The new `FontResource::last_resort` marks a font's families to sort
after every normal registration.

## takumi@2.0.0-rc.15

### Make `:lang()` actually match

`:lang()` parsed but never matched, like every other pseudo-class the engine treats as
stateful. It needs no live state, only the `lang` attribute inherited up the tree, which a
static render already has. It now matches BCP-47 basic filtering (`:lang(zh-Hant)`, comma-separated
ranges, `*`) against the nearest ancestor-or-self with a `lang` set — the standards-based way to
route different fonts to different languages on the same page, e.g. `:lang(ja) { font-family:
"Noto Sans JP" }` alongside `:lang(zh-Hant) { font-family: "Noto Sans TC" }`.

### Fix `fontFamilies` order being ignored

`fontFamilies` only fed the fallback bucket, never the root style, so text
picked whichever registered font resolved first instead of the requested
order. `FontFamily`'s default is now empty instead of a generic `sans-serif`
token, so an empty root style falls through to the fallback bucket directly.

## takumi@2.0.0-rc.13

### Skip mask copies and per-pixel mask lookups in canvas fast paths

Borrow the combined constraint mask directly when it already matches the
canvas viewport instead of copying it per draw, and hoist mask lookups out of
the per-pixel blit loops. Output is unchanged.

### Fix gradient stop snapping panic for oversized stop lists

Gradients with more color stops than the LUT can hold no longer panic. The
sample-index clamp and normalization passes stay within LUT bounds.

### Cap image decode dimensions and GIF frame volume

Decoders reject images beyond 8192x8192 (via `image::Limits` for PNG and JPEG,
dimension checks for WebP) and GIFs beyond a total-frame pixel budget, stopping
decode-bomb OOM.

### Reuse per-scene state across animation frames

Compute each scene's font snapshot once and share its image and stylesheet
handles across frames instead of re-snapshotting and deep-cloning the whole
option tree per frame. Frame output is unchanged.

### Guard shadow and blur buffer sizing against overflow

Extreme blur radii could overflow the `u32` shadow-buffer area and panic or
over-allocate. Sizing now uses saturating math and skips shadows above a 256
Mi-pixel budget.

### Fix buffer pool bucket capacity invariant

Release now buckets a buffer by the floor power of two its capacity guarantees,
and `acquire_dirty` reserves before `set_len`. A pooled buffer can no longer be
lengthened past its allocation.

## takumi@2.0.0-rc.11

### Refactor `font_families` and `lang` option type

Now both option takes resolved value instead of raw strings.

## takumi@2.0.0-rc.10

### Drop `background-blend-mode` from the `background` shorthand

The `background` shorthand parsed a blend-mode token and reset
`background-blend-mode`, unlike browsers, where the shorthand touches neither. It
now leaves `background-blend-mode` alone; set it through the longhand. The
`blend_mode` field is gone from the `Background` shorthand value.

### Represent the `none`/`normal` initial values of `max-*` and gaps

`max-width` and `max-height` are now a `MaxSize` value whose initial is `None`
(unbounded), instead of borrowing `Length`'s `auto`. `column-gap`, `row-gap`, and
the `gap` shorthand are now a `Gap` value whose initial is `Normal`. Rendering is
unchanged — `none` resolves like the old unbounded default and `normal` computes
to `0` — but the values now round-trip through `to_css` as `none`/`normal`.

### Seal `parley::Layout` out of the inline-layout boundary

`BuiltInlineLayout::{layout, custom_inline_boxes}` are now private; the
measure-only walk moves into `BuiltInlineLayout::measure_runs`, returning
core-owned `MeasuredInlineRun`/`MeasuredInlineBox` (run text borrows the
layout). `get_parent_font_metrics`, `resolve_inline_line_metrics`,
`resolve_inline_line_states`, and `scale_text_fit_x` are no longer public.

## takumi@2.0.0-rc.9

### Bump internal crates

Releasing v0 internal crates

## takumi@2.0.0-rc.8

### Cap animation frame rate per format

Browsers clamp any animation frame of 10ms or less to 100ms, so a high frame
rate stalls instead of playing fast. `write_animation` now rejects a frame rate
above `AnimationFormat::max_fps` with the new `AnimationFrameRateTooHigh` error:
90 fps for WebP and APNG, 50 fps for GIF (centisecond delays). The napi and WASM
`renderAnimation` bindings surface the error.

### Stream animation frames straight into the encoder

Add `write_animation`, which renders a timeline and feeds each frame to the
encoder as it arrives, holding one raw frame at a time instead of the whole
sequence. Both the napi and WASM `renderAnimation` bindings use it, so a high
frame rate or a long duration no longer exhausts memory. On native the WebP
encoder still runs frames in parallel, now over bounded chunks. The WASM WebP
encoder now merges runs of identical frames like the native one, so a static or
slow animation encodes and stores far less. The eager `render_animation` +
`write_animated_*` path stays for callers that want every frame at once.

## takumi@2.0.0-rc.6

### Rename the `svg` feature to `svg-source`

`svg` and `svg-backend` read as the same thing at a glance despite gating
opposite directions (image-source input vs. render output). The umbrella's
input-side feature is now `svg-source`; `svg-backend` is unchanged.

## takumi@2.0.0-rc.2

### Add `takumi-html` for parsing HTML into a node tree

New `takumi-html` crate parses HTML + Tailwind markup into a node tree with
`from_html(source, FromHtmlOptions)`, mirroring the JS `fromHtml`. The `tw`,
`style`, `class`, `id`, `dir`, and `lang` attributes map to node styling and
metadata; `FromHtmlOptions` sets the `StylePresets` table and a `max_depth`
nesting cap. The `takumi` umbrella re-exports it under the `from-html` feature
as `takumi::from_html`, plus `Node::from_html` via the `FromHtml` prelude
trait.

## takumi@2.0.0-beta.11

### Add CSS `offset-path` support

The path accepts `ray()`, the basic shapes `path()`/`circle()`/`ellipse()`/`polygon()`/`inset()`,
and a bare `<coord-box>`

`offset-distance`, `offset-rotate`, `offset-anchor`, `offset-position`, and the `offset` shorthand control placement.

`url()` references are not supported.

## takumi@2.0.0-beta.4

### Render text language-aware with the `lang` attribute

The `lang` attribute sets a node's language and inherits to its descendants; a
nested `lang` overrides, and an empty or invalid value clears it. The language
reaches the shaper as the locale, so the same code point draws its
language-specific glyph (Han unification across `ja` / `zh` / `ko`) and lines
break per language. Pass `lang` in the render options to set a default for the
whole tree.

## takumi@2.0.0-beta.2

### Expand subset font-family without borrowing the font context

A render holds the font context borrowed while it builds text layout, so per-element
`font-family` skipped subset-group expansion and routing relied on the fallback bucket, which
followed `fontique`'s hash iteration order. Content registered with `subset_of` (Rust) or
`subsetOf` (JS) could route to the wrong subset, and the result changed between renders.
Expansion now reads the subset groups without that borrow, and the fallback bucket follows
registration order.

## takumi@2.0.0-beta.1

### Match browser fake-bold for synthesized weights

Synthesize bold only at the CSS bold threshold (weight >= 600), so a medium weight keeps its regular face instead of being faux-bolded. Scale the synthetic stroke with text size — `1/24` easing to `1/32` per Skia — instead of a constant fraction, so large text is no longer over-emboldened.

### Keep font metadata when registering loaded fonts

`registerFont` passed only the resolved bytes to the engine, dropping each descriptor's
`name`/`subsetOf`/`weight`/`style`. Subsets that should register under unique names collapsed
onto their intrinsic family, so coverage variants were lost — text rendered as tofu, and which
variant survived depended on fetch-completion order, so the same content rendered differently
each run. Forward the descriptor so the override reaches the engine.

### Key the glyph cache by blob id instead of pointer

A freed font blob's address gets reused by a later font, aliasing its cached glyphs. Use the
blob's stable, never-reused id.

### Load only the Google Font subsets the content needs

`googleFontSubsets(content, families)` scans the codepoints a render uses, fetches every family's metadata in one css2 request, and keeps just the matching `unicode-range` subsets, so a multilingual image pulls a handful of CJK blocks instead of a whole font. Pass a `cache` Map to reuse the CSS across renders.

### Group coverage subsets under one logical family

`FontResource::subset_of` (Rust) and the `subsetOf` font field (JS) register a font as a subset of a logical family. A render expands `font-family: {logical}` into every subset registered under it, in order, so each script routes to the subset that covers it — distinct families no longer share a single fallback chain.

## takumi@2.0.0-beta.0

### Rename render entry points and return a `Bitmap`

`measure_layout` becomes `measure`, `render_sequence_animation` becomes `render_animation`, and `ImageOutputFormat` becomes `OutputFormat`. `render` returns a `Bitmap` newtype instead of `image::RgbaImage`, and `write_image` takes `&Bitmap`.

### Make fonts and images explicit per-render resources

Drop the persistent image store and `GlobalContext`, and pass fonts and images per render. `registerFont` replaces `loadFont`/`loadFontSync`/`loadFonts`, each render takes a `fontFamilies` fallback chain, and `images` replaces `fetchedResources`.

### Align CSS handling with the spec

Fix the `border-*-width`/`outline-width` defaults, negative `scale`, the `position: static` default, and `line-clamp` longhand splitting.

### Split `takumi` into `takumi-core`, `takumi-raster`, and `takumi-svg` behind a re-export facade

### Minimize the public API

`takumi::prelude` exposes the stable data structures, entry-point functions sit at the crate root, the full backend crates move behind an `unstable` feature, and backend internals drop to `pub(crate)`.

### Rename the `raster` feature to `raster-backend`

This mirrors `svg-backend`, and `rayon` no longer enables it implicitly.

### Stop resolving `currentColor` in SVG images against the host color

### Model image output quality per format

`ImageOutputFormat::Jpeg`/`WebP` carry a `Quality`, a new `WebPLossless` variant replaces lossless WebP (a `lossless` flag in the napi/wasm bindings), and `write_image` drops its quality argument.

# takumi

## 1.8.7

## 1.8.6

### Patch Changes

- cfac305: Align empty `inline-block`, `inline-flex`, and `inline-grid` boxes to the baseline by their bottom margin edge
- 653f23c: Stop painting `outline` around the text of non-inline elements
- c1dd195: Scale `vertical-align: sub`/`super` by font size instead of line height
- 6f55980: Fix line-box height for `vertical-align: top`/`bottom` boxes taller than the line height

## 1.8.5

### Patch Changes

- b998cfd: Fix Tailwind per-side border colors and border-width rendering
- 1389d75: Support `safe`/`unsafe` overflow keywords on `align-items` and `justify-content` (taffy 0.11)
- Updated dependencies [b998cfd]
- Updated dependencies [1389d75]
  - takumi-css@0.1.2

## 1.8.4

### Patch Changes

- 72ee5dd: Fix vendor-prefixed property names not being resolved

## 1.8.3

## 1.8.2

### Patch Changes

- 041e5fd: Encode PNG/APNG with the `zlib-rs` deflate backend at level 7 to speed up and smaller file size

## 1.8.1

### Patch Changes

- d1ff41f: Skip painting zero-sized nodes instead of compositing them through a full-viewport offscreen canvas, fixing a severe slowdown for zero-sized nodes with `opacity`.

## 1.8.0

### Patch Changes

- bcac11f: Fix discrete animations to switch at 50% progress and correct `alternate` iteration parity
- bcac11f: Fix `filter: none`, `@media not (...)` / `only`, `blur()`, `repeat()`, and `@supports` parsing
- bcac11f: Ignore non-string custom property values instead of storing an empty string
- bcac11f: Resolve `direction` (keyword or `var()`) before logical properties in the same block
- bcac11f: Allow constructing `Flex` directly
- bcac11f: Guard `i16` grid-line negation and non-positive device-pixel-ratio
- bcac11f: Reduce shipped WebAssembly binary size (`opt-level` and `wasm-opt -Oz`)
- bcac11f: Keep equal-priority Tailwind utilities in source order

## 1.7.0

### Minor Changes

- ece3e03: Add `position: static` and `position: fixed`
- 4748c22: Support Tailwind `mask-` utility

### Patch Changes

- ef7e816: Fix absolutely positioned children being mispositioned inside a `display: block` `position: relative` container that has in-flow siblings
- 9952b65: Accept inline image bytes (`Uint8Array`/`ArrayBuffer`) for image node `src`.
- b41405d: Fix `background-image`/`mask-image` SVGs with only a `viewBox` to scale to the box
- b9b4359: Fix `tw` arbitrary URLs (`mask-[url(...)]`, `bg-[url(...)]`) broken by `:` and `_` parsing

## 1.6.0

### Minor Changes

- 9d9b65e: Render `::before` / `::after` pseudo-elements #703

## 1.5.1

### Patch Changes

- 2321dbf: Fix `rem` units double-applying device-pixel ratio on descendant elements

## 1.5.0

### Minor Changes

- 9dc58e3: Add `margin-inline-start`, `margin-inline-end`, `padding-inline-start`, `padding-inline-end` CSS longhands, resolved to physical sides via `direction`
- 9dc58e3: Audit Tailwind utilities against v4 spec and fix the drift

## 1.4.1

### Patch Changes

- 72c19fd: Fix `text-fit: grow` with `background-clip: text` and `-webkit-text-stroke`

## 1.4.0

### Minor Changes

- a607651: Support `:is()` / `:where()` and stop dropping rules that contain unsupported pseudo-classes/elements
- 15fdabb: Support `lh` and `rlh` CSS length units

### Patch Changes

- dc04e09: Drop whitespace-only text nodes in block containers #711
- 26f1276: Fixes `var()` function detection #712
- dc31096: **Fix `object-position` is not inherited**

## 1.3.0

### Minor Changes

- 832ecd2: Add `ToCss` trait
- c4f705e: Support relative color syntax #693

### Patch Changes

- e073060: Resolve `rem` against the root element's computed font-size
- 7dbff69: Drop whitespace-only text nodes in block-like HTML containers #695

## 1.2.1

### Patch Changes

- 1fb35bb: Fix text-fit with text-align
- fa9abe6: Fix opacity not applied in inline layout
- fa7c55c: Fix line height resolves percentage to unitless

## 1.2.0

### Minor Changes

- 0f84a52: Support `text-fit` property

## 1.1.2

### Patch Changes

- 903f0ea: Drop libm dependency

## 1.1.1

### Patch Changes

- adc48da: Treat absolute/floated children as out-of-flow for inline layout detection

## 1.1.0

### Minor Changes

- 785d760: Support more border styles

## 1.0.16

### Patch Changes

- 092b4fd: Support inline float flow

## 1.0.15

### Patch Changes

- 3be6898: Reduce path rendering allocation

## 1.0.14

## 1.0.13

## 1.0.12

### Patch Changes

- 151a56e: Fix inline replaced sizing with border-box and line-height baseline alignment

## 1.0.11

### Patch Changes

- b755451: Fix Tailwind font size 5xl above line height

## 1.0.10

### Patch Changes

- b5e38f8: Fix Tailwind leading parsing #665
- 7d91b9c: Fix image drawing offset #664

## 1.0.9

### Patch Changes

- 32fa381: Preserve first line when max height is smaller than line height

## 1.0.8

## 1.0.7

### Patch Changes

- 6e9b163: Fix stack overflow when inline-block presented

## 1.0.6

### Patch Changes

- 2c90eaa: Improve vertical alignment for inline boxes

## 1.0.5

## 1.0.4

### Patch Changes

- 818e2f9: Fix image downscale quality regression

## 1.0.3

### Patch Changes

- be5b03f: Skip drawing if paint bounds out of canvas viewport

## 1.0.2

### Patch Changes

- 17304ac: Fix paint bound calculation on inline content #644
- 49ce893: Fix `plus-darker` blending #643

## 1.0.1

### Patch Changes

- 25dd037: Fix opacity compositing on sub canvas

## 1.0.0

### Major Changes

- 3b4f03d: **Removed `FetchTaskCollection`, switch to `Node::resource_urls` & `Style::resource_urls` instead.**
- 7da94c5: Remove `SpacePair::from_reversed_pair`
- 188079f: **Replaced `RenderOptionsBuilder` with `RenderOptions::builder()`**
  Switch to [typed-builder](https://docs.rs/typed-builder) for compile time options validation, no unwrap needed.
  Before:

  ```rust
  let options = RenderOptionsBuilder::default().build().unwrap();
  ```

  After:

  ```rust
  let options = RenderOptions::builder().build();
  ```

- 7f0b66b: **Removed `parse_svg_str`, use `SvgSource::from_str` instead.**
- cac231c: **Updated parameter type in `Viewport` constructor, removed `impl From<(u32, u32)>`**
- b0e13d8: **Private `ImageSource::size()`**
- 188079f: **Changed initial `display` value from `flex` to `inline`**

  This is to comply with [the CSSWG spec](https://drafts.csswg.org/css-display/#the-display-properties).

  You should update your code to use `display: flex` if you want to use flexbox.

- 4a114d5: Removed `detailed_css_error` feature
- 1373f0a: **Replace `TakumiError` with `takumi::error::Error`**
- 80535ba: Declare `border_style`, `border_color` as shorthand

### Minor Changes

- 7da94c5: Support `order`, `z-index` longhand, `flex-flow`, `place-items`, `place-content`, `place-self` shorthand
- 1ccf8a9: Support `direction`, `float`, `clear` properties
- 256ef21: Remove public `load_font` function
- 2b68b8a: Selects GIF frame based on `time_ms`
- 00013a8: Support repeating gradients
- b09ce0b: Support buffer input for image node `src` field
- 1373f0a: Support `ico` format
- b2e304a: Rework on internal rendering pipeline to be performant
- 14ac37b: Support `text-indent` property

### Patch Changes

- 7a79268: Fix linear gradient direction keywords handles incorrectly
- a118b5d: Add blending fast path, blur downscale scaling
- cd47ace: Add bilinear interpolation fast path
- 7a79268: Set default color interpolation method to Oklab
- 27e38bd: Fix `calc()` infinity scaler calculation
- ef692db: Remove `fast_image_resize` dependency
- b0e13d8: Fix DPR not applied when resolving image intrinsic size
- e1de442: Drop `fast_image_resize` with direct sampling approach
- 02c4000: Fix `background-image` layers drawing order
- dc6126d: Support `<calc-keyword>`
- 1aa4442: Optimize gradient performance
- 3d2eab2: Blockify node when `position: absolute` #572
- 80535ba: Support `border-top/right/bottom/left` shorthand properties

## 1.0.0-rc.17

## 1.0.0-rc.16

## 1.0.0-rc.15

### Minor Changes

- 2b68b8a: Selects GIF frame based on `time_ms`
- b09ce0b: Support buffer input for image node `src` field

## 1.0.0-rc.14

### Patch Changes

- cd47ace: Add bilinear interpolation fast path

## 1.0.0-rc.13

### Patch Changes

- a118b5d: Add blending fast path, blur downscale scaling

## 1.0.0-rc.12

### Patch Changes

- 1aa4442: Optimize gradient performance

## 1.0.0-rc.11

### Minor Changes

- 1ccf8a9: Support `direction`, `float`, `clear` properties
- b2e304a: Rework on internal rendering pipeline to be performant

## 1.0.0-rc.10

## 1.0.0-rc.9

### Major Changes

- 4a114d5: Removed `detailed_css_error` feature

### Patch Changes

- 7a79268: Fix linear gradient direction keywords handles incorrectly
- 7a79268: Set default color interpolation method to Oklab

## 1.0.0-rc.8

## 1.0.0-rc.7

## 1.0.0-rc.6

### Major Changes

- 7f0b66b: **Removed `parse_svg_str`, use `SvgSource::from_str` instead.**

## 1.0.0-rc.5

### Patch Changes

- ef692db: Remove `fast_image_resize` dependency

## 1.0.0-rc.4

## 1.0.0-rc.3

## 1.0.0-rc.2

## 1.0.0-rc.1

## 1.0.0-rc.0

### Minor Changes

- 14ac37b: Support `text-indent` property

## 1.0.0-beta.20

### Major Changes

- 3b4f03d: **Removed `FetchTaskCollection`, switch to `Node::resource_urls` & `Style::resource_urls` instead.**

## 1.0.0-beta.19

## 1.0.0-beta.18

## 1.0.0-beta.17

## 1.0.0-beta.16

## 1.0.0-beta.15

## 1.0.0-beta.14

## 1.0.0-beta.13

## 1.0.0-beta.12

## 1.0.0-beta.11

## 1.0.0-beta.10

## 1.0.0-beta.9

### Major Changes

- 7da94c5: Remove `SpacePair::from_reversed_pair`

### Minor Changes

- 7da94c5: Support `order`, `z-index` longhand, `flex-flow`, `place-items`, `place-content`, `place-self` shorthand

## 1.0.0-beta.8

### Patch Changes

- e1de442: Drop `fast_image_resize` with direct sampling approach

## 1.0.0-beta.7

### Major Changes

- cac231c: **Updated parameter type in `Viewport` constructor, removed `impl From<(u32, u32)>`**

## 1.0.0-beta.6

### Major Changes

- b0e13d8: **Private `ImageSource::size()`**

### Patch Changes

- b0e13d8: Fix DPR not applied when resolving image intrinsic size
- 02c4000: Fix `background-image` layers drawing order

## 1.0.0-beta.5

### Patch Changes

- 27e38bd: Fix `calc()` infnity scaler calculation

## 1.0.0-beta.4

### Patch Changes

- dc6126d: Support `<calc-keyword>`

## 1.0.0-beta.3

### Minor Changes

- 00013a8: Support repeating gradients

### Patch Changes

- 3d2eab2: Blockify node when `position: absolute` #572

## 1.0.0-beta.2

## 1.0.0-beta.1

### Minor Changes

- 256ef21: Remove public `load_font` function

## 1.0.0-beta.0

### Major Changes

- 188079f: **Replaced `RenderOptionsBuilder` with `RenderOptions::builder()`**

  Switch to [typed-builder](https://docs.rs/typed-builder) for compile time options validation, no unwrap needed.

  Before:

  ```rust
  let options = RenderOptionsBuilder::default().build().unwrap();
  ```

  After:

  ```rust
  let options = RenderOptions::builder().build();
  ```

- 188079f: **`GlobalContext` fields are now private**
- 188079f: **Changed initial `display` value from `flex` to `inline`**

  This is to comply with [the CSSWG spec](https://drafts.csswg.org/css-display/#the-display-properties).

  You should update your code to use `display: flex` if you want to use flexbox.

## 0.73.1

### Patch Changes

- 27dc8aa: Add `ImageSource::from_bytes` method, switch to `libwebp`
- 43c4ff8: Improved CSS error details

## 0.73.0

### Minor Changes

- be1a220: **Migrate to pure Node struct without generic support**

  Before:

  ```rust
  let mut node = NodeKind::Container(ContainerNode {
    children: Some(Box::from([
      NodeKind::Text(TextNode {
        text: "Hello, world!".to_string(),
        style: None,
        tw: None,
        preset: None,
        tag_name: None,
        class_name: None,
        id: None,
      }),
    ])),
    preset: None,
    style: None,
    tw: None,
    tag_name: None,
    class_name: None,
    id: Some("root".to_string()),
  });
  ```

  After:

  ```rust
  let node = Node::container([Node::text("Hello, world!")]).with_id("root");
  ```

### Patch Changes

- e6f3cf1: Fix negative offsets for oversized `background-position` #558

## 0.72.0

### Minor Changes

- c3e584d: **Remove `css_stylesheet_parsing` feature**
- 5cfa29f: bump MSRV to 1.91
- a7956fd: Remove `Y_FIRST` variable on `SpacePair` for simplicity

### Patch Changes

- 57163ec: Support `@layer`, `@property`, `@supports`
- aa85f72: Fix `gap` resolves incorrectly
- d6fde4c: Fix `font-family`, `font-variation-settings`, `font-feature-settings` parsing in stylesheets

## 0.71.7

### Patch Changes

- 384bc9d: Support Tailwind box/text shadow color
- 85970f3: Support CSS variables and `var()` function
- 9a5a542: Support `@media` CSS at-rule

## 0.71.6

### Patch Changes

- 1a111a6: Add `keyframes` render option

## 0.71.5

### Patch Changes

- 02d7e3a: Support `.ttc` fonts loading

## 0.71.4

### Patch Changes

- 1d284ac: Improve gradient hot paths

## 0.71.3

### Patch Changes

- a279b4c: Add `dithering` option for smoother gradients

## 0.71.2

### Patch Changes

- 5c9a2f6: Rasterize repeated background tiles before compositing

## 0.71.1

## 0.71.0

### Minor Changes

- 812029d: Support lossy webp animation rendering
- 0930cdb: Support CSS keyframe animation rendering and animation properties
- 812029d: Add `encode_animated_gif` method
- 0930cdb: **BREAKING CHANGE: Refactor public style API to declaration-based styles**

  Replace the old field-based / `CssValue`-driven style construction with `StyleDeclaration` and `style.with(...)`.

  Before:

  ```rust
  let style = StyleBuilder::default()
    .font_size(Some(48.0.into()))
    .margin(Sides([Px(4.0); 4]))
    .build()
    .unwrap();
  ```

  After:

  ```rust
  let style = Style::default()
    .with(StyleDeclaration::font_size(Px(48.0).into()))
    .with_margin(Sides([Px(4.0); 4]));
  ```

### Patch Changes

- 5ad65bf: Fix panic when nested inline nodes presented
- 1c9b8ac: Support background-size: auto
- 52f1dd5: Fix `background-position`, `mask-position` now default to `top left`

## 0.70.4

### Patch Changes

- 4895e79: Fix nested node's resource urls not being collected
- e200a64: Fix comma-separated list parsing for `background`, `box-shadow`, `text-shadow`
- c5465f7: Fix flex text node self-alignment

## 0.70.3

## 0.70.2

### Patch Changes

- edd121c: Use `libwebp-sys` crate for non-wasm targets webp encoding

## 0.70.1

### Patch Changes

- 36fba31: Strip `text` & `tspan` nodes from SVG

## 0.70.0

### Patch Changes

- 217b9b0: Refactor rendering to avoid stack overflow in deep nested nodes
- bf3b981: fix regression image node size measurement in absolute positioned container

## 0.69.5

### Patch Changes

- 9d9f43b: Support viewport & container length units

## 0.69.4

### Patch Changes

- 1058a19: Pass `currentColor` to svg
- 1dc8413: Support gradient color-space interpolation

## 0.69.3

### Patch Changes

- 8b9642e: Support `<length>` value in `vertical-align`
- 2dda025: Support `color-mix()` function

## 0.69.2

### Patch Changes

- 83a8198: Support `linear/radial/conic-gradient()` double-position color stops syntax

## 0.69.1

### Patch Changes

- a81238d: Fix intrinsic SVG sizing in absolute flex shrink-to-fit measurement

## 0.69.0

### Minor Changes

- 62525f9: Parses CSS stylesheets with new `css_stylesheet_parsing` feature

### Patch Changes

- 55ea202: fixes `plus-darker` blending regression #501

## 0.68.17

### Patch Changes

- f186186: improve gradient quality with dithering

## 0.68.16

### Patch Changes

- 757339e: remove png `try_collect_palette`, add compression control via `quality` field
- bd4d602: support gif decoding

## 0.68.15

### Patch Changes

- 2c6f5c3: optimize interpolation, blur performance

## 0.68.14

## 0.68.13

### Patch Changes

- 27429b0: improve blur performance

## 0.68.12

### Patch Changes

- d8d0fa8: parse Tailwind background image gradient

## 0.68.11

### Patch Changes

- f0120ae: refactor text ellipsis
- 60942e9: support Tailwind 4.2 new colors (Taupe, Mauve, Mist and Olive)
- bf54cac: implement `BufferPool` to reuse buffers

## 0.68.10

### Patch Changes

- f1e2c62: support `vertical-align` property
- 1e30ea7: support `text-decoration-thickness` property

## 0.68.9

### Patch Changes

- 2016a3c: fix nested inline-block caused infinite recursive calls

## 0.68.8

### Patch Changes

- b7d7570: fix box-shadow rendering
- 4b13519: support `overflow: clip`

## 0.68.7

### Patch Changes

- 9248c6e: support `inline-block`, `inline-flex`, `inline-grid` layout, closes #219
- 2639396: fix decoration rounding caused gap
- 91037be: fix style shorthand overrides

## 0.68.6

### Patch Changes

- 51a5bd5: support `text-decoration-skip-ink` property
- 642cf06: refactor `TextDecorationLines` to use `bitflags`, parses Tailwind `underline`, `overline`...
- 57d6594: fix text painting order for shadow, decoration and actual content to avoid overlapping
- 9215906: fix embolden and skew should avoid emojis
- 53069e4: refactor taffy tree structure, support `calc()`

## 0.68.5

### Patch Changes

- 8fcbb90: support `font-synthesis-weight` & `font-synthesis-style` properties for faux-bold & skew
- 07649be: fix text overline decoration should be drawn before text

## 0.68.4

### Patch Changes

- d6f1cce: use `libm` for text rendering
- 37864fd: support `outline` properties

## 0.68.3

### Patch Changes

- 585e1ba: support `background: conic-gradient()`
- 755b998: support `font-stretch` property
- 12ef8ce: loosen SVG check
- db327e6: fix overflow hidden constraint should include border radius mask
- 133c6a4: fix line height "normal" behavior
- 3191865: fix inheritance should store computed instead of initial value

## 0.68.2

## 0.68.1

### Patch Changes

- fb32121: parse `bg-none` for Tailwind `background-image` and improve isolation coverage

## 0.68.0

### Minor Changes

- 7684faa: refactor font loading to reduce buffer copying

## 0.67.3

### Patch Changes

- 0632470: unpremultiply SVG pixels after rasterization #446
- 1e9b23e: fix plus-lighter compositing #447

## 0.67.2

## 0.67.1

### Patch Changes

- 4d8955d: fix text wrap ignores original height & line clamp constraint #439

## 0.67.0

### Minor Changes

- 691df9d: support `mix-blend-mode` and `isolation` property

### Patch Changes

- 7e34727: support `visibility` property
- ba7aa93: fix prevent text balancer from forcing breaks #437

## 0.66.14

### Patch Changes

- 102c24a: include DPR when calculating `text-wrap: balance` #434

## 0.66.13

## 0.66.12

### Patch Changes

- 7389d6e: add font loading cache

## 0.66.11

### Patch Changes

- 8f28434: refactor inline box drawing & measure API

## 0.66.10

### Patch Changes

- e457042: fix line height should be resolved absolute value

## 0.66.9

### Patch Changes

- c917b6d: add `parse_tw_with_arbitrary` method
- 9929474: fix missing Tailwind `leading-*` keywords

## 0.66.8

### Patch Changes

- 28a8348: merge `draw_background_color` & `draw_background_image` implementation

## 0.66.7

## 0.66.6

### Patch Changes

- 2e7dbed: support `strokeLinejoin` property for text stroke

## 0.66.5

### Patch Changes

- c8244eb: fix text clip drawing order

## 0.66.4

### Patch Changes

- 5f2b5ac: add `WebkitTextFillColor` property
- 7eed4a1: support background clipping on text stroke

## 0.66.3

### Patch Changes

- 77c7107: fix `WebkitTextStroke` deserialize naming

## 0.66.2

### Patch Changes

- 058f87a: use `zune-core` & `zune-jpeg` dev branch version (not published to crates.io)

## 0.66.1

### Patch Changes

- 7e513fc: add `text-shadow-*`, `drop-shadow-*` tailwind properties parser

## 0.66.0

## 0.65.0

### Minor Changes

- 1319540: new `measure()` API

## 0.64.1

## 0.64.0

### Patch Changes

- 6571216: fix viewport check should include defined values

## 0.63.2

### Patch Changes

- 63088f4: make `background_color` field optional, draw background color on text spans #220

## 0.63.1

## 0.63.0

## 0.62.8

### Patch Changes

- b0a21a4: refactor opacity blending should be on render level

## 0.62.7

## 0.62.6

### Patch Changes

- a10f933: fix tailwind filter classes (blur, brightness, etc.) now append instead of replace

## 0.62.5

### Patch Changes

- dd1c0e1: fix tailwind `text-pretty` & `text-balance` not being parsed

## 0.62.4

## 0.62.3

## 0.62.2

### Patch Changes

- 57cca21: Improve backdrop filter performance
- 520f15d: Improve drop shadow performance and reduce allocation

## 0.62.1

### Patch Changes

- 5214274: refactor `overlay_image` to take any `GenericImageView` (avoid unnecessary `RgbaImage` recreation)

## 0.62.0

### Minor Changes

- 4675458: use `Box` slices instead of `Vec` to optimize memory

### Patch Changes

- 7849598: SIMD enhanced `interpolate_rgba`
- a774aa6: optimize filters to render using LUTs

## 0.61.1

### Patch Changes

- 19235dd: support AVX2 & AVX-512 SIMD blurring
- 8066f93: bump MSRV to 1.89

## 0.61.0

### Minor Changes

- c4bf981: enrich CSS error

  The error message is much more helpful now.

  > InvalidArg, invalid type: integer `123`, expected a value of 'currentColor' or \<color>; also accepts 'initial' or 'inherit'.

- 98e9254: support `backdrop-filter`

## 0.60.8

### Patch Changes

- 4c6bf92: fix text drawing bypasses overflow constrain check

## 0.60.7

### Patch Changes

- f07b7f5: switch to gaussian box blur, integer based alpha blending

## 0.60.6

### Patch Changes

- 7813b86: use bit masking for faster alpha quantiazation

## 0.60.5

### Patch Changes

- 12415ba: fix alpha blending precision

## 0.60.4

### Patch Changes

- 6f74c75: fix `try_collect_palette` collecting over 256 colors

## 0.60.3

### Patch Changes

- 5e1cb26: try collect png palette if possible

## 0.60.2

### Patch Changes

- 946fc9e: update ellipsis condition explicity check `text-overflow: ellipsis`

## 0.60.1

### Patch Changes

- 71ab744: Unify text node & inline logic

  Brings more unified and consistent ellipsis, transform, collapse, measurement behavior.

## 0.60.0

### Minor Changes

- ef3ec72: support `text-wrap: balance` & `pretty` (`text-wrap-style`)!

## 0.59.1

### Patch Changes

- c6b4eab: use stack blur algorithm
- 8f02159: add `sepia()` filter, tailwind `filter` parsers

## 0.59.0

### Minor Changes

- 13eca0e: rename `LengthUnit` to `Length` #347
- 4dee0c0: support `blur()`, `drop-shadow()` filter, premultiply alpha blending for shadows

## 0.58.0

### Minor Changes

- 0deafbd: decouple base Chromium styles (or customized from `defaultStylePresets`) from `style` field to independent `preset` field.

## 0.57.6

### Patch Changes

- 68e8fc2: fix inline style order should be greater than tailwind styles

## 0.57.5

### Patch Changes

- 9bf3333: disable font hinting, apply normalized coordinates to glyph scaler

## 0.57.4

### Patch Changes

- a8ebbba: remove redundant style property wrapper
- a8ebbba: fix `matrix()` function parsing
- a8ebbba: support `col`, `row` tailwind grid properties

## 0.57.3

### Patch Changes

- fa2f034: fix COLR layers blending

## 0.57.2

### Patch Changes

- 695f34a: fix passing opacity to COLR palette

## 0.57.1

### Patch Changes

- 61191b2: handles `background-size` for rasterized images
- 260dbd0: optimize `encode_animated_webp` to reduce allocation

## 0.57.0

### Minor Changes

- 42572bb: **Drop `avif` format support**

### Patch Changes

- 26173c5: add `create_background_image` fast path for exact one image

## 0.56.1

### Patch Changes

- f4d54fa: fix `opacity` should be applied to image as well
- 1972df9: fix `background-size` css parsing
- 1972df9: support `background`, `mask` shorthand

## 0.56.0

### Minor Changes

- 1ac44c4: `mask-image` behaves correctly like a "mask" now instead of overlay image.
- 1ac44c4: support `background-clip`

### Patch Changes

- c1260a2: `line-clamp` should has ellipsis if overflow

## 0.55.4

### Patch Changes

- 34bf0af: fix mask image on text drawing overflows

## 0.55.3

### Patch Changes

- cd93ee9: handles special case of `text-overflow: ellipsis` + `text-wrap: nowrap`

## 0.55.2

### Patch Changes

- 274c716: reuse masking buffer to avoid allocation

## 0.55.1

### Patch Changes

- 3df6648: use `RefCell` internally for scratch buffer

## 0.55.0

### Minor Changes

- 5e79e33: support COLR emoji font drawing (e.g. twemoji)

### Patch Changes

- 5e79e33: reuse buffer for masking to reduce allocation

## 0.54.3

## 0.54.2

### Patch Changes

- df1aa7e: update `parley` to `0.7`

## 0.54.1

### Patch Changes

- b16fd1b: fix whitespace keywords parsing

## 0.54.0

### Minor Changes

- e8ea400: refactor `TakumiError` struct and eliminate `unwrap()` calls

### Patch Changes

- e6a0934: Crate: fix justify-content css parse

## 0.53.1

### Patch Changes

- 29a575c: optimize `CssValue` deserialize implementation to reduce generated `Visitor` variant

## 0.53.0

### Minor Changes

- 7740504: drop `ts_rs` support
- 4623702: **`textStroke` related properties will have prefix `WebkitTextStroke`**

## 0.52.2

### Patch Changes

- 563bf31: optimize transform to reduce multiplications

## 0.52.1

### Patch Changes

- 3fa5c55: optimize tailwind parser function size

## 0.52.0

### Minor Changes

- ed409d4: refactor `overflow` & `clip-path` rendering to avoid extra allocations
- b9b0a85: speed up out of viewport image rendering

### Patch Changes

- ed409d4: make transform behave correctly

## 0.51.1

### Patch Changes

- eb26a60: fix `overflow`, `clip-path`, `background-position` deserialization

## 0.51.0

### Minor Changes

- 27ac6c5: support `devicePixelRatio` value

## 0.50.0

## 0.49.1

## 0.49.0

## 0.48.0

### Minor Changes

- c3f1b7d: support optional width/height

## 0.47.0

### Minor Changes

- 7d3dbf1: replace `csscolorparser` with `color` crate to support more color functions

## 0.46.6

## 0.46.5

## 0.46.4

### Patch Changes

- 37610e0: bump `csscolorparser` to 0.8

## 0.46.3

## 0.46.2

## 0.46.1

### Patch Changes

- 9365705: fix `justify-between`, `around`, `evenly` tailwind parsing

## 0.46.0

### Minor Changes

- 18bbc7c: support tailwind breakpoint & important parsing #273

## 0.45.3

### Patch Changes

- 3cf3867: fix `bg-size-[…]`, `bg-position-[…]` arbitrary value parsing

## 0.45.2

### Patch Changes

- d28e982: add `background-image` arbitrary value parsing
- 3c0243b: fix gradient step parsing
- 1ba2585: bump minimum rust version to 1.88
- 3c0243b: prevent panicing in font weight parsing

## 0.45.1

### Patch Changes

- 97ba495: fix `rounded` parsing

## 0.45.0

### Minor Changes

- 702c419: add tailwind parser
- 702c419: support `inline`/`block` for padding/margin/inset/border-width

## 0.44.0

### Minor Changes

- 368fc1c: Support `textWrap`, `textWrapMode`, `whiteSpace`, `whiteSpaceCollapse` properties

  **BREAKING CHANGE: by default text will collapse instead of preserve**, use `whiteSpace: pre;` to get the same behavior

## 0.43.1

## 0.43.0

## 0.42.0

### Minor Changes

- 44368b8: remove all Mutex/RwLock uses
- 44368b8: replace noise-v1 to use lighter hash function, only `opacity()` & `seed()` is supported

## 0.41.0

### Patch Changes

- 8318812: fix `PositionComponent` should be untagged

## 0.40.2

### Patch Changes

- 21a9988: add `word-break: break-word` as alias for `word-break: normal` + `overflow-wrap: anywhere`
- ddae1b5: fix `letter-spacing`, `word-spacing` should not divide by font size

## 0.40.1

### Patch Changes

- 8751a1b: fix fetch tasks collecting being overwritten

## 0.40.0

### Minor Changes

- ae7062f: support `clip-path`, `clip-rule`

### Patch Changes

- ae7062f: fix inline content not being clipped by overflow constraints

## 0.39.0

### Minor Changes

- 71ae4a5: use `data-url` crate, **remove `image_data_uri` feature**

### Patch Changes

- 71ae4a5: parallelize background image layers rendering

## 0.38.1

### Patch Changes

- 88a56ed: use faster noise crate `fastnoiselite`
- 88a56ed: use `crossbeam-channel`

## 0.38.0

### Minor Changes

- 7245e49: Add `FetchTask` for resources need to be fetch externally.

## 0.37.0

### Minor Changes

- 92f4dd8: support `opacity` property
- e6a1c39: refactor internal image/text measuring to match browser overflow behavior
- 0dfb76b: support overflow `hidden`, `visible`

## 0.36.2

### Patch Changes

- 568f76f: fix box shadow not being parsed

## 0.36.1

## 0.36.0

### Minor Changes

- 95715d0: support `filter` on images (except `blur()` and `drop-shadow()`)

## 0.35.2

### Patch Changes

- cac5444: remove glyph cache

## 0.35.1

## 0.35.0

### Minor Changes

- 264fa71: implement inline layout
- 264fa71: make all nodes' `style` field optional

### Patch Changes

- 12a2d3f: fix `aspect-ratio`, `flex-grow` numberic value parsing

## 0.34.0

### Minor Changes

- c06cdce: support `currentColor` keyword

### Patch Changes

- 7c402d8: setup npm trusted publisher

## 0.33.1

## 0.33.0

### Minor Changes

- 98755a7: **drop support for `debug` field, replace with `draw_debug_border` option in rendering functions**
- 5f15925: support `flex` shorthand property
- aa965bd: support `translate`, `rotate`, `scale` property
- 656be8d: support custom ellipsis character for `line-clamp`, `text-overflow`

### Patch Changes

- a9f3999: fix border width on image node that caused offset to be applied twice
