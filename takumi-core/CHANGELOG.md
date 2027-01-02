## takumi-core@0.46.0

### Render CSS animations, video, and contact sheets from the CLI

`takumi` now renders CSS `@keyframes` animations directly to `.gif`, `.apng`, and animated `.webp` (when timeline flags such as `--fps` are passed), encodes `.mp4`, `.webm`, and `.mov` through `ffmpeg`, samples any moment with `--at`, and builds labeled contact sheets with `--sheet`.

Still images and PDFs now default to the end of finite CSS animations so fade-in pages appear settled. Pass `--at 0s` to preserve the previous `0ms` frame:

```sh
# Before (rendered at 0ms)
takumi card.html -o card.png

# After (default settles finite animations; pass --at 0s for 0ms)
takumi card.html -o card.png --at 0s
```

### PNG rendering on Alpine Linux is up to 1.9 times as fast

On musl Linux, a renderer with the default cache budget or a larger one keeps the large buffers of a PNG render for the next one, for images up to 2.8 megapixels. With four cores, Alpine draws 2,200 images per second instead of 1,200. Use one renderer for all requests to get this.

### Lossless WebP encodes photos and gradients several times faster

Cards with photos or gradients now export to lossless WebP much faster. On one thread, a 1200x630 card with a photo encodes 7 to 9 times as fast and a gradient card 4 times as fast, with files up to 2% larger. In WebAssembly, a whole card with a photo renders 1.6 to 1.9 times as fast. Flat cards keep their bytes.

### Add bleed to printed pages

Set `@page { bleed: 3mm }` to print 3 mm beyond each edge. The PDF records the finished size in TrimBox and the extent of the bleed in BleedBox. Page backgrounds paint to the bleed edge.

### Large pages with utility classes resolve styles four times as fast

A page whose stylesheet registers many `@property` rules, as Tailwind CSS v4 writes them, no longer copies a custom property whose value stays the same. The style tree of a large page takes 97 ms instead of 388 ms. The output does not change.

### Print crop marks and registration crosses

Use `@page { marks: crop cross }` to draw both sets of marks outside the bleed. Crop marks give the page a 6 pt bleed unless you set a different length.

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

### Images drawn once no longer fill the cache

A server that draws a new photo for every request kept them all until the cache was full. Images nobody has drawn again now share an eighth of `maxBytes`, except for the newest one and images under 64 KiB. In a test with a new photo each time, peak memory went from 164 MB to 52 MB. Images that return stay in the cache as before.

### PNG images encode almost three times as fast

On eight 1200x630 cards, encoding PNG takes 26 ms instead of 70 ms on one native core, and 24 ms instead of 41 ms in WebAssembly. Pixels stay the same and files are about 1% smaller. Animated PNGs that mix flat and detailed frames get up to 15% smaller. The bytes of PNG files change, also inside SVG output, and a GIF can list its colors in another order.

### Large pages render up to twice as fast from the CLI

`takumi` keeps the styles it computed while finding fonts and images, and lays out a page once for a PNG, JPEG, WebP, SVG, or `takumi paint`. A large page takes 0.9 s instead of 2.1 s. The output does not change.

### Add `takumi css` command to inspect supported CSS directly from the engine

`takumi css` lists every supported CSS property, at-rule, selector, unit, and function directly from `takumi-core`'s own style tables, answers single-property and prefix queries (`takumi css box-shadow`, `takumi css grid`, `takumi css backdrop-blur`), and emits structured JSON with `--json`.

```sh
takumi css box-shadow
takumi css --json
```

Unsupported-property warnings in the CLI now point to `takumi css <name>` and name the nearest supported property when one is known. Rust users can read the same catalog through `takumi-core`'s opt-in `css-catalog` feature.

### The WebAssembly downloads are smaller

The image module is 4.4 KB smaller after gzip and the PDF module 2.4 KB smaller. Renders take the same time and look the same. Warnings now print invisible Unicode characters as they are.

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

### Accept CSS lengths for PDF margins, page sizes, and viewports

`margin`, `size`, and `viewport` now accept CSS length strings such as `"2cm"`, `"1cm 2cm"`, `"letter landscape"`, `"210mm 297mm"`, and `{ width: "80mm" }` alongside numbers in CSS px.

```ts
// Before
await render(report, { margin: 76, size: { width: 794, height: 1123 } });

// After
await render(report, { margin: "2cm", size: "210mm 297mm" });
await render(receipt, { viewport: { width: "80mm" } });
```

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

### The first image on a cold Worker takes 11% less CPU

The engine has less code to compile before it can draw. The first 1200×630 card in `workerd` went from 87 ms to 77 ms of CPU.

## takumi-core@0.45.0

### `text-box` trims the space above and below text

```jsx
<div style={{ padding: 16, textBox: "trim-both cap alphabetic" }}>Buy now</div>
```

With `textBox` on a button or a title, its text is measured from the cap height of the first line to the baseline of the last. Equal padding then looks equal above and below the label. `text-box-trim` and `text-box-edge` work on their own too.

### Repeated paragraphs render faster

Takumi can reuse the glyphs and positions of a whole paragraph when the text and font settings match. Longer paragraphs take up more of the font’s existing shaping budget.

### Long tables render faster

Rows with the same styles and structure share their layout work, and equal text in a column is measured once. A PDF of a 2,000-row table takes about 6% less time on native and 8% less in WebAssembly.

### Cards with matching shadows render faster

Takumi reuses blurred shadow masks when cards have the same coverage, blur and crop. It keeps a mask when the same shadow comes twice in a row.

## takumi-core@0.44.4

### Column flex layout includes table captions

In a column flexbox, a table with `flex: 0 0 90px` and a 10px caption takes 100px in the main axis. The caption no longer takes space away from the grid.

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

## takumi-core@0.44.3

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

## takumi-core@0.44.2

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

## takumi-core@0.44.1

### Large tables with collapsed borders take less memory

A large table with `border-collapse: collapse` now stores only the parts of its border grid that it uses.

### Grid items that span many fixed rows or columns are placed faster

A grid with thousands of items at fixed rows or columns now takes much less time to place them.

### Tables with short text in each cell render faster

Large tables take less time to render when the text in each cell fits on one line. Column widths still account for every row.

### Long unbroken text in narrow columns takes less time

Text with thousands of letters and no space now shapes the start of each line once, also where it holds soft hyphens.

### Long tagged PDFs take less time to write

With the `rayon` feature enabled, the tags and other objects of a long PDF are now compressed on several threads. Without it, and in WebAssembly, they still use one. Text that continues on the same line shares one text object, which makes tables slightly smaller.

A PDF shows the same pages, text and tags as before, but its bytes differ from those of earlier versions. Update any stored checksums of rendered PDFs.

### Many CSS counters take less time and memory

Elements that change the same counters now share one list of the changes.

### Table cells that span thousands of rows take less work

Table layout no longer adds up the rows again for each cell that spans them.

## takumi-core@0.44.0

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

### Floats that move across pages lay out faster

PDF layout now does less work for the lines beside floats that moved to a later page.

### An `inline-flex` box inside a flex item keeps its height

A line that holds an `inline-flex` box with a flex child now sits on the baseline of that child's first line. In a flex item such a line was too tall. With 16px Geist it shrinks from 26px to 21px, the height it already has in a block. A table row with baseline-aligned cells can grow by 5px. PDF pages can break at other places.

### Clip paths count toward the paint limit in PDFs

A PDF writes a `clip-path` path again for every element it clips, so each copy now counts toward the paint commands of the document. Past the limit the clipped content is left out and the render reports a warning.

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

### `SvgImageData::Encoded` holds an `EncodedBitmap`

In the `takumi-core` crate, `SvgImageData::Encoded` now holds the format and size of an embedded picture together with its file. Read the file with `bytes()`.

Before

```rust
if let SvgImageData::Encoded(bytes) = data {
    read(bytes.as_slice());
}
```

After

```rust
if let SvgImageData::Encoded(image) = data {
    read(image.bytes());
}
```

### Long documents warn when drawings reach a limit

Text and SVG drawings share four million paint commands per document. Each use counts, even when the drawing comes from the cache. The renderer skips work that exceeds the limit and reports a warning.

### `RenderNeeds` says whether another font file can follow

In Rust, the new `RenderNeeds::more_font_files` field says whether a pending lookup can reach another file, including one from a later font family.

### Flex and grid layouts take less work

Flex and grid layout now measure only the sizes that are used and reuse more of their results.

### Boxes that share a path resolve it once

Boxes of the same style and size share the shape of their `clip-path`, and boxes that move along the same `path()` with `offset-path` measure it once. This takes less time and memory.

In `takumi-core`, `ClipKind::Shape` and `ClipKind::ClipPath` hold an `Arc<FillShape>`, and `ClipKind::shape` returns the region of either kind.

## takumi-core@0.43.0

### Detailed color fonts keep their colors

A PDF or SVG may now draw 67,108,864 path commands of color glyphs, four times as many as before. A PDF that used many different letters of a detailed color font, such as Bitcount Grid Single Ink, drew the later ones in the text color. Text that goes past a color glyph limit now reports a warning.

In the `takumi-core` crate, `ColorGlyph::record` takes the `Warnings` it reports to.

### Migration

```diff
-ColorGlyph::record(&font, location, glyph, &budget)
+let warnings = Warnings::empty();
+ColorGlyph::record(&font, location, glyph, &budget, &warnings)
```

## takumi-core@0.42.0

### Look up inline boxes directly

Layouts with images, floats or blocks inside a line can find each box from its position in the render tree. They no longer build a table of paths to every box on the line.

### Many fonts register quickly

Registering a font no longer copies the fonts a renderer already holds. Renders that list many fonts finish sooner and take less memory. A render that runs while a font is added keeps the fonts it started with.

### Photos take less time to save as lossless WebP

Native builds skip redundant searches when encoding photos. Cards with repeated patterns can also produce smaller files. The encoded bytes change, but the decoded pixels stay the same.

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

### HTML with many comments before its content parses faster

White space between comments at the start of a source was removed one piece at a time, each moving all the rest. It is now removed at once.

### Pages with progressive JPEGs render faster

Pages with progressive JPEGs render faster, especially when a large photo appears as a thumbnail. Those thumbnails also use less memory.

### Smaller WebAssembly files

Browsers and edge functions download less:

| Package           | Before, with Brotli | After    |
| ----------------- | ------------------- | -------- |
| `@takumi-rs/wasm` | 1,425 KB            | 1,184 KB |
| `takumi-pdf`      | 1,531 KB            | 1,236 KB |
| `takumi-paint`    | 1,078 KB            | 998 KB   |

### Animated text strokes stop at zero width

When an easing curve overshoots, Takumi now clamps negative `-webkit-text-stroke-width` values to `0px`.

### An empty `src` in an HTML string gives a warning

`<img src="">` in an HTML string used to leave out the image without a word. It now logs the warning a node tree already got: "left out the image of an `<img>`, since its `src` is empty." An `<img>` without a `src` stays silent.

The selector `img[src]` now matches such an image too, as in a browser. Its size does not change.

### HTML end tags parse faster

The parser now keeps count of the open element names, so it reads end tags faster.

### PDFs accept more fonts and use less memory

These fonts now work in a PDF. Before, the render failed.

- CFF fonts that use `div`, `dotsection` or arithmetic, or that draw an accented letter with `endchar`
- Fonts whose `post` table names fewer glyphs than the font has
- Fonts whose `hhea` table counts more or fewer advances than `hmtx` has
- Fonts with a record in the `name` table that points outside it, which the PDF leaves out

Interlaced grayscale and palette PNG images keep their bit depth in a PDF. They take less memory, and palette images make a smaller file.

### Tailwind classes come from Tailwind's own compiler

`tw` now reads its classes from tables that Tailwind 4.3.5 generates, so a class sets what Tailwind sets. These work for the first time:

- `rounded-t`, `rounded-tl` and the other corners without a size, and `rounded-s-full`.
- `border-bs-*`, `border-be-*`, `inset-s-*`, `inset-e-*`, `inset-bs-*` and `inset-be-*`.
- `max-w-screen-lg`, `max-h-lh`, `mask-conic-*` and `bg-origin-content`.

A few classes that Tailwind does not have, or reads another way, now follow Tailwind:

| Class                                                  | Now                                                            |
| ------------------------------------------------------ | -------------------------------------------------------------- |
| `font-700`                                             | Ignored. Write `font-[700]` or `font-bold`.                    |
| `flex-basis-4`                                         | Ignored. Write `basis-4`.                                      |
| `basis-min`, `basis-max`, `basis-fit`, `basis-content` | Ignored. Write `basis-[min-content]`.                          |
| `bg-round`, `bg-space`                                 | Ignored. Write `bg-repeat-round` or `bg-repeat-space`.         |
| `aspect-2`                                             | Ignored. Write `aspect-2/1`.                                   |
| `flex-1/2`                                             | Sets a basis of 50% and no longer a grow factor of 0.5.        |
| `auto-cols-fr`, `auto-rows-fr`                         | `minmax(0, 1fr)`, so a track can be narrower than its content. |
| `text-[center]`, `border-[solid]`                      | Ignored. Write `text-center` or `border-solid`.                |

```tsx
<div tw="flex">
  <div tw="flex-1/2 font-700">…</div>
</div>

// Before
// The child grew by half of the free space.

// After: a basis of half the row, and the weight written as Tailwind has it
<div tw="flex">
  <div tw="flex-1/2 font-[700]">…</div>
</div>
```

### Color fonts take less memory

The layers of a color glyph share their shapes instead of keeping a copy each. A font collection that lists a font twice registers it once.

A color glyph that needs more than 1,048,576 path commands, and any color glyph after a PDF or SVG has drawn 16,777,216 of them, is drawn without its color layers.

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

### CSS rule objects can nest up to 75 levels

The outermost rule counts as the first level. Each rule in `rules` and each keyframe in `steps` counts as one more. Deeper objects now return an error that names the limit.

### Renderers count more of what they keep in memory

A server rendering many different stylesheets, Tailwind classes or SVGs could use much more memory than `cacheStats()` reported. The cache now counts the parsed rules, indexes and drawing data it keeps. It can evict older entries sooner at the same `maxBytes` setting.

Registered fonts and fonts in use no longer take space away from cached images and glyphs. `cacheStats()` still includes those fonts, so the total can exceed `maxBytes`. A single image can now use the full cache budget.

### Blurs draw faster on CPUs with AVX2 or AVX-512

Shadows and `filter: blur()` now use the wider vectors of the CPU they run on. The pixels do not change.

### Fonts leave memory after documents with `@font-face`

A font you unregister, or that a render listed in `fonts`, no longer stays in the cache because an earlier document had an `@font-face` rule with `local()` or a `url()` that had not loaded.

### Animations with many keyframes render faster

Rendering a still image from a long CSS animation now takes less time.

### A picture that draws too many pixels fails

A render now ends with the error "The picture draws too many pixels" when the layers, patterns and filters of an SVG, or the CSS filters of a page, draw more than about 2.1 billion pixels. Such a picture used to keep the render running.

CSS filters can run over a whole 1200 × 630 card about 2,800 times before that.

### Long GIF, APNG and WebP animations render faster

Rendering a video or an animation from a GIF, APNG or animated WebP with many frames no longer slows down as the image plays. Each frame is now drawn on top of the one before it, where every frame used to start over from the first. An animated image takes more of the cache's `maxBytes`, for the canvases kept between frames.

### A WebP image whose size disagrees with its canvas is refused in WebAssembly

The WebAssembly packages drew a still WebP image at the wrong size when the file declared one canvas size and held a picture of another. They now report an error for it, as the native packages already did.

### Long documents with `:has()` use less memory

Takumi uses less memory when many elements match rules that contain `:has()`.

### Emoji fonts take less memory

Fonts that store their emoji as pictures, such as Noto Color Emoji, keep each emoji at the size it is drawn instead of its full size. An emoji whose picture is damaged still draws its outline, in a PDF now in the color of the text.

### Subgrids with named lines lay out faster

Grids with many named lines and subgrids now take less time and memory to lay out.

### CSS rule objects are one `CssRule` type

`takumi-core` now has one `CssRule` for every rule written as an object. It replaces `StyleRule`, `AnimationRule`, `AnimationStep`, `MediaRule`, `SupportsRule` and `LayerRule`. The objects you pass as `css` from JavaScript stay the same.

A `CssRule` comes from deserializing a `CssSource`. It has no public constructor, and it does not tell its kind, selector or query. `StyleDeclarationBlock::has_important()` replaces the `importance` field and `DeclarationImportance`.

### Migration

```diff
- let rule: StyleRule = serde_json::from_value(value)?;
+ let source: CssSource = serde_json::from_value(value)?;

- !matches!(source, CssSource::Text(_))
+ matches!(source, CssSource::Rule(_))

- !block.importance.is_empty()
+ block.has_important()
```

### Count the gradient stops an SVG paints

An SVG image may paint 4,000,000 path commands, dashes and drawing steps before it draws nothing. The stops of a gradient now count too, once for each fill or stroke that paints with it.

### Very long unbroken text can break at other places

In a run of more than 4,096 characters without a safe place to break, lines can now break differently with some fonts. Long text of this kind also wraps faster.

### Repeated font families take less time to resolve

Documents that list the same family several times in `font-family` now lay out faster.

### A nesting limit in WebAssembly, and `@supports not not`

In WebAssembly a tree nested more than 192 levels deep now returns an error.

`@supports not not (...)` is now invalid, as in browsers, so its rules no longer apply.

### More Tailwind values in brackets work

The CSS property now decides what a value in brackets means, as `border-[3px]` is a width and `border-[red]` a colour. These drew nothing before or drew the wrong thing:

- `ring-[3]` is 3px wide, and so is `inset-ring-[3]`.
- `drop-shadow-lg/50` draws the shadow at half its opacity.
- `mask-l-from-[currentColor]` and its other sides take the text colour.

A class with more than 16 `not-`, `group-`, `peer-`, `has-` or `in-` prefixes in one variant is ignored.

`auto` is no longer a position in `background-position`, `mask-position`, `object-position` and `transform-origin`. The declaration is ignored, as in Chrome.

```css
/* Before: centred across */
background-position: auto 50px;

/* Write */
background-position: center 50px;
```

### Size the list of inline items from the box contents

Layout reserves room for the block’s text, marker and child boxes as it starts collecting inline items. Short table cells can keep their text for layout with less unused space.

### Lossless WebP files take less time to write

Native builds now write a 1200 × 630 card as lossless WebP in about half the time that 2.24.2 took. The pixels stay the same and the bytes of the file change, so compare decoded pixels when you test across versions.

### GIF images load faster

Pages with GIFs spend less time decoding images, especially animations with large areas of solid color. The `gif` and `weezl` crates are no longer dependencies.

### Deeply nested CSS rules have a size limit

A nested rule whose selector grows past 16,384 parts once every `&` is filled in now counts as invalid CSS. Stylesheets written by hand stay far below that.

### Collect warnings from one render with `onWarning`

Pass `onWarning` to a render or `ImageResponse` to receive each warning as a `TakumiWarning` with a code and a message. Concurrent renders each get their own warnings. Omit the callback to keep using `console.warn`.

```ts
import { render, type TakumiWarning } from "takumi-js";

const html = '<div style="colr: red">Hello</div>';

// Before
await render(html);

// After
const warnings: TakumiWarning[] = [];
await render(html, { onWarning: (warning) => warnings.push(warning) });
// warnings[0]?.code is "unsupported-css"
```

### Migration

`RenderOptions::warnings` in the Rust backends holds the warnings of one document. The entry points keep their signatures. Clones of a `Warnings` share one list, so keep one before the render takes the options.

```rust
let warnings = options.document.warnings.clone();
let pdf = takumi_pdf::render(options)?;
for warning in warnings.take() {
  eprintln!("{warning}");
}
```

`render_animation`, `write_animation` and `parse_html` take a list as their last argument. A standalone `BoxStyle` owns a fresh list. Call `context.resources.warnings().take()` to read it or pass an existing list with `.warnings(warnings.clone())`.

For an animated image, replace `frame_at_time_covering(time, width, height, scaling)` with `sample(time, width, height, scaling, None, warnings).0`. The second tuple item gives the time of the next frame.

### SVG markers, nested clips and `context-fill` draw as in Chrome

SVG files that use these features can now look different, both as images and inline:

- Markers on a closed path turn halfway between its last and its first segment, and both the first and the last vertex get theirs.
- A `clipPath` clipped by another one follows its own `clip-rule`.
- `context-fill` and `context-stroke` place gradients correctly in nested `use` elements, in markers and in a `symbol`.
- A `use` of a `symbol` applies its `x` and `y` before its `clip-path` and `filter`.
- An element drawn by `feImage` no longer takes `context-fill` from the filtered element.

### Documents render faster and take less memory

Selector matching, counters, custom properties, grid placement, SVG filters and references, gradients, shape filling, outlines, PNG palettes, PDF output, blurs and image decoding now take less time or memory in many documents.

### Read the page count and element positions of a PDF

`onLayout` runs once after a render with `pageCount` and `rects`. For each visible fragment of an element with an `id`, you get a rectangle in points from the top left of the page. A wrapped span has one rectangle per line. A block without width or height marks its position with a zero-size rectangle. Takumi omits the page bands you set with the `header` and `footer` options and any `position: fixed` boxes that repeat on every page. HTML `<header>` and `<footer>` elements have rectangles, as do fixed boxes in a `viewport` render. In Rust, `render_document` returns the bytes, `page_count` and `rects` together.

```ts
// Before
const pdf = await render(invoice);

// After
const pdf = await render(invoice, {
  onLayout({ pageCount, rects }) {
    const total = rects.find((rect) => rect.id === "total");
    console.log(pageCount, total?.page);
  },
});
```

### Generated `content` text is limited to 2 MiB

All `content` values of a document can generate at most 2 MiB of text together, and what goes past that is left out with a warning.

### The `all` property uses less memory

Stylesheets that use `all: unset` or other CSS-wide keywords on `all` now take less memory to parse.

### `Path::stroke` returns sooner for extremely wide strokes

`Path::stroke` could take over a minute for a dashed curve with a width near the largest `f32`. It now stops splitting the curve at the same depth as [Skia](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkStroke.cpp).

### Selectors have a combinator limit

A selector with more combinators than a tree may have levels (192 in WebAssembly, 512 elsewhere) is left out with a warning. The other selectors of its list still apply.

### Measure text widths as lines break

Layout now measures each line as it breaks. Only lines with floats need to keep their widths for a later pass.

### Keep grid tracks and table borders with the fragment that uses them

When a parent tries more than one grid size, absolutely positioned children now use the tracks and grid lines of the chosen size. Painting a table reads its borders from that same fragment and no longer copies them into a second table.

### Every Tailwind class keeps its own rules

Each class in a `tw` attribute gets the declarations it names.

### Long wavy underlines render faster

A wavy underline that reaches far past the page now costs about what its visible part costs.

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

### More grids and tables render

Grids with very large track sizes, long lists of Tailwind variants and tables with empty percentage rows now render instead of returning an error.

### Nested HTML lists keep the surrounding line spacing

Lists inside another list no longer add a blank line above and below. Nested bullets change from discs to circles and then squares. Your CSS still controls margins and markers.

```html
<ol>
  <li>
    First
    <ul>
      <li>Detail</li>
    </ul>
  </li>
</ol>
<!-- Before: a disc and an extra 1em margin above the inner list. -->
<!-- After: a circle and no extra margin. -->
```

### WebAssembly renderers keep a smaller cache by default

The default `cache.maxBytes` drops from 128 MiB to 32 MiB per WebAssembly renderer. This leaves more memory for drawing on workers with limited memory. If you reuse many large images or fonts, the renderer may have to load them again sooner. Native renderers still default to 128 MiB. Your own `cache.maxBytes` setting still takes precedence.

### JPEG files take about 30% less time than in 2.24.2

A photo takes 30% less time to render to JPEG at quality 75, with files 2% smaller. In Rust, an application built for size now keeps the encoders at full speed.

### A deeply nested `calc()` no longer overrides a valid width

If a `calc()` expression without variables nests more than 75 levels deep, Takumi ignores the declaration and lists it in `ignoredDeclarations`. For example, a preceding `width: 10px` now stays at 10px instead of reverting to `auto`.

### WOFF2 fonts need a standard Brotli window

A WOFF2 font compressed with Brotli's large window extension now fails to load. The extension is not part of the Brotli format that WOFF2 uses.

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

### Nested `@scope` rules match faster

Pages that nest CSS scopes several levels deep now render faster.

### Animations are limited to 1,048,576 frames

An animation of more than 1,048,576 frames now returns an error that names the count, and a long one starts to encode at once.

### A lower limit for nested tables in WebAssembly

In WebAssembly, tables nested more than about 64 levels now return the "too deep" error, and other boxes keep the limit of 192 levels. Native renders use a stack of 16 MiB (`RENDER_STACK_SIZE`), and in Node.js a render returns an error when its render workers cannot start.

### Repeated GIF, APNG and WebP animations render faster

Drawing the same frame at the same size in several places now takes less time.

### Wrapped tabs lay out faster

Text with many tabs that wraps over several lines now lays out faster.

### White space in SVG filter attributes survives

`renderSvg` wrote a tab or a line break in an attribute of a referenced filter as it is, and an XML reader turned it into a space. The output now writes them as character references, so the names of filter results stay the same.

### Share fonts across text boxes

Paragraphs and table cells that use the same font can reuse it across a render. Text with different spacing, language or font features still shapes separately.

### SVG stroke dashes count toward the painted command budget

An SVG whose stroke dashes go over the budget for painted commands now stops drawing there.

### Generated images sit in the line like any other image

An image from `content: url()` lays out and paints as an `<img>` in the same place would.
`takumi-core` no longer has `ReplacedInlineBox`, `VisualInlineBox`, `InlineBoxKind`, `MeasuredInlineBox` or `PaintedInline::inline_boxes`.

Measuring a render no longer lists an absolutely positioned box among text a second time, with no size.

### Wide dashed lines with round caps render faster

A dashed line much wider than the picture no longer draws the detail of round caps that lie outside it.

### Read finished layouts directly

Painting an image and drawing a PDF page now read the same geometry that layout committed. Finishing a document no longer copies every box into a second output array.

### Baseline-aligned subgrids render

A baseline-aligned subgrid whose items span implicit tracks now renders instead of returning an error.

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

### Reading keyframes and node attributes can use less memory

Rust callers can deserialize keyframes and node attributes with less memory when a deserializer overestimates their length.

### JSX sends less data for repeated elements

When the bindings send a node tree as JSON, each built-in preset travels as its tag name. A table with hundreds of cells sends `"td"` for each cell instead of repeating the same declarations. `fromJsx` still returns the declarations, and custom presets keep their values.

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

### An entity that an SVG image declares keeps its own meaning

An SVG image can declare an entity in its document type, such as `<!ENTITY sol "x">`. When HTML knows the same name, the renderer put in the character of HTML, also in the address of a font. Such a reference now stays as written.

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

### Long lists take less time to prepare

Documents with many different emoji, missing characters or font families, and a `<select multiple>` with many options, are prepared faster. Downloads that arrive in many small pieces use less memory. The resource cache now counts the bookkeeping of each small image towards its limit.

### WebP and GIF size limits cover every frame

A WebP file that declares a width or height above 16,384 pixels now counts as too large. The format cannot hold a picture of that size. In a GIF, a frame larger than the picture itself now counts with all its pixels, so an animation made of such frames may end earlier.

```ts
// `wide.webp` declares 20,000 × 10 pixels.
await render(<img src="wide.webp" />);

// Before
// The file is decoded.

// After
// image dimensions 20000x10 exceed the decode budget
```

### `:has(:scope …)` answers for its own `@scope` root

Under an `@scope` rule with several roots, a `:has()` around `:scope` no longer reuses the answer of another root.

### A document asks for the font URLs it names

When two URLs gave the same font file, a document that names one of them was also reported to need the other. `prepare` then checked and fetched an address that is not in the document. It now asks for the URL in its own `@font-face` rule.

### `display: contents` text wraps by its own `white-space`

Text of a `display: contents` element now wraps by its own `white-space`.

### An address in a `var()` fallback keeps its `/*`

`var(--image, url(https://example.com/a.png/*b))` lost everything from `/*` on, because an unquoted address was read as if a comment began in it. The fallback is now read with the CSS tokenizer.

### Shadows and outlines ignore percentages, as Chrome does

`box-shadow`, `text-shadow`, `drop-shadow()` and `outline-offset` now ignore a declaration with a percentage or `auto`. Before, `box-shadow: 10% 10% red` drew a shadow at a tenth of the box. `StyleSheet::parse`, which refuses a sheet with an invalid declaration, returns an error for one.

```css
/* Before: drawn. After: ignored, as in Chrome. */
box-shadow: 10% 10% red;

/* A length works as before. */
box-shadow: 12px 12px red;
```

### The first HTML document renders sooner

The built-in styles of an HTML element are now read when a document first uses that element. A process used to read the styles of every element before its first render.

### The background of `<body>` covers the whole picture

The background of `<html>` now covers the whole image. If `<html>` has no background, Takumi uses the background of `<body>` unless either element has CSS containment. It used to stop at the element's box, so a `<body>` with a margin, rounded corners, or little content left the rest of the image transparent.

In a paged PDF it covers the area inside the margins of every page. A gradient or an image takes its size and position from the box of `<html>` and repeats from there.

Node trees and JSX without `<html>` or `<body>` render as before.

If you draw a scene with `takumi-core` yourself, handle the new `ChunkPart::Canvas`, which paints this background. `BoxPainter::of_canvas` prepares it.

### A reused SVG image warns once

An SVG image that a page uses many times now gives each of its warnings once.

### Less memory for line breaks and background images

Takumi makes fewer allocations when it wraps text and draws tiled backgrounds. The rendered pixels stay the same.

### SVG output keeps only the filter attributes that draw something

For a `filter: url(data:image/svg+xml,…)`, `renderSvg` now writes the attributes that the filter reads. An `xlink:href` on `<feImage>` becomes `href`, which an XML reader accepts.

### More Tailwind classes work

These classes were ignored with a warning and now do what Tailwind does.

- **Spacing between children:** `space-x-*`, `space-y-*`, `divide-x-*`, `divide-y-*`, `divide-dashed`, `divide-gray-200` and their `-reverse` forms.
- **Position and alignment:** `z-*`, `order-*`, `start-*`, `end-*`, `float-*`, `clear-*`, `place-content-*`, `place-items-*`, `place-self-*`, and `-safe` alignments such as `items-center-safe`.
- **Tables and page breaks:** `table`, `table-row`, `table-cell`, `table-fixed`, `border-collapse`, `border-separate`, `border-spacing-*`, `caption-*`, `break-before-*`, `break-after-*`, `break-inside-*` and `box-decoration-*`.
- **Text:** `tabular-nums` and the other number styles, `indent-*`, `underline-offset-*`, `break-words`, `hyphens-*` and `max-w-prose`.
- **Shape:** `skew-*`, `bg-gradient-to-*`, `border-s-*`, `border-e-*`, `rounded-s-*`, `rounded-ss-*` and the other corners by text direction, and negative `outline-offset-*`.
- **Visibility:** `sr-only` and `not-sr-only`.

In `tw`, `border-dashed` and the other border styles no longer draw a side that has no width. `border-b-2 border-dashed` draws the bottom only.

`justify-*`, `items-*`, `self-*`, `content-*` and `justify-self-*` with `start` or `end` now follow a reversed container, as in Tailwind.

```tsx
<div tw="flex flex-row-reverse justify-start">…</div>

// Before
// The children sat on the left.

// After
// The children sit on the right, where the reversed row starts.
```

### An SVG image draws with the font its `@font-face` rule loaded

An SVG image whose own `<style>` loads a font kept the picture of an earlier render when the same URL gave another font file later. The picture now depends on the files that `@font-face` rules read.

### Tailwind variants can match attributes, children, and siblings

In `tw`, use `*:` for direct children and `**:` for all descendants. The `aria-*`, `data-*`, and form variants read the attributes in your input. You can also match a parent with `has-*`, an ancestor with `in-*` or `group-*`, and an earlier sibling with `peer-*`.

```tsx
<div tw="group" data-state="open">
  <span tw="group-data-[state=open]:text-blue-600">Open</span>
</div>

// Before
// The label kept its inherited color.

// After
// The label is blue.
```

### Gradient lists of different lengths switch at the middle

An animation between two `background-image` lists of different length that hold a gradient now switches from one to the other at the middle, as Chrome does. It used to blend them by repeating both lists.

### Pages with JPEG photos render faster

Baseline JPEGs, the kind most cameras and tools write, now decode faster. A page that shows a photo at 1920 × 1280 renders in about 20% less time in the native build. At full resolution, the decoded pixels are unchanged. Progressive JPEGs take about as long as before at full resolution.

When a page displays a large JPEG at a small size, Takumi now decodes a smaller image before resizing it. This saves time and memory for both baseline and progressive JPEGs. Fine details in thumbnails may look slightly different.

### HTML attributes parse faster

Past the first few attributes of an element, the parser now looks a name up in a set.

### A shared cache finds entries by 128-bit keys

A shared cache now finds images, stylesheets, fonts and glyphs by a longer key that each process makes for itself. For images and Tailwind classes it also compares the content it holds with the content you passed. Your output stays the same.

`FontResource::id()` now differs from one process to the next, so do not store it. When an optional font passed as bytes fails to load, the warning gives its size instead of an internal key.

### Share line breaks across layout passes

Measuring and wrapping the same text now share one allocation for its break positions. Layout creates a shaper only when a line break requires new glyphs.

### Index children only for boxes that span pages

A document with many short table rows now builds a child index only for the boxes that actually break or repeat. Both streamed and finished pages paint from that index.

## takumi-core@0.41.2

### `text-fit` works with soft hyphens and with tables across pages

With `text-fit` and `letter-spacing` or `word-spacing`, the hyphen at a soft hyphen stayed small and touched the letter before it, and some words made the render fail. The hyphen now scales with its text and counts toward the width of the line.

A PDF could fail to render when a table inside a `text-fit` paragraph continued on another page. It now breaks as any other table does.

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

### A GIF without a width or height no longer stops the render

A GIF whose header gives a width or height of 0 is now treated as an image that failed to load, and the rest of the document renders.

### Right-to-left text can end in a hyphen and an ellipsis

A narrow paragraph with `line-clamp` now renders when it starts with a full-width space and the last visible line breaks at a soft hyphen.

### A `box-shadow` without a colour is drawn

`box-shadow: 8px 8px 0` drew nothing. It now uses the element's text colour, as browsers do. Write `transparent` to keep such a shadow hidden.

### Very thick or very enlarged curves render at once

A curved line millions of pixels thick or enlarged millions of times, such as a wavy underline or the border of a rounded box, could take minutes to render. It now renders at once. Curves at ordinary sizes are drawn as before.

### JPEG images decode in half the time in the WASM build

The WASM build decodes JPEG images about twice as fast and is smaller. Colors now match Chrome's, which moves a pixel by a few levels out of 255 in some images. A damaged JPEG draws the part that can be read, or reports that it failed to load.

### Pasted line separators no longer break a PDF

Text copied from a document or a CMS can hold U+2028 or U+2029, which nobody sees. A PDF failed with an error about a missing glyph, and an image drew an empty box. They now draw as a space, as in Chrome.

### The WebAssembly module is about 130 KB smaller

`@takumi-rs/wasm` and `takumi-pdf` now read WebP images with a decoder of Takumi's own, and `@takumi-rs/wasm` writes lossless WebP files with its own encoder. The files it writes stay byte for byte the same.

### Tables inside captions can span PDF pages

A PDF could fail to render when a table inside a `<caption>` continued onto another page. The nested table now breaks across pages the same way it does on its own.

### Inset shadows follow `corner-shape`

An inset `box-shadow` on a box with `corner-shape: bevel`, `scoop` or another shape was cut with round corners. Its inner edge now has the shape of the box.

A mask that uses `mask-composite` or `mask-clip` no longer prepares its layers twice.

### Newer font libraries

Fonts are read with `skrifa` 0.50 and shaped with `harfrust` 0.16. Text in a variable font with a non-default `font-stretch` can move by less than 0.1px.

### Repeated backgrounds and masks render faster

A repeating `background-image` or `mask-image` now draws only the tiles in view. The output is unchanged.

### Percentage margins work on floats and inline elements

A percentage `margin` on a float, an `inline-block`, or an image in a line was ignored. So was a percentage `margin` or `padding` on a `<span>`. Two columns of `float: left; width: 40%; margin-right: 10%` now have their gap.

- In right-to-left text, the left and right margins of an `inline-block` no longer swap.
- `text-indent: calc(1px - 100%)` is no longer ignored.
- With `unicode-bidi: plaintext`, a tab in a right-to-left paragraph no longer reverses the words around it.

### An SVG is recognised by its root element

An image was read as SVG when `<svg` appeared anywhere in it.

- A URL with `<svg` in its query, or an HTML page with an inline SVG, is no longer read as an SVG.
- An SVG with a long comment or doctype before its root now reaches PDF and SVG output as an SVG.
- An SVG that mentions `<svg` in a leading comment keeps its `currentColor` in PDF and SVG output.

Inside an SVG, `<image>` draws `image/x-png`, `image/apng` and `image/pjpeg` data URLs, and `systemLanguage="EN"` matches as `en` does.

## takumi-core@0.41.1

### Render a still stretch of an animation once

`write_animation` and `render_animation` now reuse a rendered frame until the scene can change. A scene with no animation renders once, and an animated image renders again when its next frame is due. The output is unchanged.

### Keep text around a `<br>` in one flex or grid item

Text with a `<br>` directly inside a flex or grid container split into separate items, which sat side by side instead of on two lines. It is now one item, as in browsers.

### Read animated PNGs faster

An animated PNG whose frames build on each other decodes in 16% to 20% less time.

### Read `aspect-ratio: auto <ratio>`

takumi dropped `aspect-ratio: auto 16 / 9` as invalid. It now reads it as browsers do: replaced content keeps its natural ratio, anything else takes the ratio, and the ratio sizes the content box even under `box-sizing: border-box`.

```css
img {
  aspect-ratio: auto 4 / 3;
} /* 4 / 3 until the image has a size of its own */
```

An animated `aspect-ratio` now moves by the logarithm of the ratio, as CSS defines, so it is halfway at `2` between `1` and `4`.

### Drop negative `flex-grow` and `flex-shrink`

A negative flex factor is invalid CSS. takumi now drops the declaration with a warning, as browsers do, in `flex-grow`, `flex-shrink`, the `flex` shorthand and the `grow-*` and `shrink-*` utilities. Before, it laid the item out with the negative value.

### Inline SVG with a filter now shows in SVG output

When SVG output embeds an inline `<svg>` as a `data:` image, the markup now declares its namespaces and is valid XML. Before, it had no `xmlns`, so browsers drew nothing.

### Place fallback accents from the drawn outline

When a font has no anchor data for an accent, Takumi now places the accent by measuring the same outline it draws. In a variable font, such an accent can move by a few font units.

### Round inner corners from the used `border-radius`

A `border-radius` too large for its box is scaled down to fit. takumi shrank the padding and content box corners from the radius as written, so when the corners differ, `background-clip`, border edges and content clipping could round them far more than the outer edge.

```css
/* On an 80px box the content box's top-left corner was 8px round, and is now 1px, as in browsers. */
.leaf {
  padding: 20px;
  border-radius: 50px 110px 80px 40px;
  background-clip: content-box;
}
```

### Phone photos are no longer drawn sideways

Takumi now applies the EXIF orientation of a JPEG, PNG or WebP image, as browsers do with the initial `image-orientation: from-image`. Before, it drew the pixels in the order the file stored them.

The natural size of a rotated image changes with it. A photo stored as 4032×3024 with a quarter-turn orientation now measures 3024×4032, so a box sized from the image lays out differently.

### CMYK and YCCK JPEGs draw in their own colors

A CMYK or YCCK JPEG now converts to RGB as Chrome converts it. Before, its black channel was read as alpha, so black turned transparent and other colors came out wrong.

### Read animated GIFs with colors past their color table

Some GIF writers mark transparent pixels with a color number their color table does not have. Every frame after the first of such a GIF came out broken. takumi now reads them as browsers do, and decodes GIFs faster.

### Paint flex and grid items in `order`

`order` moved flex and grid items but they still painted in document order, so an overlapping item could cover one that comes after it. Images, SVG and PDF now paint them in order-modified document order, as browsers do.

### Lay out text faster

Pages with a lot of text render faster in WebAssembly, most of all those with `text-align: justify` or `text-transform: capitalize`. The output is unchanged.

## takumi-core@0.41.0

### Spaces around a link or image URL are ignored

`<a href=" https://example.com">` now becomes a link in a PDF, and an `<img>` whose `src` starts or ends with a space or line break is now fetched. Browsers ignore this whitespace too. An image you pass in `images` still matches when its `src` carries the same whitespace.

### Draw blurs, shadows, and photos faster in WebAssembly

The compiler now vectorizes the pixel loops of the WebAssembly module, as it already did for native builds. Blurs take about a third of the time they did, box shadows a bit more than half, and a photo's PNG about three quarters. Pixels are unchanged, and the download grows by about 8 KB compressed.

### A text run's `lineHeight` reports the `line-height` you set

A run's `lineHeight` now gives the line height its box uses, so an exporter that rebuilds text boxes spaces lines as the layout did. Before, it gave the font's ascent plus descent, whatever `line-height` said.

```tsx
const tree = await paint(<h1 style={{ fontSize: 64, lineHeight: 1.2 }}>Title</h1>, { width: 800 });
// Before: run.lineHeight === 83, Geist's ascent plus descent at 64px
// After: run.lineHeight === 76.796875, 64px × 1.2
```

### A list item's marker stays on the page the item starts on

A list item that continued on another page had its bullet or number beside the first line of its last page. In a long document it could show on the first page and again on the last. It now shows once, beside the first line of the item.

### Georgian text stays readable under `text-transform: uppercase`

Text written only in Georgian capitals (Mtavruli) now draws with the ordinary letters, as mixed text already did. Few fonts have the capitals.

### Draw images, blurs, and filters faster

Drawing an opaque image at its own size takes 85% less time in the native binding, and enlarging a background image takes 35% less. SVG blurs, drop shadows, and rotated images are faster too. Every pixel stays the same.

### Integer attributes are read as a browser reads them

`<ol start="3.">`, `<li value="2px">`, and `<select size="3px">` now count as 3, 2, and 3. They were ignored.

### `translate()` and `skew()` work with one argument

`transform: translate(20px)` and `skew(20deg)` dropped the whole `transform`. The second argument is now zero when you leave it out, as in browsers.

```diff
  <div style="translate: 20px">
- moves 20px right and 20px down
+ moves 20px right
```

`translate: none` works too, and an animation from or to it moves smoothly instead of jumping halfway.

Animating a length into a percentage, such as `left: 0` to `left: 50%`, now ends each step where a browser does. The percentage was read against the viewport, and a device pixel ratio above 1 was applied twice.

### Warn about a `tw` class Takumi does not know

`tw="bg-bleu-600"` vanished without a word. Takumi now warns about it, once per render.

```diff
  <span tw="bg-bleu-600 text-white">New</span>
+ takumi: ignored the class `bg-bleu-600` in `tw="bg-bleu-600 text-white"` of a <span>, since takumi does not know it. Check its spelling.
```

It also covers a theme value nothing defines, such as `font-brnd`, and an unknown breakpoint, such as `tablte:flex`.

It stays quiet for `class`, for marker classes such as `group` and `peer`, for a class your style sheet names in a selector or an `@utility`, and for classes that only matter to a live page, such as `hover:underline`, `cursor-pointer`, and `transition`.

`--deny-warnings` now fails on a document with such a class.

### Size boxes by the cap height

`cap` is the height of a capital letter in the element's font, and `rcap` is the same for the root element. Use them to trim a line box or to match an icon to capitals.

```css
.icon {
  height: 1cap;
}
```

### Warn about a CSS value Takumi cannot read

`display: flexx` or `transform: skeww(3deg)` vanished without a word. Takumi now warns about it, in a style sheet, a `style` attribute, and a style object.

```diff
  <style>p { display: flexx }</style>
+ takumi: ignored `display: flexx` at line 1, column 5 of its style sheet or `style` attribute, since takumi cannot read the value. Check its spelling.
```

It stays quiet where the value has a fallback or was written for another engine:

- Another declaration of the property in the same rule or style object was accepted, such as `display: block; display: run-in`.
- The property or value has a vendor prefix, such as `width: -moz-fit-content`.
- A style sheet rule matches no element.
- A style object holds `false`, which `condition && value` leaves behind, or an empty string.

A style object's invalid value already warned, and follows the same rules now. A property name inside an `@supports` condition no longer warns.

`--deny-warnings` now fails on a document with such a value.

### Warn about an image nothing provides

`<img src="covers/friday.png">` with no matching entry in `images` was left blank without a word. So were `background-image: url(/logo.png)` and `<img src="">`. Takumi now warns about each, once per render.

```diff
  <img src="covers/friday.png">
+ takumi: left out the image "covers/friday.png" of an <img>, since nothing provides it and it is not a full URL. Pass its bytes in `images`, or use a full URL.
```

The command line tool keeps its own warning for a file it cannot read, and says nothing more.

`--deny-warnings` now fails on `<img src="">`.

### PNG encoding in WebAssembly is as fast as in 2.22 again

In `@takumi-rs/wasm` 2.23, encoding a photo-like image to PNG took about 1.5 times as long. The PNG bytes are the same as before.

### Speed up documents that reuse an embedded font

When collecting resources, Takumi records the URLs of a loaded font file once per pass, even when many elements use that font.

### `<img srcset sizes>` and `<picture>` work

- An `<img>` with `srcset` draws the candidate that fits the viewport and the device pixel ratio, and only that file is downloaded. A `2x` image lays out at half its pixels.
- `<picture>` takes the first `<source>` whose `media` and `type` apply. Its `width` and `height` size the image.
- JSX and HTML strings accept an `<img>` with `srcSet` and no `src`.

`Node::image_urls` lists every candidate. `RenderNeeds::images` lists the ones a render draws.

### The Rust crates need Rust 1.101

The minimum was 1.91. Run `rustup update stable` before you upgrade. If you cannot, stay on the Takumi version you use now. The npm packages and the prebuilt CLI binaries need no Rust.

### Faster PDFs when one box spans many pages

A table, list, or section that runs over many pages renders faster. The PDF is unchanged.

### Make PDF/A, PDF/UA and invoice files from the command line

`takumi pdf` takes `--standard`, `--attach`, `--creation-date` and `--no-tagged`, and reads the title, language and metadata from the document's `<title>`, `<html lang>` and `<meta>` elements.

```sh
takumi pdf invoice.html -o invoice.pdf --standard 3b --creation-date 2026-08-06 \
  --attach "invoice.xml;mimeType=text/xml;description=Invoice 1042;relationship=alternative"
```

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

### `<wbr>` breaks lines, `<fieldset>` fits its content, and `<select>` centers its text

`<wbr>` gave no break opportunity, a `<fieldset>` stayed narrower than content that could not shrink, and a tall drop-down `<select>` drew its text at the top and sat low beside other controls.

### A character no font has no longer hides the ones after it

When no font has a character, the characters after it still draw from the fallback font that has them. Before, fallback stopped at the first character no font has, so the rest of the run drew as empty boxes, and a PDF render failed naming characters its fonts cover.

```diff
  <p style="font-family: Geist">⃁※</p>
- ※ draws as an empty box, though Noto Sans TC is registered
+ ※ draws from Noto Sans TC
```

### Tagged PDFs with long tables take less time

Text drawn with an empty alternative, such as `content: "•" / ""`, searched the whole document once per box. A table with 8000 such rows now takes less than half the time.

### Tables follow their HTML attributes

`cellspacing`, `cellpadding`, `border`, `bgcolor`, `align`, `valign`, `width`, and `height` on tables, rows, and cells now style them as in Chromium, and CSS still wins. HTML emails built with these attributes lay out as they do in a mail client. `text-align` also takes `-webkit-left`, `-webkit-center`, and `-webkit-right`, which place block children too.

### Checkboxes, radio buttons, `<progress>`, and `<meter>` draw

These took up no space and drew nothing. They now draw as Chrome's light theme does, as vector shapes, from HTML and JSX. JSX `defaultChecked` checks the box.

- `checked`, `disabled`, and `accent-color` change a checkbox or radio button. `appearance: none` leaves your own CSS box.
- `<progress>` reads `value` and `max`, and draws an indeterminate bar at its start. `<meter>` also reads `min`, `low`, `high`, and `optimum`.
- `appearance`, `accent-color`, and the `appearance-none`, `appearance-auto`, and `accent-*` utilities are new.
- The content inside `<progress>` and `<meter>` is hidden, as in browsers that support them.
- A translucent stroke, such as a translucent `circle` list marker, keeps its alpha in PDF.

### Style and lay out documents faster

Matching CSS rules, building the box tree, and shaping text do less repeated work. Pages with many rules and documents with a lot of text render a few percent faster. Every pixel stays the same.

### Page CSS no longer resizes or moves an inner `<svg>`

An `svg` inside another now takes its `x`, `y`, `width`, and `height` from its attributes alone, as Chrome does, so a rule such as `svg { width: 200px }` no longer blows it up.

### `circle()` and `ellipse()` clip paths accept position keywords

A `clip-path` such as `circle(40px at center)` or `ellipse(at left top)` was dropped, so nothing was clipped.

### Tailwind colors take an opacity in brackets

`bg-black/[.5]`, `text-black/[0.5]`, and `bg-pink-500/[71.37%]` now apply, as in Tailwind. These classes were ignored. An opacity over 100, such as `bg-black/150`, is now ignored on every color. `bg-current/50` and `text-current/50` now draw the current color at half opacity. They drew it at full opacity.

### Gradient borders made with `mask-composite` render

`mask-composite`, `-webkit-mask-composite`, `mask-clip`, and `mask-origin` now work, also inside the `mask` shorthand. Before, a gradient border drawn with two masks and `exclude` came out as a solid block.

### A column flex item no longer covers a cloned item that broke across pages

In a column flex container, the item after a `box-decoration-break: clone` item that breaks across pages now starts below that item's last fragment. Before, it started higher by the border and padding the item repeats at each break, and painted over the item's last lines.

```diff
  <div style="display: flex; flex-direction: column">
    <div style="padding: 20px; box-decoration-break: clone">…breaks across a page…</div>
    <div>Next card</div>
  </div>
- "Next card" starts 40px too high on the second page, over the first card's last lines
+ "Next card" starts below the first card's bottom padding
```

### A column flex item no longer covers an item whose overflow continues on the next page

In a column flex container, an item that grows when it breaks across pages now pushes the next item down even when its own content overflows past its end onto a later page. Before, the next item kept its unbroken position and painted over the grown item.

### Draw generated content that has alternative text

`content` now accepts alternative text after a `/`. Before, the whole declaration was dropped, so an icon written this way was missing.

```css
.icon::before {
  content: "\f015" / "";
}
```

In a tagged PDF, the content is read as its alternative text, and an empty alternative makes it decorative. An image in `content` takes it as its alt text. SVG output does not carry it.

### Draw text and shadows faster in WebAssembly

Blending a translucent color now takes about half as long in WebAssembly. A page of text and a page of shadows each render in about half the time. Pixels and native builds are unchanged.

### `:nth-child(… of S)` and `:nth-last-child(… of S)` rules now apply

A rule whose selector used `of` inside one of these pseudo-classes was dropped without a warning.

### `overflow: auto`, `word-wrap`, and `position: sticky` work

- `overflow: auto` and `scroll` clip like `hidden`. No scrollbar is drawn. They were ignored, so the content spilled out of the box.
- `word-wrap` is read as `overflow-wrap`, the property it was renamed to.
- `position: sticky` keeps the box where it lays out and holds the absolute boxes inside it. `top` and the other offsets do nothing.
- `min-width` and `min-height` accept `min-content`, `max-content`, `fit-content`, and `stretch`, as `width` and `height` do.
- In a table that names a height, a percentage-height box with `overflow: auto` or `scroll` takes its `min-height` while the rows are sized.
- A wrapped inline span with `background-clip: text` no longer paints the glyphs of one line with the background of the next.

The Tailwind classes `overflow-auto`, `overflow-scroll`, and `sticky` work too.

A box with a fixed height and `overflow: auto` now cuts off what does not fit. Set `overflow: visible` to keep it.

## takumi-core@0.40.1

### Right-aligned lines ending in RTL text and U+3000 reach the edge

On a line aligned right or center, a U+3000 that ends right-to-left text now hangs past the edge by its own width. Before, when a U+200A came before the U+3000, only the U+200A hung, so the text stopped short of the edge, and a debug build panicked.

```diff
  <div style="width: 96px; text-align: right">ژ/&#8202;&#12288;11</div>
- the first line ends 15px before the right edge
+ the first line ends at the right edge, with U+3000 hanging past it
```

## takumi-core@0.40.0

### `OffsetRotate::resolve` takes and returns degrees

`OffsetRotate::resolve` now takes the path's tangent in degrees and returns an `Angle`, so rotation along a path keeps the degrees you write, as Chrome does.

### Migration

```diff
- let radians = offset_rotate.resolve(tangent_radians);
+ let radians = (*offset_rotate.resolve(tangent_radians.to_degrees())).to_radians();
```

### Drop negative values where Chrome drops them

A negative length in `gap`, `border-radius`, `flex-basis`, `outline-width`, `-webkit-text-stroke-width`, `background-size`, `mask-size`, a shadow's blur, `blur()`, or a `circle()`, `ellipse()` or `inset()` radius now makes the declaration invalid, as in Chrome. A math function in these properties computes to 0 or more.

### Nested rotated and skewed transforms land closer to Chromium

Content under nested transforms that rotate or skew now lands closer to where Chromium puts it.

- In raster output, a few antialiased edges shade one level differently.
- In SVG output, a `matrix(1 0 0 1 …)` group can appear or disappear.

### Very large and very small numbers in colours serialize as Chrome writes them

Numbers now serialize as Chrome writes them, in two groups:

- Six significant digits, with exponent notation for very large and very small values: the parameters of a colour, the alpha of a modern colour such as `color()` or `oklch()`, and a `linear()` easing point. A legacy `rgb()` alpha keeps its two or three digits, for example `0.5`.
- Chrome's rules for CSS numbers: a number written in a colour function, a `color-mix()` percentage, and a number inside a math function.

```css
/* Before: color(srgb 1234570 0.0000001 0). After: color(srgb 1.23457e+6 1.00000e-7 0) */
color: color(srgb 1234567 0.0000001 0);
/* Before: calc(r * 340282350000000000000000000000000000000). After: calc(r * 3.40282e+38) */
color: rgb(from currentcolor calc(r * 1e39) g b);
```

### Font size keywords follow the default font size

`font-size: medium` and the other absolute size keywords take their sizes from the default font size, as browsers do, instead of from the root element's font size.

```css
html {
  font-size: 20px;
}
p {
  font-size: medium;
}
/* Before: the paragraph's text is 20px */
/* After: the paragraph's text is 16px, and `small` is 13px */
```

### Box-shadow painting compiles once for every device, so the wasm is smaller

`BoxPainter::paint_normal_box_shadows` and `BoxPainter::paint_inset_box_shadows` take `&mut dyn PaintDevice`, like the border, outline, and decoration painters, instead of a generic device, which shrinks the optimized wasm by 1,159 bytes brotli. A caller passing `&mut D` compiles unchanged. Only code that names the device type, in a turbofish call or a function pointer such as `BoxPainter::paint_normal_box_shadows::<MyDevice>`, needs the change below.

### Migration

Drop the device type from a call. A function pointer typed with `&mut MyDevice` takes `&mut dyn PaintDevice` instead.

```diff
-painter.paint_normal_box_shadows::<MyDevice>(origin, &mut device);
+painter.paint_normal_box_shadows(origin, &mut device);

-let paint: fn(&BoxPainter, Point<f32>, &mut MyDevice) = BoxPainter::paint_normal_box_shadows::<MyDevice>;
+let paint: fn(&BoxPainter, Point<f32>, &mut dyn PaintDevice) = BoxPainter::paint_normal_box_shadows;
```

### Math functions take times, frequencies and resolutions

`calc()` and the other math functions now work wherever a time or resolution goes, simplified and serialized as in Chrome:

- `animation-duration`, `animation-delay`, and the times of the `animation` shorthand, which read the element's font
- the `resolution` media feature and its `min-` and `max-` forms
- a registered `<time>` or `<resolution>` custom property

Dividing a time, frequency or resolution by another of its kind gives a number.

```css
/* Before: invalid. After: serializes as calc(1.5s) and runs for 1.5s */
animation-duration: calc(1s + 500ms);
/* 20s at a 20px font size */
animation-delay: calc(1s * 1em / 1px);
@media (min-resolution: calc(96dpi * 2)) {
}
/* Before: invalid. After: 1000 */
z-index: calc(1s / 1ms);
```

`animation-duration` no longer takes a negative time, as in Chrome, and a math function in it computes to 0 or more:

```css
/* Before: duration -1s. After: invalid */
animation-duration: -1s;
/* Before: duration -1s, delay 0s. After: duration 0s, delay -1s */
animation: -1s fade;
```

### Migration

`AnimationTime` is an enum, with `AnimationTime::Milliseconds` for a literal and `AnimationTime::Math` for a math function. It is no longer `Copy`.

```diff
- let time = AnimationTime { milliseconds: 1000.0 };
+ let time = AnimationTime::from_milliseconds(1000.0);
- let milliseconds = time.milliseconds;
+ let milliseconds = match &time {
+   AnimationTime::Milliseconds(milliseconds) => Some(*milliseconds),
+   // A math function computes against the element it applies to.
+   AnimationTime::Math(_) => None,
+ };
- let copy = time;
+ let copy = time.clone();
```

### A rounded background tucks under a one-sided border

A rounded box with a border on only some sides now shrinks its background halfway under those borders, as Chrome does, so no background colour shows through the antialiased edge of the border.

```css
.bar {
  border-radius: 4px;
  border-bottom: 6px solid green;
  background: blue;
}
/* Before: a thin blue fringe could show along the green border's rounded edge */
/* After: the blue stops halfway under the green border */
```

### `:root` matches `<html>` in a PDF

In a PDF, `:root` now matches the document's root element, such as `<html>`. It used to match the box takumi-pdf lays the page content out in, which sits above `<html>`. So:

- A `:root` rule beats an `html` rule by specificity, as it does in Chrome.
- `:root > body` and `html:root` match.
- Custom properties declared on `:root` resolve after a rule on `<html>` overrides what they refer to, so a theme such as `[data-theme="dark"]` takes effect.

No selector reaches that layout box anymore, so a `*` rule no longer adds its margin or padding around the page content.

### `light-dark()` and system colours follow `color-scheme`

`light-dark()` and system colours take the colour of an element's used color scheme, as in a browser. The used scheme is:

- the viewport's preferred scheme, when `color-scheme` lists it
- otherwise the scheme `color-scheme` lists
- light, under `normal`

The canvas, the default text colour, and form controls stay light.

```html
<div style="color-scheme: dark; background: light-dark(white, black)"></div>
```

```diff
- A white box
+ A black box
```

### Gradient stop utilities cascade in Tailwind's order

Gradients that use `via-*` now keep their intermediate color whatever the order of the `from-*`, `via-*`, and `to-*` classes, as in Tailwind.

### Gradients, transformed images, and color-matrix filters match Chromium's pixels on x86 without AVX2 and in WebAssembly

Pixels that came out a level off in Chromium's x86 and WebAssembly builds now match them, and every platform gives the same output. This covers:

- Linear, radial, and conic gradients, and images drawn scaled or rotated.
- Conic gradients with a start angle, such as `conic-gradient(from 45deg, red, blue)`.
- Gradients interpolated with a polar hue, such as `in oklch longer hue`.
- `feColorMatrix` and the CSS filters built on it, such as `sepia()` and `hue-rotate()`.

Chromium on ARM and on x86 with AVX2 fuses each multiply-add, so a few of these pixels can still differ by a level from those builds.

### Wrapped right-to-left text in fonts that kern the space glyph renders correctly

When a right-to-left paragraph, such as Arabic text, wrapped onto a second line in a font that kerns the space glyph against letters, PDF output panicked with `byte index is not a char boundary`, and justified lines in images spread their space to the wrong places or not at all. Both now render as they do without kerning.

### One `loadFallbacks` hook loads fonts and images for text no font draws

`loadFallbacks` replaces `loadFallbackFonts`. A render calls it once with the graphemes no loaded font draws, each marked `emoji` or `text`, and it returns fonts to load and images to draw in their place:

```tsx
await render(<div>Ship it 🚀 出貨</div>, {
  loadFallbacks: async (fallbacks) => {
    const text = fallbacks
      .filter(({ type }) => type === "text")
      .map(({ grapheme }) => grapheme)
      .join("");
    const fonts = await googleFonts({ families: ["Noto Sans TC"], text });

    return [
      ...fonts.map((font) => ({ type: "font", font })),
      ...fallbacks
        .filter(({ type }) => type === "emoji")
        .map(({ grapheme }) => ({
          type: "image",
          grapheme,
          src: `https://example.com/emoji/${grapheme}.svg`,
        })),
    ];
  },
});
```

- `defaultFallbacks({ emoji })` returns the hook that draws each emoji as an image from an emoji set. `takumi-js` builds its `emoji` option on it, so a `loadFallbacks` of your own replaces the emoji images unless it calls `defaultFallbacks()` too.
- A renderer from `@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, or `takumi-paint` draws emoji as images when its `prepare()` takes `loadFallbacks: defaultFallbacks()`.
- The missing-character warning now points to `loadFallbacks`.
- In Rust, `RenderNeeds::fallbacks` lists each grapheme no font draws as a `Fallback`, `Emoji` or `Text`.

`loadFallbackFonts` still works and is deprecated.

### Migration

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

### A registered custom property in a cycle with `font-size` takes its inherited value

A registered custom property whose font-relative units form a cycle with `font-size` or `line-height` now takes the parent's value when it inherits, as in Chrome, instead of its initial value.

### Style parse errors read as sentences

An invalid selector or a malformed CSS token used to report the name of its parser error. The message now says what went wrong.

```diff
- Basic(UnexpectedToken)
+ unexpected token
```

### SVG stroke caps, joins, and spread methods share the CSS enums

`SvgStrokeStyle` and `SvgGradient` now hold `takumi_core::style::LineCap`, `LineJoin`, and `takumi_core::paint::SpreadMethod`. The variants keep their names, and `SvgLineCap`, `SvgLineJoin`, and `SvgSpreadMethod` stay as deprecated aliases of them, so existing code still compiles.

### Migration

Import the shared enums and rename their uses before the deprecated aliases go away. The variants keep their names.

```diff
- use takumi_core::resources::image::{SvgLineCap, SvgLineJoin, SvgSpreadMethod};
+ use takumi_core::{paint::SpreadMethod, style::{LineCap, LineJoin}};
- let cap = SvgLineCap::Round;
+ let cap = LineCap::Round;
```

### CSS-wide keywords that `var()` substitutes into a custom property

`--a: var(--none, inherit)` now inherits `--a` as in Chrome, and `initial` and `unset` apply the same way, where only the revert keywords did.

### Image decode errors name the failure kind

When the PNG, JPEG, GIF, or WebP decoder rejects an image's data, the error now names the format and one of four kinds: malformed data, data that ends early, an image too large, or an unsupported feature. The decoder's own wording is gone, so the WebAssembly package no longer ships it.

```text
// Before
PNG decoding failed: IDAT or fdAT chunk is missing.
// After
PNG decoding failed: the data is malformed
```

`ImageError::decode_failure` returns the kind when the decoder classified the failure, and `None` otherwise:

```rust
if let Some(DecodeFailure::Truncated) = error.decode_failure() {
  // Fetch the rest of the file and try again.
}
```

### Color functions convert colors as Chromium does

`hsl()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`, `color()`, relative colors, and `color-mix()` now convert through a port of Chromium's own color conversions, so colors that came out a level off now match Chromium. These functions also follow Chromium's parser:

- Hues wrap into 0 to 360 degrees.
- The comma-separated `rgb()` and `hsl()` reject `none`, `rgb()` rejects a mix of numbers and percentages, and `hsl()` requires percentages for saturation and lightness.
- `hsl()` and `hwb()` clamp negative percentages, and the comma-separated `hsl()` also clamps those above 100%. Relative colors keep them.

The `color` crate is no longer a dependency, which makes the WebAssembly build smaller.

### Migration

`ColorInterpolationMethod` now returns takumi's own color space and hue types. `ResolvedGradientItem::replace_hints` still takes the resolved items and now returns stops whose colors are unpremultiplied sRGB as `[f32; 4]`, which `clamp_negative_offsets` takes.

```diff
-use color::{ColorSpaceTag, HueDirection};
+use takumi_core::style::{ColorSpace, HueDirection};

-if method.color_space() == ColorSpaceTag::LinearSrgb {
+if method.color_space() == ColorSpace::SrgbLinear {

-let [red, green, blue, alpha] = color.components;
+let [red, green, blue, alpha] = color;
```

### A grid with a huge repeat of line names lays out at once

`grid-template-rows: subgrid repeat(10000000, [a b c d e f])` used to take seconds and gigabytes while takumi listed every repetition's names. It now lays out in milliseconds, and each name resolves to the same line as before.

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

### Deeply nested arbitrary variants are ignored

A `tw` class whose arbitrary variants nest more than three combinators, such as `[.a_&]:[&_p]:[&>*]:[&_b]:`, is now ignored. Matching such a selector walks the element's ancestors again at every level, so its cost grew with the tree's depth raised to the number of levels.

### Preserve fractional tab stops

Use fractional tab-size numbers without rounding them to whole spaces.

### Block elements isolate their bidi text

`div`, `p`, headings, lists, table parts, `bdi`, `output`, and the other elements HTML's rendering rules list now isolate their bidi text, as they do in Chrome. A `<bdo>` from JSX now overrides the bidi of its text as one parsed from HTML does. An element made inline by CSS keeps its text apart from the bidi ordering of the text around it.

```html
<div>
  שלום
  <section style="display: inline">abc 123</section>
  עולם
</div>
<!-- Before: the inline section's text is reordered with the Hebrew around it -->
<!-- After: it stays one isolated run -->
```

### Custom properties that read a substituted keyword

A custom property that reads one whose `var()` substituted `inherit`, `initial`, or `unset` now reads the value it resolved to, as in Chrome, where it copied the keyword.

### PDF reuses a bitmap's deflated streams across renders

A PDF that embeds the same decoded bitmap as an earlier render sharing its `Cache` now reuses the deflated color and alpha streams instead of splitting and deflating the image again. A document that repeats a photo renders about 85% faster from the second render on.

`Cache::encoded_image` keeps what a backend encodes from an image, keyed by the encoding's type, `ImageBuffer::content_hash`, and a variant for anything else the encoding depends on.

### Specified colours keep their keywords as Chrome writes them

Specified colours and registered images now serialize as Chrome writes them:

- A named colour, `transparent` and `currentcolor` serialize as the lowercase keyword instead of an `rgb()` value or `currentColor`.
- A `color-mix()` writes out an omitted literal percentage unless both shares are equal, and drops both percentages when they are equal.
- When the other `color-mix()` percentage is a math function, the omitted one stays omitted and the math function keeps its form, simplified as Chrome simplifies it: `min(10%, 20%)` stays as it is, and `calc(10% * 2)` becomes `calc(20%)`.
- A registered `<image>` custom property keeps its lengths as written, and its keywords and URL in Chrome's form.

```css
/* Before: rgb(255, 0, 0). After: red */
color: RED;
/* Before: color-mix(in srgb, currentColor 25%, rgb(255, 255, 255)). After: color-mix(in srgb, currentcolor 25%, rgb(255, 255, 255) 75%) */
color: color-mix(in srgb, currentColor 25%, rgb(255, 255, 255));
/* Before: color-mix(in srgb, rgb(255, 0, 0) 50%, rgb(0, 0, 255) 50%). After: color-mix(in srgb, red, blue) */
color: color-mix(in srgb, red 50%, blue 50%);
/* Before: color-mix(in srgb, rgb(255, 0, 0) 20%, rgb(0, 0, 255)). After: color-mix(in srgb, red calc(20%), blue) */
color: color-mix(in srgb, red calc(10% * 2), blue);
/* Before: url(hero.png). After: url("hero.png") */
--hero: url(hero.png);
/* Before: linear-gradient(rgb(255, 0, 0) 20px, rgb(0, 0, 255)) at a 20px font size. After: linear-gradient(red 1em, blue) */
--fade: linear-gradient(RED 1em, Blue);
```

### Support `@scope`

Style rules in `@scope` apply only from the elements its root selector matches down to, but not into, the ones its `to (…)` limit matches, as in Chrome. `:scope` matches the root, declarations written directly in the rule apply to the root, and a rule from a closer root wins over an equally specific one from a farther root or from no scope. Nested in a style rule, its root selector is relative to the rule's elements, and `&` stands for them. Nested in another `@scope`, its root selector is relative to that scope's root. Without a root selector, it roots at the parent of the `<style>` element that holds it or the `<link>` element that loads it, nested or not. An `@media`, `@supports`, `@container`, or `@layer` rule inside `@scope` holds rules only, and drops declarations written directly in it, as Chrome does.

```css
.list {
  @scope (& > .card) to (.footer) {
    padding: 8px;
    p {
      margin: 0;
    }
  }
}
```

### Keep the unit a time literal is written in

A specified `<time>` now serializes in the unit the author wrote, as Chrome does.

- A time written in `s` stays in `s`.
- A time keeps Blink's six significant digits.
- `AnimationTime` gains a `Seconds` variant for a time written in `s`.
- The Tailwind `animate-*` presets use `Seconds`, so their durations serialize in `s`, such as `1s` for `animate-spin`.

```diff
  /* animation-duration: 1.5s */
- 1500ms
+ 1.5s
  /* animation-duration: 1.234567ms */
- 1.234567ms
+ 1.23457ms
```

### Migration

A `match` on `AnimationTime` needs an arm for `AnimationTime::Seconds`. The renderer saturates a time past the float range, so the arm does too:

```diff
  let milliseconds = match &time {
    AnimationTime::Milliseconds(milliseconds) => Some(*milliseconds),
+   AnimationTime::Seconds(seconds) => {
+     Some((f64::from(*seconds) * 1000.0).clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32)
+   }
    AnimationTime::Math(_) => None,
  };
```

### Backgrounds continue across page breaks instead of restarting

A box that breaks across pages now paints its background image or gradient once down the whole box, so each page goes on where the page before stopped. Before, the background restarted at the top of every page and fitted only that page's part of the box.

Under `box-decoration-break: clone`, the background still starts again on each page, now sized to the whole box.

A `background-clip: text` background still restarts on each page.

### `calc()` keeps every unit and serializes as Chrome does

A `calc()` or other math function can now mix any number of units. Before, one with more than four units was invalid. Math functions also simplify and serialize as Chrome writes them:

- Terms sort numbers first, then percentages, then each unit by name.
- A number multiplies into a sum, so `calc(2 * (10px - 1em))` becomes `calc(-2em + 20px)`.
- A computed value keeps px and a percentage, or the whole function when it needs the percentage basis.

`Length::Calc` is replaced by `Length::Calculated`, which holds a computed `CalculationValue`. A specified math function is always `Length::Math`.

```css
/* Before: invalid. After: calc(1em + 1px + 1rem + 1vh + 1vw) */
width: calc(1px + 1em + 1rem + 1vh + 1vw);
/* Serializes as calc(-5% - 1em + 10px), and computes to calc(-5% - 10px) at a 20px font size */
width: calc(10px - (1em + 5%));
```

`Length` is no longer `Copy`, because a math function holds its expression tree instead of an index into a table that never shrank. The style types that hold a length, such as `Size`, `MaxSize`, `LineWidth`, `BorderRadius` and `PositionComponent`, are no longer `Copy` either.

### Migration

A specified math function is `Length::Math`. Computing it gives `Length::Px` or `Length::Percentage` when it reduces to px or to a percentage alone, as `calc(25% * 2)` computes to `Length::Percentage(50.0)`, and `Length::Calculated` when it keeps both or needs the percentage basis. Match `Length::Math` and `Length::Calculated` where you matched `Length::Calc`, and clone a length where you copied it.

```diff
- Length::Calc(_) => length.to_css_string(),
+ Length::Math(_) | Length::Calculated(_) => length.to_css_string(),
- let copy = length;
+ let copy = length.clone();
```

### A `currentColor` text decoration follows the text's stroke and fill colours

As in Chrome, a text decoration whose color is `currentColor` takes the stroke colour of stroked text, unless the stroke is `currentColor` or transparent, and the `-webkit-text-fill-color` otherwise. `-webkit-text-stroke-width` also takes `thin`, `medium`, and `thick`.

### A long chain of `not-` variants no longer crashes

A `tw` class that repeats `not-` thousands of times, such as one built from untrusted input, used to abort the process with a stack overflow. Such a class is now ignored like any other class whose selector does not parse.

### Inline outlines wrap and paint over the inline-blocks inside them

An `outline` on an inline element now goes around the inline-blocks, images, and floats inside it, as in Chrome. It used to trace only the element's line boxes, so a box taller than the line poked out of the outline, and the outline drew no bump around it.

```html
<span style="outline: 2px solid red"
  >text <span style="display: inline-block; height: 50px">box</span> text</span
>
```

The box's border box joins the outline after `position: relative` and `transform` move it. An element whose pieces on different lines don't touch now draws them as one outline, so a dashed or dotted outline with rounded corners spaces its dashes along all the pieces at once, as Chrome does.

An `outline` on an inline element now paints over the inline-blocks and images inside it, as in Chrome. It used to paint under them, so an opaque box hid the corners of a rounded outline.

```html
<span style="outline: 3px solid blue; border-radius: 12px"
  >text <span style="display: inline-block; background: silver">box</span></span
>
```

Overlapping outlines also stack as they do in Chrome:

- A parent's outline paints over its children's outlines, and an outer inline element's over the inline elements inside it.
- A positioned or transformed child paints over the outlines of the boxes around it.
- A block inside an inline element paints its outline between the outlines of the inline elements before and after it.

In a tagged PDF, an inline element's outline is now marked as an artifact, like a box's outline.

### Migration

`InlineRunLayout` no longer has an `outline_rects` field, because the text no longer paints inline outlines. `ChunkPart` has a new `InlineOutlines` variant, and `NodePaint` has new `inline_outlines` and `outline` fields. Paint an `InlineOutlines` chunk with `OwnContent::inline_outlines` and `InlineOutlines::paint`.

```diff
 match chunk.part {
+  ChunkPart::InlineOutlines(range) => {
+    if let Some(outlines) = content.inline_outlines(&font_style, layout, range) {
+      outlines.paint(origin, |_| true, device);
+    }
+  }
   ChunkPart::Outline => { /* … */ }
 }
```

### Size table cells by their `width`, `height`, and `nowrap` attributes

A `<td>` or `<th>` now reads its `width`, `height`, and `nowrap` attributes. They used to be ignored.

```html
<table style="width: 400px">
  <tr>
    <td width="25%">Item</td>
    <td>Description</td>
  </tr>
</table>
```

```diff
- The columns share the table by their content
+ The first column takes a quarter of the table
```

- `width` and `height` set the cell's CSS `width` and `height`, in pixels or as a percentage. Content or another cell in the row can still make the cell larger.
- A zero, empty, or non-numeric `width` or `height` is ignored, and so is a relative one such as `3*`.
- An `<img>` ignores a relative `width` or `height` such as `3*` too, which it used to read as 3 pixels.
- `nowrap` keeps the cell's text on one line, whatever its value.
- CSS that sets the cell's `width`, `height`, or `white-space` still wins over the attributes.

### `offset-path` and SVG `textPath` place content where Chrome does

Elements on an `offset-path` and glyphs on an SVG `textPath` now sit at the points and angles Chrome computes. On a curve they were up to a quarter pixel off.

- An `offset-path: inset()` with `round` corners follows its rounded corners instead of the square box.
- An `offset-path: path()` wraps `offset-distance` around the path only when its last subpath is closed, as Chrome does.
- An `offset-path` of no length places the element at the path's start instead of leaving it where layout put it.

### Lay out Unicode 18 characters by their real properties

Text with characters added in Unicode 18 now breaks lines, orders bidi runs, picks fonts by script, and changes case by those characters' real properties instead of treating them as unassigned.

### A drop-down `<select>` shows its selected option

A `<select>` without `multiple` or a `size` above 1 now draws as Chromium's drop-down box: the label of its selected option in a bordered box with the arrow, as wide as its widest option. Before, it drew every option's text side by side.

- The selected option follows HTML's selectedness rules: the last `selected` option, else the first enabled one.
- An option's `label` wins over its text.
- A disabled select, or one in a disabled `<fieldset>`, draws in the disabled colors.
- The options themselves get no box, whatever their style, for HTML and JSX alike.

### Tailwind `max-*` and `min-*` breakpoints, and ties that sort by number

The `tw` prop reads these as Tailwind does:

- `max-md:`, `min-[600px]:`, and `max-[800px]:` compare the viewport width, and `sm:max-md:` applies only while both hold.
- When two utilities set the same property, digit runs in their names compare as numbers, so `p-2 p-10` applies `p-10`.

### `color-mix()` follows `color-scheme` through `light-dark()`

A `color-mix()` whose operands use `light-dark()` mixes the colours of the element's used color scheme, so a dark element mixes the dark colours.

### SVG text follows Chrome in more layouts

A `y` or `dy` list now moves each character under `textLength`, `text-transform` now changes SVG text, and right-to-left text on a `textPath` or with bidi controls now lands where Chrome puts it.

### Text on a straight `textPath` lands closer to its place

Glyphs along an SVG `textPath` and strokes with `vector-effect: non-scaling-stroke` now sit closer to where Chromium draws them. A glyph along a straight segment no longer lands up to a tenth of a pixel off, so `<textPath>` along `M0,80h100` draws the same glyph as `<text x="0" y="80">`. A path with a segment of no length, such as `M0,80h0L100,80`, now places its glyphs instead of dropping them. A non-scaling stroke under a scaled viewBox drifts less, though some scales still leave a rounding error.

### A closed `<details>` shows only its summary

A `<details>` without `open` now draws its `<summary>` alone, as HTML renders it, where it drew all of its content. The summary carries the disclosure triangle, closed or open, and a `<details>` without one gets the default `Details` summary. What a closed `<details>` hides stays hidden whatever its style, for HTML and JSX alike.

### A relative colour or `color-mix()` that computes to a legacy colour becomes `color(srgb …)`

A relative colour or `color-mix()` whose result is an `rgb()`, `hsl()` or `hwb()` colour now computes to `color(srgb …)`, as in Chrome. A `light-dark()` of one does the same.

```css
/* Before: rgb(51, 102, 153). After: color(srgb 0.2 0.4 0.6) */
color: rgb(from #336699 r g b);
```

Because the computed colour is no longer legacy, animating from or to one interpolates in Oklab, as in Chrome.

### Transforms and rects can key a hash map

`Affine` and `Rect<f32>` implement `Eq` and `Hash`, and `SpreadMethod` implements `Hash`.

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

### Arbitrary variants that style other elements

`tw` classes now accept arbitrary variants whose selector reaches past the element, such as `[&_p]:` for its descendant paragraphs, `[&>*]:` for its children, and `[.dark_&]:` for the element inside a `.dark` ancestor. A bracketed selector without `&`, such as `[p]:`, applies to the element when it matches, as Tailwind reads it as `&:is(p)`. These rules match with the specificity of the selector Tailwind compiles, so `[&_p]:` outweighs a plain utility on the paragraph.

```tsx
<div tw="[&_p]:text-sm [&>*]:mt-2 [.dark_&]:bg-black">
  <p>Small text with a top margin</p>
</div>
```

Write `before:` and `after:` after such a variant, as in `[&_li]:before:`. A class with the selector variant after them is ignored.

### Cascade layers, collapsed tables, box shadows, and universal custom properties render as in Chrome

- `@layer` orders its layers as a tree: a layer's own rules outrank its sublayers, the sublayers of one layer stay together, and each anonymous `@layer` block is a layer of its own.
- A table with `border-collapse: collapse` keeps its whole rounded `background`, since it paints no border of its own.
- A `box-shadow` with no offset, blur, or spread no longer paints.
- A registered custom property with `syntax: '*'` that is left without a value, through `initial`, an invalid `var()`, or a cycle, falls back in `var()` instead of taking its parent's or initial value.
- An animated length that mixes a container query unit with another unit resolves against its container.

### Keep `!important` on shorthands and list values in stylesheets

A stylesheet or `style` attribute declaration such as `background: red !important`, `border-bottom: 1px solid red !important`, or `transform: scale(2) !important` now applies and wins over normal declarations, as in a browser. It used to be dropped.

### `resolution` media queries match Chrome at fractional device pixel ratios

A `resolution` media query now matches where Chrome's does:

- A `dpcm` query rounds the device pixel ratio to two decimals as well as its own value, so a device pixel ratio of 1.004 matches `(resolution: 37.8dpcm)`.
- A resolution literal converts to `dppx` in double precision, so a device pixel ratio of 1.07 matches `(resolution: 40.62992dpcm)`.
- A negative resolution literal is unknown, so neither the query nor its `not` matches.
- An unknown feature, such as a negative resolution, `(foo: bar)` or `inline-size`, no longer makes the whole query fail. An `or` with a feature that holds still matches.

```css
/* Before: matches. After: does not match */
@media (min-resolution: -1dppx) {
}

/* Before: does not match. After: matches */
@media (width > 0px) or (foo: bar) {
}
```

### Blurs and shadows render faster

These effects render faster, and their pixels can change after upgrading:

- `filter: blur()` and `drop-shadow()`
- `backdrop-filter`
- `box-shadow` and `text-shadow`
- SVG `feGaussianBlur`

Review the diffs if you compare renders against pixel-exact snapshots.

### Animations read the animated font size and colour

Animations that run together now read each other's `font-size`, `color`, and `color-scheme`, as in Chrome, and an animated element takes an `em` font size from its parent.

### takumi-core returns its own path and geometry types instead of tiny-skia's

Code that passes takumi values to tiny-skia needs to convert them itself. `takumi-core` and `takumi-svg` no longer pull in tiny-skia or tiny-skia-path, and `takumi-raster` no longer pulls in tiny-skia. These APIs changed:

- `PathCommand::build_path` returns an `Option<takumi_core::path::Path>`, still `None` for a path with no segments.
- `SvgFilters::region` returns an `Option<takumi_core::geometry::Rect<f32>>`.
- The colour glyph gradients in `ColorPaint` carry their `transform` as an `Affine`.
- The conversions between takumi types and tiny-skia's `Transform`, `Pixmap`, `PixmapRef`, `BlendMode`, and `FilterQuality` are gone.
- `SvgStrokeStyle` converts into `takumi_core::path::Stroke` instead of tiny-skia's `Stroke`.

### Migration

Build the tiny-skia values you still need yourself. A transform converts field by field, and a pixmap reads the buffer's premultiplied RGBA bytes.

```diff
- let transform = tiny_skia_path::Transform::from(affine);
+ let transform = tiny_skia_path::Transform::from_row(affine.a, affine.b, affine.c, affine.d, affine.x, affine.y);
- let pixmap = tiny_skia::PixmapRef::try_from(&buffer).ok();
+ let pixmap = tiny_skia::PixmapRef::from_bytes(buffer.data(), buffer.width(), buffer.height());
```

`SvgFilters::region` returns takumi's rect, whose edges are fields rather than methods.

```diff
- let left = filters.region().map(|region| region.left());
+ let left = filters.region().map(|region| region.left);
```

`build_path` hands back takumi's path, which walks as `PathCommand` segments. Rebuild a tiny-skia path from them.

```diff
- let path = PathCommand::build_path(&commands)?;
+ let mut builder = tiny_skia_path::PathBuilder::new();
+ for segment in PathCommand::build_path(&commands)?.segments() {
+   match segment {
+     PathCommand::MoveTo(p) => builder.move_to(p.x, p.y),
+     PathCommand::LineTo(p) => builder.line_to(p.x, p.y),
+     PathCommand::QuadTo(c, p) => builder.quad_to(c.x, c.y, p.x, p.y),
+     PathCommand::CubicTo(c1, c2, p) => builder.cubic_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y),
+     PathCommand::Close => builder.close(),
+   }
+ }
+ let path = builder.finish()?;
```

A `ColorPaint` gradient's `transform` converts the same way as any other `Affine`, field by field.

```diff
- ColorPaint::Linear { transform, .. } => shader.transform(transform),
+ ColorPaint::Linear { transform, .. } => shader.transform(tiny_skia_path::Transform::from_row(transform.a, transform.b, transform.c, transform.d, transform.x, transform.y)),
```

An SVG stroke style now converts into takumi's `Stroke`. If you still stroke with tiny-skia, build its stroke from the style's fields.

```diff
+ use takumi_core::style::{LineCap, LineJoin};
+
- let stroke = tiny_skia::Stroke::from(&style);
+ let stroke = tiny_skia::Stroke {
+   width: style.width,
+   miter_limit: style.miter_limit,
+   line_cap: match style.cap {
+     LineCap::Butt => tiny_skia::LineCap::Butt,
+     LineCap::Round => tiny_skia::LineCap::Round,
+     LineCap::Square => tiny_skia::LineCap::Square,
+   },
+   line_join: match style.join {
+     LineJoin::Miter => tiny_skia::LineJoin::Miter,
+     LineJoin::Round => tiny_skia::LineJoin::Round,
+     LineJoin::Bevel => tiny_skia::LineJoin::Bevel,
+   },
+   dash: style.dash.as_ref().and_then(|(array, offset)| tiny_skia::StrokeDash::new(array.clone(), *offset)),
+ };
```

takumi no longer converts `BlendMode` and `ImageScalingAlgorithm` to tiny-skia's `BlendMode` and `FilterQuality`, so match the variants you use. `PlusLighter` maps to `Plus`, and `Pixelated` maps to `Nearest`.

### Support `@container` and `container-type`

`container-type`, `container-name`, and the `container` shorthand make a box a query container, and `@container` rules read its size, as in Chrome:

- A `size` or `inline-size` container takes no size from its content on the axes it contains, and starts a new formatting context, so its children's margins stay inside it. A non-atomic inline or a table is no size container, since size containment does not apply to it.
- A query asks the nearest container that has its name and contains every axis it reads, and matches nothing without one.
- A query of a name alone, such as `@container card`, holds inside any box of that name, whatever its `container-type`.
- Conditions take `width`, `height`, `inline-size`, `block-size`, `aspect-ratio`, and `orientation`, with range syntax, as a comma-separated list, and an `em` reads the container's font size.
- A condition with a feature it does not know, or with `style()` or `scroll-state()`, which takumi does not support yet, holds of no container, while the other conditions in its list still can.
- `@container` also nests in a style rule.
- Container units such as `cqw` and `cqi` read the nearest container that contains their axis, and the viewport without one. They resolve on the element that declares them, so a container's `letter-spacing: 1cqw` reads the container around it, and its children inherit the same pixels. A list item's marker reads the item's own size when the item is a container. `MeasuredNode::of` no longer takes a container size for them. `RenderNode::node_at_path_mut` is removed.

```css
.sidebar {
  container: sidebar / inline-size;
}
@container sidebar (width > 300px) {
  .card {
    display: flex;
  }
}
```

### CSS color filters on translucent pixels round as SVG filters do

`grayscale()`, `sepia()`, `saturate()`, `hue-rotate()`, `brightness()`, `contrast()`, `invert()`, and `opacity()` now run through the same color filters as `feColorMatrix` and `feComponentTransfer`. Translucent pixels, such as a blurred edge, no longer lose a level to 8-bit unpremultiplying, and these filters render faster on translucent content.

### Migration

`Filter::categorize`, `Filter::transfer_table`, `FilterCategory`, `TransferChannel`, and `paint::compose_transfer_table` are gone. `Filter::transfer_tables` returns the red, green, blue, and alpha tables of `brightness()`, `contrast()`, `invert()`, and `opacity()`.

```diff
-if let Some(TransferChannel::Rgb(table)) = filter.transfer_table() {
+if let Some([Some(table), _, _, _]) = filter.transfer_tables() {
```

### `font-size` and font family serialization

`font-size` now ignores a negative length and `auto`, in `font` too, and accepts `-webkit-xxx-large`. A font family named like a generic family, a CSS-wide keyword, or `default`, or one that is not an identifier, serializes quoted as in Chrome.

### `tab-size` takes a length

`tab-size` accepts a non-negative length such as `40px`, `2em`, or `calc(20px + 1em)`, and tab stops sit that distance apart, as in Chrome. A length used to make the declaration invalid, so tabs fell back to 8 spaces. A number above 512 is no longer capped at 512 spaces.

```html
<pre style="tab-size: 2em">&#9;X</pre>
```

### `@page` rules need the `fragmentation` feature

Builds without paged layout no longer compile the `@page` parser. Without `fragmentation`, an `@page` rule is skipped like any other unknown at-rule, and `takumi_core::style::page_rule` and the `@page` methods on `StyleSheet` are gone. Image renders never read `@page`, so their output does not change.

### Migration

Enable `fragmentation` to keep parsing and reading `@page` rules.

```diff
 [dependencies]
-takumi-core = "0.39"
+takumi-core = { version = "0.39", features = ["fragmentation"] }
```

### Filters run in the element's own space, as in Chrome

`filter` and `backdrop-filter` now run in the element's own axes at its scale, then turn and skew with it, as Chrome draws a filtered layer. Under `scale(0.5)`, `blur(16px)` blurs by 8 px. Under `rotate(45deg) scaleX(3)`, a blur spreads three times as far along the element's stretched axis as across it. A `drop-shadow()` offset turns and scales with the element too.

- `Affine::decompose_layer` splits a transform into the scale a filter runs at and the transform left to place the result.
- `Filter::reach` and `Filter::map_bounds` take that scale, and `expand_filter_bounds` maps bounds through the rest.
- `blur::blur_alpha_axes` blurs an alpha mask with a deviation for each axis.

```rust
let (scale, residual) = transform.decompose_layer();
// Under rotate(45deg) scaleX(3), scale is (3.0, 1.0) and residual turns by 45°.
let sigma = Point { x: 4.0 * scale.x, y: 4.0 * scale.y };

blur::blur_alpha_axes(&mut alpha, width, height, sigma);
```

### CSS gradients paint as Chrome does

`linear-gradient()`, `radial-gradient()`, `conic-gradient()` and their repeating forms now paint much closer to Chrome. You will see these changes:

- Oblique, radial and conic gradients no longer come out a step or two off from Chrome's colors, and a hard stop no longer jumps half a pixel.
- Gradients interpolated in `oklab`, `oklch`, `lab`, `lch`, `display-p3` or another color space come out in Chrome's colors, apart from the rounding step noted below.
- A color hint such as `linear-gradient(black, 25%, white)` curves the transition as Chrome does, in sRGB unless the gradient names a color space with `in`, and a hint midway between its stops changes nothing. SVG and PDF output curve it the same way instead of passing through the sRGB midpoint at the hint.
- A length stop in an ellipse measures along its horizontal radius, so `radial-gradient(ellipse 10px 40px, red 5px, blue)` stays red until halfway out instead of an eighth of the way.
- A color stop before the start of the gradient line keeps its offset. A non-repeating radial gradient gives the stop at its center the color the gradient passes through there, as Chrome does, instead of the stop's own color.
- A percentage stop in a radial gradient of zero size keeps its fraction instead of resolving to 0.
- With the `dithering` option on, gradients dither with Chrome's 8x8 pattern. Dithering stays off by default.

Some pixels still differ from Chrome. Stop colors outside sRGB clip to sRGB first, and a `none` component in a stop color counts as 0 instead of taking the neighboring stop's value. Chrome first rounds each stop color through the gradient's color space, so a gradient in a space other than sRGB can still differ from it by a rounding step.

### Migration

`takumi-core` no longer paints CSS gradients itself. `LinearGradientTile`, `RadialGradientTile` and the `GradientOverlayTile` trait they implemented have no replacement. To get a gradient's pixels, render it through takumi, for example as the `background-image` of a node. To draw a gradient with your own renderer, read its geometry and resolved stops instead.

```diff
- let tile = LinearGradientTile::new(&gradient, width, height, &sizing, current_color, false);
+ let (start, end) = gradient.end_points(width as f32, height as f32);
+ let geometry = gradient.resolve_geometry(width as f32, height as f32, &sizing, current_color);
+ let stops = geometry.stops();
```

```diff
- let tile = RadialGradientTile::new(&gradient, width, height, &sizing, current_color, false);
+ let geometry = gradient.resolve_geometry(width as f32, height as f32, &sizing, current_color);
+ let (center, radii) = ((geometry.cx, geometry.cy), (geometry.radius_x, geometry.radius_y));
```

`ResolvedGradientStop::resolve` takes the gradient's color interpolation method as its last argument. The stops it returns, like those from `stops()` on a resolved geometry, replace each color hint with the stops Chrome puts in its place, instead of one stop of the midpoint color. The new `ResolvedGradientItem::resolve` returns the stops and the hints, with offsets as fractions of the gradient line, and `ResolvedGradientItem::replace_hints` replaces those hints the same way while keeping the new colors unrounded.

```diff
- let stops = ResolvedGradientStop::resolve(&gradient.stops, length, &sizing, current_color);
+ let stops = ResolvedGradientStop::resolve(
+   &gradient.stops,
+   length,
+   &sizing,
+   current_color,
+   gradient.interpolation,
+ );
```

`LinearGradientFastPathKind` told whether a `LinearGradientTile` ran along an axis, and it has no replacement either. The gradient line from `LinearGradient::end_points` shows the same thing, as its start and end share an x or a y coordinate.

`ConicGradientTile::new` and `ColorLut::new` no longer take a `dither` flag. Drop the last argument.

```diff
- ConicGradientTile::new(&gradient, width, height, &sizing, current_color, false);
+ ConicGradientTile::new(&gradient, width, height, &sizing, current_color);
- ColorLut::new(&stops, axis_length, size, interpolation, false);
+ ColorLut::new(&stops, axis_length, size, interpolation);
```

### Collapsed table cells clip `background-clip: border-area` to mitred corners

A cell or row in a `border-collapse: collapse` table with `background-clip: border-area` now clips its background to the border area with mitred corners, as any other box does. Rust callers of `SideBand`, `BorderProperties::side_bands`, and `BorderProperties::append_side_polygon_commands_at` must move off them, because they are removed.

### Migration

`append_side_polygon_commands_at` only added each side's polygon to a `Vec<Command>` and painted nothing. A caller that filled that path to draw the border paints it with `BoxBorderPainter` instead, which draws each side in its own style and color.

```diff
-let mut path = Vec::new();
-for side in [BorderSide::Top, BorderSide::Right, BorderSide::Bottom, BorderSide::Left] {
-  border.append_side_polygon_commands_at(side, &mut path, border_box, offset);
-}
-// ...then filled `path` with one color
+BoxBorderPainter::new(&border, border_box).paint(offset, device);
```

A caller that used the polygons for something other than painting the border has no replacement in takumi. It computes them from `BorderProperties`: each side's width and the corner radii give the band, and the side's `border-style` decides how it splits, such as `double` drawing two bands a third of the width each with a gap between them.

### SVG filters read past the filter region and the canvas edge

An SVG `filter: url(...)` now reads its source wherever its primitives reach, so a blur near the edge of the canvas or the filter region blurs what lies past it instead of fading to transparent there. Before, the filter saw only the part of the element inside both.

- A primitive without `x`, `y`, `width`, or `height` defaults to the union of the subregions it reads, so an `feOffset` after another primitive keeps that primitive's subregion.
- A primitive's result is cut to its subregion within the filter region. An `feOffset` result past the filter region is now cut too.

### Migration

`Filter::map_bounds` and `map_filter_bounds` take the reference box of the content they filter, and `Filter::reach` returns `None` for a reference filter and no longer takes a scale.

```diff
- filter.map_bounds(bounds, &sizing, scale, MapDirection::Reverse)
+ filter.map_bounds(bounds, &sizing, scale, reference_box, MapDirection::Reverse)
```

### Rasterizing an SVG image through `takumi-core` takes an `SvgRasterizer`

Code that turns an SVG `ImageSource` into pixels through `takumi-core` now passes an `SvgRasterizer`, such as `takumi_raster::SvgPixmapRasterizer`. Rendering through `takumi-raster` needs no change. A backend that runs SVG filters itself reads them from `takumi_core::svg_filter`.

- `SvgSource::rasterize_cached` takes the rasterizer that draws a picture the cache does not hold yet.
- `ImageSource::render_for_layout` returns `ImageError::SvgParseNotSupported` for an SVG.
- `apply_svg_filter` is gone from `takumi_core::resources::image`, and nothing public replaces it. `takumi-raster` applies a referenced SVG filter itself when it draws the element.

### Migration

```diff
- let rendered = image.render_for_layout(width, height, algorithm, 0, &host)?;
+ let rendered = if let ImageSource::Svg(svg) = &image {
+   let viewport = Size::new(width as f32, height as f32);
+
+   RenderedImage::Rasterized(svg.rasterize_cached(
+     SvgRaster::whole(viewport, width, height),
+     algorithm,
+     &host,
+     &takumi_raster::SvgPixmapRasterizer,
+   )?)
+ } else {
+   image.render_for_layout(width, height, algorithm, 0, &host)?
+ };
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

### Support `revert`, `revert-layer`, and `revert-rule`

The three keywords roll a property back to a weaker declaration, as in Chrome, or to `unset` without one:

- `revert` rolls back to the browser's default style.
- `revert-layer` rolls back to the cascade layer below, whatever the declaration's importance.
- `revert-rule` rolls back to the rule below, past both importance levels of its own rule.

They work on custom properties and in `all` too.

```css
@layer base {
  .card {
    color: navy;
  }
}
.card {
  color: red;
}
.card.quiet {
  color: revert-layer; /* navy */
}
```

### Validate and compute lengths as Chrome does

CSS text now reads lengths the way Chrome does.

- `letter-spacing: normal` and `word-spacing: normal` set no extra spacing. `auto` is invalid for them and for `text-indent`, so the declaration is dropped.
- A negative `line-height` is invalid, also inside the `font` shorthand.
- A `font-size` calculation that comes out negative is `0px`.
- A unitless number other than `0` is no longer a length in px. `font-size: 12` and `text-indent: 5` are dropped. SVG attributes and the properties Chrome parses like them, such as `stroke-width`, `r`, and `stroke-dasharray`, still take one.
- A gradient stop takes no unitless number other than `0`. Nor does a `blur()` radius, even in an SVG `filter` attribute. A `polygon()` vertex needs both coordinates.
- `calc(10% + 2em)` computes its `em` part to px on the element that declares it, so children inherit `calc(10% + 32px)`. A percentage or calculated `line-height` computes to px against the element's own font size.
- `lh` resolves against the element's own font size and line height, not its parent's.

Numbers in a JSX style object still work. A number becomes px unless the property takes a bare number, as React writes it. The SVG serializer in `@takumi-rs/helpers` now writes `px` after a number in a `style` object, as React DOM does.

```css
.card {
  font-size: 20px;
  line-height: 1.5;
  /* Before: 24px, from the parent's 16px font */
  /* After: 30px */
  height: 1lh;
}
```

### Migration

Write a unit after a length in CSS text, such as in `font-size` or `text-indent`, since a unitless length other than `0` now drops the declaration. SVG attributes and the SVG properties listed above still take a bare number.

```diff
- font-size: 12;
+ font-size: 12px;
```

### Tailwind rings, stacked shadows, and corner gradients

Classes that takumi dropped or drew differently from Tailwind now render as Tailwind's CSS does.

- `ring`, `ring-<width>`, `ring-<color>`, `ring-inset`, `ring-offset-<width>`, `ring-offset-<color>`, `inset-ring`, `inset-ring-<width>`, `inset-ring-<color>`, `inset-shadow-<color>`, and `inset-shadow-[…]` now work.
- Shadow, inset shadow, ring, and inset ring utilities stack in one `box-shadow` in Tailwind's order instead of replacing each other.
- `bg-linear-to-tr` and the other corner directions point at the box's corner as `to top right` does, instead of at a fixed 45° angle.
- Gradients read `/srgb`, `/oklch`, `/longer`, and the other interpolation modifiers.
- `bg-linear-[…]`, `bg-radial-[…]`, and `bg-conic-[…]` take an arbitrary position.
- A bare `drop-shadow` draws both of Tailwind's layers.

```html
<div
  tw="shadow-lg ring-2 ring-sky-500 ring-offset-2 bg-linear-to-tr from-indigo-600 to-fuchsia-500"
></div>
<!-- Before: the ring classes were dropped, and the gradient ran at 45° -->
<!-- After: the ring draws around the shadow, and the gradient runs toward the top right corner -->
```

### `dir="auto"` takes one direction from its text, as in Chrome

An element with `dir="auto"`, and a `<bdi>`, now takes its `direction` and `:dir()` from the first strong character of its text. It skips `<bdi>`, `<script>`, `<style>`, `<textarea>`, and descendants with a `dir` of `ltr`, `rtl`, or `auto`. Before, each paragraph inside it took its own direction, and `:dir()` read its parent's. A tel input keeps `ltr` under an `rtl` parent.

### Element language and JSX `<select>` follow Chrome and React DOM

- An SVG element with both `xml:lang` and `lang` takes its language from `xml:lang`, in either order, as Chrome does.
- `:lang()` matches the render's `lang` option when no ancestor sets `lang`, as Chrome matches the document's language.
- `:lang()` in an inline `<svg>` reads its HTML ancestors' `lang` as written, so a malformed `lang="en_US"` matches nothing, as in Chrome.
- A JSX `<select>` with `value` or `defaultValue` marks the options it names as `selected`, as React DOM's server renderer does.

```tsx
<select defaultValue="b">
  <option value="a">A</option>
  <option value="b">B</option>
</select>
// Before: neither option has `selected`, so `option:checked` matches A
// After: B has `selected`, so `option:checked` matches B
```

### Align `th` cells with the `text-align` of their row

A `th` cell is centered only when its row's `text-align` is the initial value, as in a browser. Under a row or table with `text-align: right`, `left`, `end`, or `justify`, the cell now takes that alignment instead of staying centered.

### Support Tailwind's `@container`, `@sm:`, `rtl:`, `ltr:`, `dark:`, and `print:`

The `tw` prop now reads these Tailwind v4 utilities and variants, as Tailwind compiles them:

- `@container` sets `container-type`, and `@container/name` also sets `container-name`.
- `@sm:`, `@min-md:`, `@max-lg:`, and `@min-[400px]:` apply while the nearest inline-size container meets the width, `@sm/name:` asks the container with that name, and `@sm:@max-md:` applies within the range.
- `rtl:` and `ltr:` follow the element's direction, including `dir="auto"`, and also apply anywhere inside an element with that `dir`, as in Tailwind.
- `portrait:`, `landscape:`, `dark:`, and `print:` follow the render's viewport, color scheme, and output.

```tsx
<div tw="@container">
  <div tw="flex flex-col @md:flex-row rtl:text-right">…</div>
</div>
```

A named width such as `@md:` uses Tailwind's default `--container-md`, which a stylesheet's `--container-*` does not change.

### Translucent gradient stops in SVG and PDF output round exactly

A translucent gradient stop that `takumi-svg` and `takumi-pdf` write out now converts back from premultiplied alpha with exact rounding. A channel that falls on an exact half now rounds up, so a stop that came out as `#007fff` is now `#0080ff`.

### Parse every viewport and container unit as its own unit

`svi`, `svb`, `svmin`, `svmax` and their `lv` and `dv` counterparts now parse.

`dvw`, `svw`, `lvw`, `vi`, `vb`, `cqi`, `cqb` and the rest keep their own name when serialized, as in Chrome, instead of turning into `vw`, `vh`, `cqw` or `cqh`:

```diff
- width: 12vw
+ width: 12dvw
```

A Tailwind breakpoint now takes every length the media query it compiles to takes, `(width >= …)` for `min-` and `(width < …)` for `max-`:

- An arbitrary breakpoint such as `min-[50dvw]:` takes `cm`, `calc()` and every other length. Before, it took only `px`, `rem`, `em` and the units that parsed as `vw`: `vw`, `dvw`, `svw`, `lvw` and `vi`.
- A `--breakpoint-*` override takes the same lengths. Before, it took only `px`, `rem` and the same `vw` units.
- A percentage is not a length here, even inside `calc()`, so `min-[calc(50%+10px)]:` is ignored, as Chrome ignores `(min-width: calc(50% + 10px))`.

```html
<!-- Before: ignored. After: applies from 10cm (378px) up -->
<div tw="min-[10cm]:block"></div>
```

```css
:root {
  /* Before: ignored. After: md: applies from 50rem + 2px up */
  --breakpoint-md: calc(50rem + 2px);
}
```

A media query's `em`, `ex`, `ch` and `lh` now resolve in CSS px at any device pixel ratio, and so does a breakpoint's. With the default 16px viewport font, `40em` means 640 CSS px in both `(max-width: 40em)` and `max-[40em]:`, as in Chrome.

### Migration

`Length` gains a variant for each new unit, and `dvw`, `svw`, `lvw`, `vi`, `vb` and the rest parse to their own variant instead of `Vw`, `Vh`, `CqW` or `CqH`. A `match` on `Length` needs arms for them:

```diff
  match length {
    Length::Vw(value) => viewport_width * value / 100.0,
+   Length::Dvw(value) | Length::Svw(value) | Length::Lvw(value) => viewport_width * value / 100.0,
    // …
  }
```

### `@property` judges `initial-value` by its units, as Chrome does

An `@property` rule now accepts an `initial-value` in viewport units such as `100vw`, which it used to drop. It now drops one that uses a font or container unit even where a `calc()` cancels it, such as `calc(1ex - 1em + 1px)`, which it used to accept.

```css
@property --gutter {
  syntax: "<length>";
  inherits: false;
  initial-value: 5vw;
  /* Before: the rule was dropped */
  /* After: --gutter starts at 5vw */
}
```

A registered length that puts a font unit inside a math function, such as `--x: calc(2em + 1px)` used by `font-size: var(--x)`, now makes a cycle as a bare `2em` does, as in Chrome. It used to size the font from the value instead.

### `graphemeImages` draws a grapheme as an image of your own

The new `graphemeImages` option maps a grapheme to the image drawn in its place, whatever the fonts draw. It takes the same shape as satori's option of that name, so satori code carries over. The `src` can be a URL, a `data:` URI, or SVG markup.

```tsx
await render(<div>Ship it 🚀</div>, {
  graphemeImages: { "🚀": "https://example.com/rocket.svg" },
});
```

The image draws one em tall and keeps its aspect ratio, with 0.1em of space before it, 0.05em after it, and its bottom 0.1em below the baseline. Shadows and `background-clip: text` take its alpha. In PDF, an SVG image casts no blurred `text-shadow`.

In Rust, the option builders take `grapheme_images`, a `GraphemeImages` collected from `(grapheme, src)` pairs.

### Accept `default` as a CSS cascade layer name, and reserve `revert-rule` in counter names, unquoted family names, and `color-scheme`

Rules in `@layer default` now take part in the cascade, as do layer order statements such as `@layer reset, default;`, nested names such as `theme.default`, and structured CSS layer entries.

Counter names, unquoted `@font-face` family names, and `color-scheme` keywords now reject `revert-rule` like the other CSS-wide keywords.

### Migration

Rename a counter or `color-scheme` keyword named `revert-rule`, and quote a family named `revert-rule`.

```diff
- counter-reset: revert-rule;
+ counter-reset: revert-rule-count;
- color-scheme: revert-rule dark;
+ color-scheme: dark;
- @font-face { font-family: revert-rule; src: url(font.woff2); }
+ @font-face { font-family: "revert-rule"; src: url(font.woff2); }
```

### Lengths write their numbers as Chrome does

A length now serializes its number as Blink's `CSSNumericLiteralValue` does: six significant digits, and an exponent past six integer digits. A registered `<length>` or `<length-percentage>` custom property computes to the same form.

```css
/* Before: 1.2345679px. After: 1.23457px */
margin-left: 1.23456789px;
/* Before: 10000000px. After: 1e+07px */
margin-left: 10000000px;
```

### Rotations past a full turn animate

An angle now keeps the degrees you write, as in Chrome, so animations interpolate the number itself instead of the shorter way round. `rotate(360deg)` turns once and `rotate(720deg)` turns twice, where both used to stand still. The same applies to `rotate`, `skew()`, `hue-rotate()`, and `offset-rotate`.

`animate-spin` now uses Tailwind's own keyframes, a single `to { transform: rotate(360deg) }`.

`font-style: oblique 350deg` is now invalid, as in Chrome, instead of reading as `-10deg`.

```css
@keyframes turn {
  to {
    transform: rotate(360deg);
  }
}
/* Before: no rotation at any point */
/* After: 90deg a quarter of the way through */
```

### Migration

Write an oblique angle within ±90deg.

```diff
- font-style: oblique 350deg;
+ font-style: oblique -10deg;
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

### Closed rects and dashed paths stroke closer to Chromium

Strokes of closed rects and dashed paths now follow Chromium in these cases:

- A closed rect strokes into an outer rect with mitered, bevelled, or rounded corners and an inner rect where the stroke leaves a hole, so its edges can shade a colour level differently.
- A dashed stroke with extremely many tiny dashes draws as a solid stroke instead of disappearing.
- A PDF form around a dashed stroke covers a square cap that reaches past a corner.

`takumi_core::path` gains `Path::rect_contour`, which returns the rect a path of lines traces as a `RectContour`, or `None` when the path is not one rect.

```rust
use takumi_core::path::PathBuilder;

let mut builder = PathBuilder::new();

builder.move_to(0.0, 0.0);
builder.line_to(10.0, 0.0);
builder.line_to(10.0, 5.0);
builder.line_to(0.0, 5.0);
builder.close();

if let Some(contour) = builder.finish().and_then(|path| path.rect_contour()) {
  assert!(contour.closed);
  assert_eq!(contour.rect.width(), 10.0);
}
```

### Trim takumi-core's public API to what callers use

takumi-core no longer exposes helpers that only its own renderers call. None of them is reachable from the `takumi` crate's `prelude`.

- `blur_rgba` and `BoxPainter::paints_decorations` are removed.
- These are crate-internal now: `Size::zip_map`, `ComputedLayout::padding_box_width` and `padding_box_height`, `MatchedDeclarationsView::layered_normal` and `unlayered_normal`, and the painter's `block_placement`, `line_baselines`, `background_fragments`, `in_layer`, `paint_glyphs`, and both `paint_mask` methods.
- `Affine::transform_vector` and `StyleSheet::has_page_margin_rules` are deprecated and will be removed in v3.

### Migration

Blur with `blur_rgba_axes`, which takes a sigma per axis.

```diff
- blur_rgba(&mut pixels, width, height, sigma);
+ blur_rgba_axes(&mut pixels, width, height, Point { x: sigma, y: sigma });
```

### `[dir]` and `img[src]` match elements parsed from HTML

Attribute selectors on `dir` and on an `<img>`'s `src` used to match only nodes built with JSX. `dir="auto"` in JSX also no longer fails the render.

```tsx
<div dir="auto">{name}</div>
// Before: the render fails with `unknown variant auto`
// After: it renders, with its direction taken from its text
```

### Rounded borders no longer show a hairline at their corners

When a box has `border-radius` and an opaque border on every side that is neither dotted nor dashed, it now paints as Chrome does:

- Its `background` stops inside the border, halfway in or a sixth of the way for a double border, so no arc of it shows along the outer edge.
- A cell of a table with `border-collapse: collapse` keeps its whole background, since it paints no border of its own.
- An outer `box-shadow` under an opaque `background-color` reaches a pixel under the border, so what sits behind the shadow no longer shows at the border's edge.

### Tailwind preference variants and breakpoint order

`motion-safe:`, `motion-reduce:`, `contrast-more:`, `contrast-less:`, `forced-colors:`, and `inverted-colors:` now apply as in a default Chrome, and `not-hover:`, `not-focus:`, and the other `not-` variants of a state no static render is in apply. `min-[900px]:` and `sm:` now sort by unit before width as Tailwind does, and `min-*` and `max-*` no longer both match at a fractional width.

### Repeated COLR emoji render faster, and their edges can shift slightly

Text drawn from a COLR color font, such as Twemoji's, can show antialiased edges a few levels different from before, because each layer now sits at the same quarter-pixel positions as a plain glyph. Each layer's mask is also cached for its size and subpixel position, so a repeated emoji renders faster.

### Migration

In Rust, `ResolvedColorLayer` has a new `cache_signature` field, the hash of its `paths` that keys the layer's mask. A struct literal sets it from the paths:

```diff
  ResolvedColorLayer {
+   cache_signature: PathCommand::digest(&paths),
    paths,
    palette_index,
    alpha,
  }
```

### Compute math functions into a non-negative property's range

A math function now computes to 0 or more in these properties, as in Chrome:

- `width`, `height`, `min-width`, `min-height`, `max-width` and `max-height`
- the `padding` longhands and the `border-*-width` longhands
- `font-size` and `line-height`
- the SVG `r`, `rx`, `ry` and `stroke-width`

For example, `width: calc(1px * -infinity)` computes to `0px`, and `padding-left: calc(10% - 100px)` no longer resolves to a negative padding. Other properties, such as `row-gap`, still keep a negative result.

### Whole percentages resolve exactly

A whole-number percentage such as `30%` now parses as exactly 30, as in Chromium, where it used to come out a hair above. A dashed SVG stroke with percentage lengths now matches the same stroke written in pixels, and an SVG filter region of `60%` no longer leaves a faint line past its edge.

### Breaking a line no longer panics on some Arabic text

Text whose last safe break fell after the chosen line break, such as a line of Arabic tatweels mixed with punctuation, used to panic during layout. With `panic = "abort"` in the Node.js bindings, that ended the whole process. The line end now shapes again from the start of the line.

### Gradients under rounded corners blend as in Chromium

A gradient background on a box with `border-radius` now draws through the rounded corners as Chromium does, so a translucent gradient there, dithered or not, comes closer to Chromium's colors.

A `border-box` background under rounded corners also blends its color and images together before the corners clip them once, as Chromium does, when:

- the box has a border that paints, or
- the top image does not cover a color or another image beneath it.

A repeating background under a scale, a rotation, or a fractional translation no longer shows seams between its tiles. Each background layer also clips to the rounded corners on its own, as Chromium does.

### WOFF2 fonts decode faster and in less memory in native builds

Registering a large CJK WOFF2 font such as Noto Sans TC takes about 30% less time in native builds, and decoding it peaks at 1.8 times the decoded font's size instead of 2.9 times. Registering a WOFF2 file now fails with `FontError::Woff` when the file:

- would take more than 100 times its own size, or more than 128 MiB, to decode
- repeats a table tag within one font
- declares a metadata or private data block that runs past its end

### Remove `BorderProperties::is_uniform_all_sides_style`

Nothing in takumi called it. Code that did can compare the four widths and styles itself.

### Relative colours keep their channels, and `color-mix()` defaults to Oklab

- `hsl(from white 120 50 50)` keeps the hue it is written with and resolves to the same green as in Chrome, where a powerless origin hue had dropped it to zero.
- `color-mix(red, blue)` mixes in Oklab as in Chrome, and a mix in Oklab serializes without the `in oklab,` it implies.

### Parse each style sheet on its own

`StyleSheet::parse_list` and its variants parse each sheet separately, as Chrome does, so an unclosed comment or block in one `<style>` element no longer swallows the sheets after it. Their rules still apply in order, and `@layer` order still carries from one sheet to the next.

### Stop a box at the top of a page from painting a line on the page before

A box that starts a page no longer paints a thin line along the bottom of the page before it when the page area is not a whole number of pixels, such as an A4 page of 793.7 × 1122.52 px.

The page area now rounds up to whole pixels, as in Chromium:

- Content lays out on the rounded area, and PDF pages clip to it. The PDF page size does not change.
- Page images take the rounded size, so they can be a pixel larger.
- Viewport units take the rounded area too, so `vh` can be a pixel taller than in Chromium.

### SVG images shade edges and gradients closer to Chromium

SVG images in raster output shade a few pixels differently, as Chromium does:

- A shape edge that falls between pixels can shade a pixel 1 to 2 levels differently from before.
- A padded gradient with a hard stop at its start paints the first stop's colour before it.
- A `pixelated` image whose texel edges land on pixel centers takes the texel before the edge.
- A `rect` without radii fills as a rect, so a fractional edge shades its pixel by the area the rect covers.

### Migration

`SvgOp::Draw` has a new `rect` field. Set it to `true` only when `path` outlines a `rect` without radii, which then fills as a rect. Set it to `false` for any other path.

```diff
  SvgOp::Draw {
    path,
    fill,
    stroke,
    anti_alias,
+   rect: false,
  }
```

### `lang` keeps the text it is written with

An element keeps its `lang` attribute as written, so `[lang]` selectors and `attr(lang)` read the same text as in a browser. A `lang` that is not a language tag takumi reads, such as `lang=""`, stays an attribute instead of being dropped or failing the render. A number `id` or `lang` in JSX is written as text, as React DOM writes it.

An empty or invalid `lang` also stops the language inherited from the parent, as in Chrome. `:lang()` takes one identifier, so `:lang(en, fr)` and `:lang("en")` drop their rule, and it never matches a malformed `lang` such as `en-`.

```html
<p lang="EN_us">Hello</p>
<!-- Before: `[lang="EN_us"]` misses it, and `attr(lang)` reads `en-US` -->
<!-- After: both read `EN_us` -->
```

### Strokes and dashes are outlined closer to Chromium

Strokes, dashed and dotted borders, and SVG strokes now follow Chromium's outlines more closely. A curve that doubles back on itself gets a rounded point where it turns, a dashed line of no length whose pattern starts in a dash draws its round or square cap, and the edges of round caps and joins can shift by a few colour levels. `takumi_core::path` gains `Path::stroke`, `Path::dash`, `Stroke`, and `StrokeDash`, which outline a path for any backend to fill.

```rust
use takumi_core::{
  path::{PathBuilder, Stroke, StrokeDash},
  style::LineCap,
};

let mut builder = PathBuilder::new();

builder.move_to(0.0, 10.0);
builder.line_to(100.0, 10.0);

let stroke = Stroke {
  width: 4.0,
  line_cap: LineCap::Round,
  ..Stroke::default()
};
let outline = builder
  .finish()
  .zip(StrokeDash::new(vec![8.0, 4.0], 0.0))
  .and_then(|(path, dash)| path.dash(&dash, 1.0))
  .and_then(|dashed| dashed.stroke(&stroke, 1.0));
```

### The WebAssembly packages read WOFF fonts

`@takumi-rs/wasm` and the other WebAssembly packages now register WOFF fonts, which used to fail with `This build cannot read WOFF fonts`. A WOFF file whose tables claim more decompressed bytes than their compressed data can hold, or that would decode past 128 MiB, now fails with `FontError::Woff` instead of reserving that memory up front.

### A `repeat()` count in a grid template can be a `calc()`

`repeat()` in `grid-template-columns` and `grid-template-rows` now takes a math function for its count, as Chrome does. The template used to be dropped.

```css
grid-template-columns: repeat(calc(6 / 2), 10px);
/* Before: the declaration was ignored, so the grid had one column */
/* After: three 10px columns */
```

The count now follows Chrome's rules:

- A written count must be a whole number of at least 1. `repeat(2.5, 10px)` is invalid, where it used to repeat twice.
- A math function rounds to a whole number, and one below 1, such as `calc(0.2)`, repeats once.
- A count above 65535 repeats in full, up to 10,000,000 tracks in all. It used to wrap around, so `repeat(70000, 1px)` made 4464 columns.

### Migration

`GridRepetitionCount::Count` holds a `u32` instead of a `u16`.

```diff
- GridRepetitionCount::Count(3u16)
+ GridRepetitionCount::Count(3u32)
```

### A flex gap at a page break no longer opens the next page

In a PDF, when a page break falls between two flex items or two flex lines, the `gap` between them is left out, as in Chrome's print. The item after the break now starts at the top of the next page instead of one `gap` lower. This holds for a forced break such as `break-before: page` and for an item or line that moves to the next page because it does not fit.

### Animations sample their keyframes as browsers do

- A property that a middle keyframe leaves out interpolates between the keyframes that declare it, instead of passing through the element's own value.
- An `animation-timing-function` declared in a keyframe eases the interval that keyframe starts.
- A repeating animation shows the start of its next iteration at a boundary, so `1s infinite` at 1000ms draws its first keyframe.
- A zero-duration animation applies only with `animation-fill-mode: forwards` or `both`.
- A keyframe declaration marked `!important` is invalid, so the animation leaves that property alone.
- An animation with `animation-play-state: paused` stays at its start whatever `timeMs` is. To hold a fixed frame, pick it with a negative `animation-delay`.
- `steps()` in a reversed animation lands on the step Chrome shows before it starts and after it ends.
- `animation-iteration-count: 0` with `forwards` fill shows the first keyframe instead of the last.
- Two keyframes at one offset with different timing functions each ease only the properties they declare.
- `@keyframes` names match case-sensitively, so `animation-name: Fade` no longer runs `@keyframes fade`.

```css
@keyframes grow {
  0% {
    width: 0;
    opacity: 0;
  }
  50% {
    opacity: 1;
  }
  100% {
    width: 100px;
    opacity: 0;
  }
}
/* At 25%, before: width eases toward the element's own width */
/* At 25%, after: width is 25px */
```

### Require a unit on a `<time>`

A unitless `0` is no longer a `<time>`, as in Chrome. `animation-duration: 0` and `animation-delay: 0` are invalid, a registered `<time>` custom property rejects `0`, and `animation: 0 fade` reads the `0` as the iteration count:

```diff
- animation: 0 fade   /* a duration of 0s, played once */
+ animation: 0 fade   /* the initial duration, played 0 times */
```

### Name the expected shape when an image source or `css` entry has the wrong type

An image `src` or a `css` entry of the wrong type, such as a number, now reports the shape it expected, for example ``invalid type: integer `5`, expected a URL, image bytes, or raw RGBA pixels``, instead of `data did not match any variant of untagged enum`.

```text
// Input: { src: 5 }
// Before: data did not match any variant of untagged enum ImageSourceInput
// After: invalid type: integer `5`, expected a URL, image bytes, or raw RGBA pixels

// Input: { css: [5] }
// Before: data did not match any variant of untagged enum CssSource
// After: invalid type: integer `5`, expected stylesheet text or a rule object
```

A rule object still accepts and rejects the same keys, `null` included.

### Interpolate registered numbers as Chrome does

A registered `<number>`, `<integer>`, `<percentage>` or `<angle>` custom property now blends through the same weighted sum as `<time>` and `<resolution>`, as Chrome does. Endpoints whose difference overflows still blend, and an `<integer>` rounds a half away from zero:

```diff
- --i: -1   /* halfway from -2 to -1 */
+ --i: -2
```

These values now keep double precision, so an easing that overshoots past the float range gives a number instead of `inf`. The element still reads the sample capped at the float range, because the cascade parses it again as a literal, where Chrome keeps the 6e+38 it interpolates. They also compute and serialize as in Chrome:

- A large number serializes in exponent form, so `1e20` computes to `1e+20` instead of `100000000000000000000`.
- An `<integer>` written as a literal stays an integer, and one computed from a math function serializes as a number, so `calc(3000000)` computes to `3e+06`.
- An angle clamps to `2.86708e+15deg`.
- A math function can read the element's font, so `calc(1em / 1px)` computes to the font size in px.

```diff
  /* --n from 0 to 3e38, sampled where the easing reaches 2 */
- --n: inf
+ --n: 3.40282e+38
```

### Transformed masks draw smoothly

A `mask-image` on a scaled or rotated element now draws the way its background images do, as in Chrome. The mask is sampled smoothly and its edges are anti-aliased, so gradients no longer step at each mask pixel and stripes and rounded corners no longer show jagged edges. Untransformed masks render exactly as before.

## takumi-core@0.39.0

### `grid-row` and `grid-column` resolve named lines

A grid item placed by a line name, such as `grid-column: content-start / content-end` or `span gutter`, now lands on the named line. `span name` used to count as `span 1`, and `span 0` and negative spans are rejected, as in Chromium.

```css
.page {
  display: grid;
  grid-template-columns: [full-start] 1fr [content-start] 60ch [content-end] 1fr [full-end];
}

.wide {
  grid-column: full;
}
```

### Grids lay their items out in subgrids

`grid-template-columns: subgrid` and `grid-template-rows: subgrid` used to lay out as `none`, so a nested grid sized its own tracks. A subgrid now takes the tracks it spans from its parent, its items size those tracks alongside the parent's, and its line names, areas, and `<line-name-list>` resolve against them. A subgrid's own `gap` replaces the parent's in its span.

```css
.cards {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
}
.card {
  display: grid;
  grid-row: span 3;
  grid-template-rows: subgrid;
}
```

## takumi-core@0.38.0

### `<button>` draws as a button

A `<button>` had no default style, so it laid out as inline text: `width` did nothing, a background drew only behind its text, and its label sat at the start. It now takes Chromium's default button style, an inline block with a centered label, `padding: 1px 6px`, a 2px outset border, and a light gray background, which an author's styles override. A disabled button fades as in Chromium.

```html
<button style="width: 200px; background: #4338ca; color: #fff">Sign up</button>
```

```diff
- A 79px box behind the label "Sign up", with the label at the start
+ A 200px button with "Sign up" centered in it
```

### An `@page` rule's `size` no longer warns as an unsupported property

`size` in an `@page` rule, including the one `takumi pdf --page` writes, set the page size and also raised a warning, so `--deny-warnings` failed on a valid document. It now sets the page size without a warning.

```diff
  $ takumi pdf report.html -o report.pdf --page A4 --deny-warnings
- warning: ignored the property `size` at line 1, column 6 of its style sheet or `style` attribute, since takumi does not support it. Check its spelling.
- error: `--deny-warnings` is set and the command raised 1 warning, so it wrote nothing.
```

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

### Text fields and `--list-resources` no longer warn of a missing font

A page with a text `<input>` warned that no face is loaded for `Arial`, since the default style of a text field named it, so `--deny-warnings` failed on any page with one. The default style now names `system-ui`, which draws in the same font when no Arial is loaded. `takumi --list-resources` no longer warns that an `@font-face` family is missing either.

```diff
  $ takumi image signup.html -o signup.png --deny-warnings
- warning: no face is loaded for font-family "Arial", so text falls back to the next family that has one. Load the font, or check the name in font-family.
```

### `dir`, `<bdi>`, and `<bdo>` isolate their text as in a browser

An element with a `dir` attribute and a `<bdi>` now isolate their text from the text around them, and a `<bdo>` overrides the order of its text. `dir="auto"` and `<bdi>` also take their direction from their content. This follows the HTML default styles, so a date in a `<bdi>` or in an element with `dir="ltr"` keeps its order next to Arabic text.

```html
<p dir="rtl">التاريخ: <bdi>2026-11-19</bdi></p>
```

- Before, the date drew as `19-11-2026`, since the `<bdi>` did not isolate it from the Arabic before it.
- Now it draws as `2026-11-19`, as in a browser.
- A date with no isolating element still reorders after Arabic text, as it does in a browser.

### A `font-family` whose first family never loads now warns

When no loaded face provides the first family a `font-family` names, takumi logs a warning that names it. The `takumi` CLI prints it and fails on it under `--deny-warnings`. The JS and WASM bindings keep their own warning for a family no font provides. Generic families, `-apple-system`, and `BlinkMacSystemFont` never warn, and missing later families stay at debug level.

```sh
$ takumi image card.html -o card.png
warning: no face is loaded for font-family "Playfair Display", so text falls back to the next family that has one. Load the font, or check the name in font-family.
```

## takumi-core@0.37.0

### Content after a box that overflows a page starts below the overflow

In a paged PDF, a box at the top of a page can reach past the page's end, such as a flex row whose item margin runs past it. The content after that box started at the top of the next page and drew over the overflow. It now starts below the overflow, as in Chromium.

### `@page` rules style the page and draw page-margin boxes, such as `@bottom-center`

A paged PDF now reads more of an `@page` rule than `size` and `margin`. The rule styles the page itself, and a page-margin rule nested in it draws its `content` in that part of the margin.

```css
@page {
  margin: 20mm 15mm;
  border: 0.5pt solid #94a3b8;
  background: #f8fafc;

  @bottom-center {
    content: "Page " counter(page) " of " counter(pages);
  }
}
```

- `background` covers the whole page, margins included.
- `border` and `padding` lie inside the margins, around the area the content flows in.
- `width` and `height` size the page's box, and `auto` margins center a smaller box on the page. They include the border and padding. Set `box-sizing: content-box` to measure them as Chromium does.
- Each of the 16 page-margin rules, such as `@top-left` and `@bottom-right-corner`, takes strings, images, `counter(page)`, and `counter(pages)` in `content`. The boxes inherit `font` and `color` from the `@page` rule and draw in the margin without growing it.

### `Fonts::with_system_fonts` replaces `FontResource::last_resort`

`Fonts::with_system_fonts` creates a `Fonts` with the fonts it is given installed as system fonts, the fonts a renderer starts with.

Lookup and removal by family name treat system fonts differently from registered fonts:

- A family name reaches a system font only when no registered font has that name.
- `unregister_family` never removes a system font.

Font fallback tries the system fonts last, as it did `last_resort` fonts:

- By default, they come after every registered family.
- A snapshot from `snapshot_with_fallbacks` tries only the families it lists before the system fonts.
- A system family that the snapshot lists by name draws at its place in that list.
- For an emoji, fallback tries every color font before any monochrome one, so a color system font can draw an emoji before a monochrome registered font.

```rust
let mut fonts = Fonts::with_system_fonts([FontResource::new(geist).override_info(FontOverride {
  family_name: Some("Geist".into()),
  ..Default::default()
})])?;

// A font registered as Geist draws first. The system Geist draws a character it lacks
// when no other registered font has that character.
fonts.register(FontResource::new(geist_cyrillic).override_info(FontOverride {
  family_name: Some("Geist".into()),
  ..Default::default()
}))?;
```

A system font joins no generic family, so `generic_family` on a font passed to `with_system_fonts` does nothing.

### Migration

`FontResource::last_resort` is removed. Pass those fonts to `Fonts::with_system_fonts` when you create the `Fonts`, instead of registering them.

```diff
- let mut fonts = Fonts::default();
- fonts.register(FontResource::new(geist).last_resort())?;
+ let mut fonts = Fonts::with_system_fonts([FontResource::new(geist)])?;
```

### See what a renderer's cache holds

`Renderer`, `PdfRenderer`, and `Painter` have `cacheStats()`, which reports the bytes the pool holds and how lookups of each kind went.

```ts
const { memory, images } = renderer.cacheStats();
console.log(memory.current, memory.high);
console.log(images.hits, images.misses, images.evictions);
```

`takumi-js` exports `cacheStats` for the renderer that `render` and the other functions share. It returns `undefined` until the first render creates that renderer. In Rust, `Cache::stats` does the same for a `Cache`.

### `FromHtmlOptions` can parse a fragment as a whole document

The `document` option of `FromHtmlOptions` parses the source as a browser opens an HTML file, with `html` and `body` elements, even when it starts with neither a doctype nor `<html>`. Rules such as `body { font-family: … }` then match. Without it, such a source still parses as a fragment.

```rust
let options = FromHtmlOptions::builder().document(true).build();
// The tree has `html`, `head`, and `body`, so the `body` rule matches
let parsed = parse_html("<style>body { margin: 0 }</style><p>Hello</p>", options)?;
let stylesheet = StyleSheet::parse(&parsed.css.join("\n"))?;
// Render `parsed.node` with `.stylesheet(stylesheet.into())`
```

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

### An image whose header claims too many pixels fails to load instead of aborting a PDF

A PNG or WebP whose header claims an edge longer than 8192 pixels, the limit every decode already enforced, now fails to load like any other undecodable image. A PDF used to embed such a PNG as is and abort the whole process when it sized a buffer from that header.

### `paint-order: stroke` draws `-webkit-text-stroke` under the text

On HTML text, `paint-order: stroke` or `stroke fill` now draws the stroke first and the fill on top, as Chrome does, so a thick outline no longer eats into the letters. Images, SVG output, PDFs, and the paint tree all follow it.

```css
h1 {
  -webkit-text-stroke: 8px black;
  paint-order: stroke;
}
```

- The fill and the stroke each paint over a whole run, as in Chrome. With `normal`, a letter's fill no longer covers the previous letter's stroke where they overlap.
- `PaintOrder::text_phases` returns the order, and `InlineBrush` carries the run's `paint_order`.

### An `offset-path` with huge coordinates renders instead of panicking

A `path()` in `offset-path` whose coordinates run into the quintillions, as generated or user-supplied paths can, panicked while measuring its length. It now measures, and a percentage `offset-distance` lands at that share of the whole path instead of near its start.

### A positioned or stacking inline element paints as a layer of its own

A `display: inline` element now paints as a layer of its own, as Chrome paints it, when any of these hold. At `opacity: 0` it paints nothing at all, whatever else holds.

- `position` is not `static`
- `opacity` is below 1
- `filter` or `backdrop-filter` is not `none`
- `mix-blend-mode` is not `normal`
- `isolation` is `isolate`
- `clip-path` or `mask` is not `none`

Its backgrounds, its text, and the boxes inside it, floats and inline-blocks included, composite together after the content around it. Before, `opacity` faded each line and each text run on its own, and the other properties did nothing.

```html
<!-- Before: each line and each text run fades on its own -->
<!-- After: the whole element fades as one layer -->
<span style="opacity: 0.5; background: gold">A span that wraps onto a second line</span>
```

- The layer's box is the union of the element's line boxes. This approximates Chrome, where each line's box stays apart.
- A text node with a style of its own now opens an inline box as a span does.
- In the paint tree, such an element is a box with `effects`, and its line boxes and its own text node are its children.
- `NodePaint::inline_layer`, `InlineLayer`, and `OwnContent::InlineLayer` are new.

### Migration

`InlineBrush` no longer has an `opacity` field, since an inline element's `opacity` no longer applies per text run. It applies once, to the layer of the `NodePaint` whose `inline_layer` is set. In the paint tree, that element's box holds the value in `effects.opacity`.

```diff
- let opacity = brush.opacity;
+ let opacity = match &node.kind {
+   NodeKind::Box { effects: Some(effects), .. } => effects.opacity,
+   _ => 1.0,
+ };
```

Here `node` is the element's `PaintNode` in the paint tree.

### A JSX `<svg>` or `<img>` sized with `"100%"` or `"24px"` draws at that size

A JSX `<svg>` or `<img>` whose `width` or `height` was a string with a unit, such as `"100%"`, `"2em"`, or `"24px"`, drew nothing. It now draws at that size, as the same markup passed as HTML does.

```tsx
<div style={{ display: "flex", width: 200, height: 100 }}>
  <svg width="100%" height="50%" viewBox="0 0 2 1">
    …
  </svg>
</div>
// Before: the svg draws nothing
// After: the svg's box is 200 × 50, since a percentage resolves against the containing block
```

- An `<svg>` reads `width` and `height` as CSS lengths, such as `2em`, and ignores a negative one.
- An `<img>` reads them as HTML does, as pixels or a percentage, so `width="2em"` is 2 pixels.

### A font registered under the built-in Geist's name draws before it

A font registered as `Geist` used to lose to the built-in Geist at weights 300 to 800, so its Cyrillic and Latin Extended characters drew as boxes. A family now reaches its last-resort faces only when no other face has it, and font fallback still reaches them after every registered family.

### A style value Takumi cannot read is ignored instead of failing the render

A node's `style` object now drops a declaration whose value is invalid, such as a negative `height`, and renders the rest, as a browser does with a `style` attribute. Where a render used to reject, `console.warn` now prints the same message after `takumi: ignoring`, and in Rust the message is a `log` warning under the `takumi::style` target.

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

### An `svg` element embedded in SVG output takes the host's color whenever it draws with it

In SVG output, an embedded `svg` element that draws with `currentColor` now carries the host's `color` on its root, so a viewer draws it as takumi does. Before, it got the color only when its markup spelled out `currentColor`.

### Migration

`SvgSource::source_with_current_color` is removed.

```diff
- let markup = source.source_with_current_color(color);
+ let markup = source.embedded_source(&host, viewport);
```

### A floated flex or grid item breaks across pages as any other item

`float` does not apply to a flex or grid item, but in a PDF an item with `float: left` or `float: right` was still treated as a float when pages broke. Its `break-after` was dropped, and the container's background could stop short on the next page. Such an item now lays out and breaks as any other item, as in Chromium.

### A box moved to the next page by `break-before: page` keeps its text

A paged PDF, or the pages `takumi-raster`'s `render_pages` streams, could lose the text of a box with `break-before: page` that came right after a flex container spanning several pages. The page that holds the box now matches the same document rendered in one pass.

### `break-after: page` breaks once when an absolute box inside runs onto the next page

In a PDF, when an absolutely positioned box ran past the page from inside a box with `break-after: page`, the break applied again on the next page, so a float after the box landed a page later than in Chromium. The break now applies once, where the box's content ends.

```html
<!-- The absolute box starts past the bottom of the page -->
<div style="position: relative; break-after: page">
  The box
  <div style="position: absolute; top: 110px">Runs onto the next page</div>
</div>
<div style="float: left">Starts the next page</div>
```

### GIFs, APNGs, and animated WebPs draw at the device pixel ratio, and as backgrounds

With a `devicePixelRatio` above 1, an animated image drew at its CSS size in device pixels. It filled the top-left of its box, and its right column and bottom row streaked across the rest. A single-frame GIF drew the same way. An animated image used as a `background-image` drew nothing at all. Both now draw as a still PNG does.

`ImageSource::dimensions` gives an image's natural size in its own pixels.

### The paint tree lists the elements painting skips

`PaintDocument::unpainted` names each element that painting skips, and why. It lists only the outermost one, since painting skips everything inside it too. These elements have no node, so the list is where you find why one is absent.

```diff
  {
    "steps": [ … ],
+   "unpainted": [
+     { "element": { "path": [0, 1], "tagName": "section" }, "reason": "opacity-zero" }
+   ]
  }
```

- `opacity-zero` marks an element that `opacity: 0` hides.
- `display-none` marks the root element when it has `display: none`.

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

### An `<img>` without a source stays whole across pages

In a PDF, a tall `<img>` with no `src` split across two pages as an empty box. It now moves to the next page whole when it does not fit, as Chromium prints it, and it lays out at the same size as before.

### A negative `calc()` padding clamps to zero

A `padding` written as a `calc()` that comes out negative was applied as a negative padding. It now clamps to zero, as browsers do.

```css
padding: calc(0px - 4px);
/* Before: a padding of -4px */
/* After: a padding of 0 */
```

### Glyphs, Tailwind classes, and `@font-face` faces stay in the render's `Cache`

Two renderers in one process no longer share glyphs, compiled Tailwind classes, `@font-face` faces, or decoration intercepts. Each `Cache` keeps its own glyphs in the pool it shares with every other kind of data. `glyphs(ImageCacheMode::None)` keeps none.

```rust
let cache = CacheOptions::builder().glyphs(ImageCacheMode::None).build();
```

In `@takumi-rs/core` and `@takumi-rs/wasm`, `setGlyphCacheMaxBytes(0)` now keeps no glyphs only in renderers created after the call, and any other size keeps them in the shared pool. In `takumi-js`, it reaches only the renderer behind `render`, not a `Renderer` from `takumi-js/node`.

### Migration

`set_glyph_cache_max_bytes` in `takumi-core` is deprecated. A size of `0` still keeps no glyphs in the caches built after the call, and a larger size no longer bounds them apart.

```diff
- set_glyph_cache_max_bytes(0);
- let cache = CacheOptions::builder().build();
+ let cache = CacheOptions::builder().glyphs(ImageCacheMode::None).build();
```

### An inline element's background and border are a box in the paint tree

In the paint tree, a `display: inline` element with a `background` or `border` now has a box node for each line it sits on, as a `display: inline-block` element already had. The box names the element and holds its `inline-background` and `border` drawables, which the enclosing text node used to hold.

```diff
  $ takumi paint marked.html -o - --detail drawables
      text p 8,16 1184x21 "Some marked text" Geist 16px #000000
        - glyphs text #000000 "Some " at 0,16 line 0 Geist 16px
        - glyphs text #000000 "marked" at 47.3,16 line 0 Geist 16px
        - glyphs text #000000 " text" at 103.48,16 line 0 Geist 16px
-       - fill inline-background …
-       - fill border …
+     box span 54.3,15 57.19x23 border
+       - fill inline-background rect -0.3,0 57x23 #ffff00
+       - fill border path #ff0000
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

### An SVG image no longer takes the host's color, as in Chromium

An SVG drawn by `<img>`, `background-image`, or another image now draws `currentColor` in its own `color`, or black when it sets none. Only an `svg` element takes the `color` of the box it sits in, whether it is inline in HTML, a JSX `<svg>`, or a `Node` with the `svg` tag name.

```html
<div style="color: red">
  <!-- Red before and after -->
  <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="10" fill="currentColor" /></svg>
  <!-- Before: red. After: black -->
  <img src="circle.svg" />
</div>
```

### Migration

To keep an icon in the host's color, render it as an `svg` element, or give its `Node::image` the `svg` tag name.

```diff
- Node::image(source)
+ Node::image(source).with_tag_name("svg")
```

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

### `display: contents` renders an element's children in its place

`display: contents` used to be dropped as an unknown value. An element with it now generates no box, and its children, `::before`, and `::after` lay out as children of its parent while they still inherit from the element.

```html
<!-- The flex container lays out One, Two, and Three as three items -->
<div style="display: flex">
  <div style="display: contents">
    <div>One</div>
    <div>Two</div>
  </div>
  <div>Three</div>
</div>
```

- A flex or grid container takes those children as its items.
- Replaced elements and form controls render nothing with it, as in browsers.
- The root element computes it to `block`, as in browsers.
- The Tailwind `contents` class sets it.

### Evict fonts one file at a time from the renderer's cache

Font files that renders load now share the renderer's `maxBytes` pool and leave it one file at a time, least recently used first. A family that keeps gaining files, such as one Google Fonts `text=` subset per title, now stays within `maxBytes`. A render keeps the fonts it uses until it finishes, and fonts from `registerFont` still stay. With `cache.fonts` set to `"none"`, each file goes as soon as the last render using it finishes.

```ts
const renderer = new Renderer({ cache: { fonts: "none" } });
```

`fontCacheMaxBytes` no longer bounds the fonts apart. A value of `0` still keeps none, as `"none"` does.

Among equally matching faces of one family, the one listed last now wins every time.

### `break-after: page` inside a flex or grid item starts a new page after the container

In a PDF, `break-after: page` on the last child of a flex or grid item, or on the last row of a table inside one, was dropped, so the content after the container stayed on the same page. The break now carries out through the item and the table, as Chromium prints it, and the content after the container starts a new page.

```html
<div style="display: flex">
  <div>
    <div>First</div>
    <div style="break-after: page">Ends with a forced break</div>
  </div>
</div>
<div>Starts a new page</div>
```

### A `break-inside: avoid` box stays on its page when only an absolute box inside it runs past

In a PDF, a `break-inside: avoid` box moved to the next page whole when an absolutely positioned box inside it started past the end of the page, even though the box itself fit. The box now stays where it fits, and only the absolute box continues on the next page, as Chromium prints it.

```html
<!-- The box fits at the bottom of a page, and the badge starts past it -->
<div style="position: relative; break-inside: avoid">
  Kept on the first page
  <div style="position: absolute; bottom: -40px">Badge</div>
</div>
```

### An `svg` element drawn in two text colors shows each color

An `svg` element that inherits `color`, through `color="currentColor"` on its root or a `<style>` rule, now draws in the `color` of each box it sits in. Before, every copy took the first color it was drawn in. An SVG image that uses its host's fonts follows each host too.

### Migration

`SvgSource::vector_ops` is removed. `SvgSource::picture` returns the same ops, shared with the cache.

```diff
- let ops = source.vector_ops(&host, viewport);
+ let picture = source.picture(&host, viewport);
+ let ops = picture.ops();
```

### A WOFF font in `@takumi-rs/wasm` fails with an error that says to convert it

`@takumi-rs/wasm` cannot read WOFF fonts. Registering one now fails with an error that names the format, instead of `Unsupported font format`.

```ts
await renderer.registerFont(woffBytes);
// Before: Unsupported font format
// After: This build cannot read WOFF fonts. Convert the font to a format it reads, such as TTF
```

The fonts docs now list the formats each package reads. In Rust, a `takumi-core` build without the `woff` or `woff2` feature returns `FontError::FormatLeftOut` for that format.

### A flex row whose item margin runs past the page moves to the next page whole

In a PDF, a flex row whose item margin ran past the end of the page stayed on that page and spilled onto the next. The row now reaches as far as that margin, as in Chromium, and moves to the next page whole when it fits there.

```html
<!-- The item fits on the page, and its margin ends past it -->
<div style="display: flex">
  <div style="height: 80px; margin-bottom: 30px">Item</div>
</div>
```

## takumi-core@0.36.0

### `@font-face` applies `size-adjust`, metric overrides, `font-feature-settings`, and `local()`

### A forced break inside a nested flex row moves the row

`break-before: page` on the first item of a flex container nested in a flex row used to break only inside the nested container, so its first row stayed on the page before. The break now reaches the row around it, and the whole nested container starts the next page, as in Chromium.

### The `page` property puts content on named pages

An element with `page: cover` starts a page that `@page cover` rules size and margin, and the content after it that names no page goes back to the unnamed pages, as in Chromium. `PageSizer::new` now takes the page name with the page index, and `PageSizes::name` returns the name each page laid out as.

### An inline `<svg>` draws whole at a `devicePixelRatio` above one

An inline `<svg>` with a `viewBox` used to scale its shapes by the device pixel ratio twice, so at `devicePixelRatio: 2` only the top-left quarter showed. Its user units are now CSS pixels at any ratio, as Chromium draws them.

### Raster pages can take their sizes from `@page` rules

`render_pages` takes anything that converts into a `PageSizer`. A `Size` still gives every page the same area, and each page's image is now that page's own size. `PageRules::new(stylesheet, page_box, context)` converts into a `PageSizer` that gives each page the area the stylesheet's `@page` rules give it, including `:first`, `:left`, `:right`, and page names. `context` is the `PageContext` the root element gives, from `PageContext::from_root`. `PageRules::page_box` returns a page's size and margins, and `Viewport::print_page` is the viewport an `@page` rule resolves against.

### `light-dark()` takes `currentColor`

`border: 4px solid light-dark(currentColor, blue)` used to make its declaration invalid, so the element drew no border. `light-dark()` now takes `currentColor` wherever a colour can be `currentColor`.

### `linear()` easing

`animation-timing-function` takes `linear()` from CSS Easing 2, a curve of straight lines between its control points, so an animation can approximate a bounce or a spring. Points without a percentage spread evenly, and a progress past either end extends the outermost line, as in Chromium. `AnimationTimingFunction::LinearCurve` holds it.

### Positions take offsets from a side, and an offset image keeps its pixels

`object-position: bottom 1px right 2px` used to make its declaration invalid, so the image stayed centered. A position now takes the four-value form, where each side keyword takes an offset from that side, and `background-position` and `mask-position` also take the three-value form, as in Chromium.

An image drawn smaller than its file and reaching past its content box, such as one an offset moves, used to be squeezed into the part that shows. It now draws at its full size, and the box crops it.

### Content moved past the last page gets pages of its own

A box that a transform or `position: relative` moved past the end of the content now adds the pages it reaches, as Chromium prints it. Before, the document ended on the last page of the content, and the moved box was cut off. A shadow, and content its box clips, add no page, as in Chromium.

### Animations run on pseudo-elements, and registered properties break their cycles

`::before` and `::after` now run their animations, of longhands and custom properties alike. An `animation-*` property that reads an animated custom property keeps the value from before the animation, as Chromium keeps it. A `font-size` that reads a registered length in `em`, or a `line-height` that reads one in `lh`, makes a cycle, and on the root element `rem` and `rlh` count too. The custom property then takes its initial value, and the declaration that reads it acts as `unset`, as Chromium breaks it.

### `line-clamp` on a flex or grid container no longer clamps, `max-lines` is a `MaxLines`, and `max-lines: none` is invalid

`display: flex; line-clamp: 2` used to clamp the text inside the container. Chrome clamps only a block container, so this no longer clamps, and neither does `display: grid`. Put `line-clamp` on a block inside the flex or grid container instead.

The `max-lines` longhand is now a `MaxLines` in place of an `Option<u32>`, so it can hold `auto` beside a count. `StyleDeclaration::max_lines` takes one, and `StyleDeclaration::MaxLines` and `LineClamp::max_lines` hold one. Read it through `MaxLines::lines` and `MaxLines::has_auto`, and build it with `MaxLines::new` or from a `u32` or an `Option<u32>`, where `None` or a zero count is `auto`. `max-lines: none` is now invalid, as in Chrome, so a later `max-lines: none` no longer overrides an earlier `line-clamp: 3`.

### Paged layout asks for each page's size as it reaches the page

`PagedLayout::new`, `PageStream::new`, and `PagedScene::lay_out` take a `PageSizer` instead of one `Size`, and `PageSizer::uniform(size)` gives every page the size passed before. The layout records the size of each page it lays out in `PageSizes`, which `PagedLayout::sizes` and `PageStream::sizes` return and `SceneRef::window` and the `PageWindows` methods take. `SceneRef::page_origin(size, page)` is now `PageSizes::origin(page)`, and `PageWindows::new(size)` is now `PageWindows::default()`.

### A registered custom property takes the math functions

A custom property that `@property` registers now takes the math functions in its value, as Chromium does. `--angle: calc(1turn / 4)` computes to `90deg`, `--size: min(10px, 2em)` to px, and a `<length-percentage>` that needs the percentage basis keeps its function with the other units computed, so `clamp(1em, 5%, 30px)` at a 16px font is `clamp(16px, 5%, 30px)`.

### A negative line-height calculation clamps to zero

`line-height: min(1, -1)` or `calc(1em - 30px)` at 20px used to keep its negative value, which pushed the text above where `line-height: 0` puts it. A math function's negative result now clamps to zero, as Chromium clamps a calculation to the property's range.

### `@property` types its custom property

A custom property that `@property` registers now computes to the type its `syntax` names, inherits that computed value, and animates through it. A `<length>` computes to px, an `<angle>` to deg, a `<color>` to its color, and so on, so a `@keyframes` rule can spin a conic gradient through a registered `<angle>`. A registered `<length>` set to `.5em` at a 20px font size is 10px in every descendant, where each child used to read `.5em` again at its own font size. The element that sets it still reads `.5em`. A declared value the syntax does not take falls back to the inherited or initial value, and a rule whose `syntax` or `initial-value` Chromium rejects is dropped. `PropertyRule::syntax` is now a parsed `PropertySyntax`.

### CSS math functions

Lengths, numbers, and angles now take every math function of CSS Values 4: `min()`, `max()`, `clamp()`, `round()`, `mod()`, `rem()`, `abs()`, `sign()`, `hypot()`, the trigonometric functions, `pow()`, `sqrt()`, `log()`, and `exp()`. They nest inside `calc()` and each other, and `calc()` takes parentheses. A function that mixes a percentage with another unit, such as `min(200px, 50%)`, resolves once layout knows the percentage basis, as in a browser. Division by zero gives infinity, which clamps to the largest length, and a value divided by one of its own type gives a number. `Length::Math` holds such a function.

### Count child blocks in `line-clamp`, and clamp by height with `line-clamp: auto`

`line-clamp` used to count only the lines directly inside the clamped box, so text inside child `<div>`s or `<p>`s was never clamped. The lines of child blocks now count, and every box after the clamp point is hidden, as in Chrome. `line-clamp: auto` clamps after the last line that fits the box's `height` or `max-height`, and `line-clamp: 4 auto` clamps at whichever comes first, the fourth line or the box's height. `max-lines` takes the same `<integer> || auto` value. `block-ellipsis` also takes `no-ellipsis`. A container with no line to clamp still clips its floats to its content edge and does not grow to enclose them, as in Blink.

### Content after a line taller than a page starts below it

When a line held something taller than a page, such as a tall `inline-block`, the lines after it started at the top of the next page and drew over the part that ran on. They now start below it, as Chromium prints them.

### `@page` rules size and margin the pages of a PDF

A `@page` rule sets the page `size` and margins and wins over the `size`, `landscape`, and `margin` options, as CSS does in Chromium with `preferCSSPageSize`. `:first` styles the first page, and `:left` and `:right` style pages by the side they fall on, so under `direction: rtl` the first page is a left page. Each page lays out its content, bands, and repeated boxes at its own size. `em`, `rem`, and `var()` in a rule read the root element, as Chromium's page style inherits it. `@media`, `@layer`, and `!important` order the rules as they order any other. `StyleSheet::page_descriptors` returns the descriptors that win for a page in a `PageContext`, which `PageContext::from_root` and `PageContext::from_initial_containing_block` take from a tree's root element. Margin boxes such as `@top-center` are not read yet.

### `:has()` matches

A `:has()` selector used to parse as an unknown pseudo-class and never match, so `:not(:has(…))` always matched. It now matches its relative selectors, `>`, `+` and `~` included, as browsers do.

### Parse `light-dark()` colors

`light-dark()` used to make its declaration invalid, so `border: 1px solid light-dark(red, blue)` drew no border and `border-color: light-dark(red, blue)` fell back to `currentColor`. It now takes its first color, since a render has no `color-scheme` and is light.

### A font file registered at two weights keeps a face for each

Registering one file under the same family with another `weight`, `style`, width or `unicodeRange` used to reuse the first face, so `font-weight: 700` drew a synthetic bold of the face declared at 400. Each registration with its own descriptors now adds its own face, sharing the parsed font.

Registering a face again with the same descriptors moves it after the faces registered since, so the latest registration takes precedence as a later `@font-face` rule does.

### Load fonts from `@font-face` rules

With the `font-face` feature, on by default in `takumi`, `@font-face` rules add fonts to a render. `needs` reports the files the text uses in `RenderNeeds::font_files`. Pass each to `Fonts::load_font_file`, or to `Fonts::fail_font_file` to fall back to the next `src`.

## takumi-core@0.35.0

### Number content with CSS counters

`counter-reset`, `counter-increment`, and `counter-set` change named counters, and `content` writes them with `counter(name)` or `counters(name, ".")`, in any `list-style-type` style. Counters follow the document order Chrome counts in, including the implicit `list-item` counter of `ol`, `ul`, and `li`, and `contain: style` keeps the counters inside an element from reaching the rest of the page. `::after` reads a counter after the element's children change it, so a section can close with how many items it held.

### `<ol reversed>` numbers its items down

List markers and the `list-item` counter now number as Chrome does: an `<ol reversed>` counts down from `start`, or from its item count when it has no `start`, and a box with `contain: style` numbers the list items inside it from 1. An item's `counter-set` or `counter-increment` of `list-item` moves its marker too. `start` now applies only to an `<ol>`, and `value` only to an `<li>`.

### Draw the value of text fields such as `<input type="text">`

An `<input>` of type `text`, `search`, `tel`, `url`, `email`, `password`, or `number` now draws its `value` inside the field, as Chromium does. The field takes Chromium's default font, border, and padding, sizes itself from the `size` attribute, centers its text vertically, and sits on the baseline of its line. A password shows a dot for each character, a number field with an invalid value shows nothing, and a disabled field turns gray. `<input type="hidden">` takes no space. These inputs used to draw nothing, not even their author-set width.

### A class list splits on ASCII whitespace only

Selectors used to split an element's `class` attribute on any Unicode whitespace, so `class="a b"` matched `.a` as an ancestor. It now splits on ASCII whitespace, as HTML does, and `a b` is one class. The same applies to the page counter classes in PDFs.

### List items inside `display: none` no longer take a number

An item hidden with `display: none`, or inside a hidden element, used to take the next number in its list, so the visible item after it skipped one. It now takes none, as Chromium numbers only items that get a box. Hidden subtrees are also no longer styled, which makes measuring a tree with a large hidden section about a third faster.

### Content a clipping box pushes past a page end shows on the next page

A box with `overflow: hidden` that breaks across pages used to clip each page to its own piece of the box, so a child that a `transform` moved past the page end lost the part that belongs on the next page. Each page now clips to the whole box, as Chromium prints it. Rounded corners on such a box also curve over its whole height on every page, so a PDF holds back a page until the box that starts on it ends.

### Content clipped by `overflow: hidden` no longer adds pages

A box with `overflow` other than `visible` on the block axis that ends on a page used to keep breaking its overflowing children, so the clipped content added blank pages after it. The box now stops breaking on the page where it ends, as Chromium does, and its clipped content stays on that page.

### The HTML parser moves into `takumi-core`

`takumi_core::html` holds `from_html`, `parse_html`, `FromHtml`, `FromHtmlOptions`, `StylePresets`, and `HtmlError`, behind the `html` feature. `takumi-html` now only re-exports that module, so depend on `takumi-core` with `features = ["html"]` instead, adding `html-svg-nodes` where `takumi-html`'s `svg` feature kept inline `<svg>` as nodes. The `takumi` crate's `from-html` feature and its `takumi::html` re-export work as before.

### Read what a render needs after the cascade

`RenderNode::needs` and `takumi_raster::needs` report the images a node tree looks up by URL and the fonts its text would load, read from the styled tree. Stylesheet and Tailwind rules, `display: none`, generated content, list markers, `text-transform`, and the `text` elements of SVG images count as they will render.

Register a font that is still downloading with `Fonts::register_pending` and a `PendingFontFace`. Font matching treats it as a loading `@font-face`, and `needs` reports its id when the text reaches it before a loaded font with the glyph, as Blink starts loading a face.

### Lay out `<textarea>` as a field sized by `cols` and `rows`

A `<textarea>` now takes Chromium's default monospace font, border, and padding, and sizes itself from `cols` and `rows` with room for a scrollbar. Its text keeps its line breaks and, unless the field is disabled or read-only, its spaces. It wraps inside the field, which clips it in both axes even under `overflow: visible`, as Chromium does. A disabled textarea turns gray. A textarea used to render as inline text with its line breaks collapsed.

### Malformed SVG images render what the parser recovers

SVG images, `filter: url(data:image/svg+xml,...)` references, and SVG sizing now go through takumi's own markup parser instead of `roxmltree`, which leaves the binaries. An SVG that is not well-formed XML renders what the parser recovers instead of failing to load, entities a DTD declares stay unexpanded, and a referenced filter keeps only its `fe*` primitives, so a `<script>` or other element inside the `<filter>` no longer reaches the SVG output.

### Match form control states such as `:disabled` and `:checked`

`:disabled`, `:enabled`, `:checked`, `:indeterminate`, `:placeholder-shown`, `:read-only`, `:read-write`, `:required`, and `:optional` now match by the element's attributes, as HTML defines them. A control inside `<fieldset disabled>` counts as disabled, and an `<option>` counts as checked when its `<select>` would show it selected. These selectors used to match nothing, so their rules never applied.

### PNG images decode faster

PNG decoding is 13 to 85% faster natively and 13 to 81% faster in WebAssembly on most images, with the largest gains on flat graphics such as social cards, emoji, and icons, and on paletted and interlaced images. The decoded pixels are unchanged.

### Loading a font no longer blocks rendering

`FontResource::into_resolved` now also limits the `cmap` to the `unicode_range` and hashes the font, so registering a resolved font takes the same short time whatever its size. `@takumi-rs/core` registers fonts on the JavaScript thread after decompressing them in the background, and renders no longer wait on a lock while fonts load. The font cache budget now counts a `unicode-range` subset by the bytes it keeps.

## takumi-core@0.34.0

### Align custom property resolution with Chromium

Custom-property aliases now resolve on the declaring element before inheritance. Cycles, fallbacks, and adjacent substituted tokens now follow Chromium's cascade behavior.

### Give `flex: <number>` a `0%` basis

A `flex` shorthand without a basis, such as `flex: 1`, `flex: 2 2`, or Tailwind's `flex-1`, now sets `flex-basis: 0%`, as Chromium computes it. It used to set `0px`, so a `flex: 1; min-height: 0` item in a column with no height collapsed to zero instead of keeping its content's height.

### Correct filter and backdrop clipping

Ancestor overflow clips and an element's `clip-path` and `mask-image` now apply after filtering, preserving source pixels for blur and drop shadows. Rounded mask images follow the border box, and raster backdrop filters respect opacity, ancestor clips, and nested effect isolation. In `takumi-core`, the paint property tree exposes separate effect stages and filter clip boundaries through `EffectNode::kind` and `ClipNode::kind`, and `PropertySink::pop_clip` receives the clip being removed.

## takumi-core@0.33.0

### Align and decorate SVG text with the font metrics HTML text uses

SVG `<text>` now places `dominant-baseline`, `alignment-baseline`, and text decorations from the same font metrics as HTML text. `baseline-shift="sub"` and `"super"` move text by half the font's height, as Chromium does, and decoration lines are a tenth of the font size thick.

### Lay out SVG text as Chrome does

SVG `<text>` now takes its font, size, spacing, and anchoring from the CSS cascade and lays out with Chrome's SVG text algorithm. Text without a `font-size` is 16px, as in Chrome, instead of 12px, and text without a `font-family` uses the same default font as the rest of the page.

### Run `feMorphology` and `feConvolveMatrix` as Chrome does

`feMorphology` now rounds its radius, reads transparent pixels past the filter region, and leaves an axis with a radius of zero as it is. `feConvolveMatrix` now adds its bias before premultiplying, tiles `duplicate` and `wrap` within the primitive's subregion, passes the source graphic on for a kernel over 256 cells, and falls back to the kernel's sum for a divisor of zero. Both also run several times faster on large images.

### Support the `grid` and `grid-template` shorthands

`grid-template` and `grid` now set the grid longhands as browsers do, including the areas form such as `grid-template: "head head" 40px "side main" 1fr / 120px 1fr`. Track sizes also accept `min-content`, `max-content`, and `fit-content()`. A `grid-template-areas` row must now be a quoted string, and a value whose named areas do not form rectangles is rejected, as in browsers.

### Stack boxes inside inline blocks and inline floats as Chrome does

A positioned box or a `z-index` inside an inline block or a float of a line now stacks with the rest of the page, as Chrome stacks it, and `measure` reports what an inline block holds.

### Run arithmetic `feComposite` and `feDisplacementMap` as Chrome does

The arithmetic operator of `feComposite` now saturates every channel and rounds its result as Skia does, instead of truncating. `feDisplacementMap` reads its map as straight colors in floats and samples the source pixel nearest each displaced pixel center. Arithmetic compositing also runs about 20% faster.

### Size and place flex items where Chrome does

Flex and `-webkit-box` containers now size, wrap, and align their items as Chrome does.

### Match an SVG's `<style>` rules like the page's own CSS

An SVG image's `<style>` sheet and `style` attributes now go through the selector engine takumi uses for HTML. Selectors such as `:nth-child()`, `:not()`, `:is()`, `:lang()`, and `~` now apply, where they used to drop the rule.

An `@property` descriptor marked `!important` is now ignored, as in Chrome, where its value used to keep the annotation.

### Support the `ex` length unit

`ex` lengths now resolve to the x-height of the element's font, or half its font size when the font has none, as in Chrome.

### Lay out a flex or grid container's text as an item beside its `::after`

An element with its own text and an `::after` now lays the text out as an anonymous flex or grid item, as it already did beside a `::before`. Before, the text sat on the container itself, so `align-items` and `justify-content` ignored it and the `::after` box landed on top of it.

### Draw SVG images at the size they take up

An SVG in an `<img>`, a background, or an inline `<svg>` now lays out at the size it is drawn at, as in Chrome, instead of drawing at its own size and stretching. A `viewBox` keeps its `preserveAspectRatio` in a box of another shape, viewport units and percentages measure that box, and `object-fit: cover` crops the SVG instead of squeezing it. An SVG without a `viewBox` still stretches, as in Chrome.

### Lay out `::before` and `::after` as flex and grid containers

A `::before` or `::after` with `display: flex` or `display: grid` now lays its content out as items, so `align-items`, `justify-content`, and `place-items` center a generated number or icon. Before, the box became a block and ignored them. Adjacent strings and `attr()` values in `content` form one item, as in Chrome.

### Size and place grid items where Chrome does

Grid containers now place, size, and align their items as Chrome does, and an absolutely positioned child of a grid takes its grid area. Line names after the last track of a `repeat()` no longer drop.

### Composite SVG layers faster

An SVG image now composites its opacity, clip, and filter layers with integer source-over, and converts filter colors between sRGB and linearRGB in one pass. A 2000 by 2000 SVG with a filter renders 25 to 40 ms faster. Edges can shift by one level of a channel.

### Style inline `<svg>` elements with the page's stylesheet

An inline `<svg>` in HTML now inherits the style of the element it sits in, so `fill`, `stroke`, and font properties set on an ancestor reach its shapes and text. The page's stylesheet also matches the elements inside it, before the `<svg>`'s own `<style>` rules. Selectors that need an HTML ancestor of the `<svg>`, such as `.card path`, still do not match.

### Light SVG filters as Chrome does

`feDiffuseLighting` and `feSpecularLighting` now follow Skia's lighting shaders. Normals come from one Sobel kernel clamped at the primitive's edges, `surfaceScale` scales with the image, a spotlight fades in over Skia's narrow band past its cone, and a cone angle of zero or past 90 degrees widens to 90 as in Blink. They also run about 40% faster on large images.

### Keep an inline box inline when it holds a block

A block inside an inline box, such as a `<div>` in a `<span>`, now sits on a line of its own while the inline box keeps its lines before and after it, as in Chrome. The inline box used to turn into a block, so its background and border wrapped the whole thing.

### Draw an outline that sets only `outline-style`

An element with `outline-style: solid` and no `outline-width` now draws a `medium` (3px) outline, as browsers do. It used to draw no outline unless another outline longhand, such as `outline-color`, was also set.

### Draw synthetic bold, synthetic italic, and color emoji in SVG text

SVG `<text>` now draws the synthetic bold and italic HTML text gets for a face without that weight or style, and draws COLRv0 color glyphs such as Twemoji in color. These glyphs used to draw upright, at regular weight, or not at all.

### Apply `unicode-bidi` and `direction` to SVG text

SVG text now orders its characters with the `unicode-bidi` and `direction` of the `text` and of each `tspan`, `textPath`, and `a`, as in Chrome, so an override or an isolate takes effect and an RTL `text` starts its paragraph right to left.

### Wrap text around floats outside its block

Text now flows beside a float that an earlier block placed, as Chrome lays it out, instead of running over it. A `line-clamp` container sits beside such a float as a block formatting context of its own, and clips the floats inside it at its last shown line. A positioned box that was inline sits where Chrome puts it among blocks and floats, `text-align` and `text-indent` included.

### Lay an SVG in an SVG `<image>` out at the image's size

An SVG that an SVG `<image>` or `feImage` shows now lays out at the image's rectangle, as in Chrome, so its viewport units and percentages measure that rectangle.

### Style SVG images with the full CSS cascade

An SVG image now resolves its `<style>` rules, `style` attributes, and presentation attributes through takumi's CSS cascade, so selectors, `!important`, `@media`, and `var()` work as in Chrome, and CSS can set geometry such as `r` or `d`. `stroke-linejoin: miter-clip` and `arcs` are invalid, as in Chrome. SVG images that contain filters are still drawn as before.

### Space SVG text as HTML text does

SVG `<text>` now applies `letter-spacing` and `word-spacing` with the same rules as HTML text. Nonzero `letter-spacing` turns off ligatures, and the spacing also follows the last letter, which moves text centered with `text-anchor="middle"`. `word-spacing` now applies to a leading space too, as Chromium does in SVG.

### Set overflow per logical axis with `overflow-inline` and `overflow-block`

`overflow-inline` sets the horizontal overflow and `overflow-block` sets the vertical overflow, as Chrome maps them in horizontal text.

### Lay out tables with Chromium's table algorithm

Tables now follow Chromium's table layout instead of a grid approximation, so column widths, row heights, and collapsed borders match Chromium. `<col>` and `<colgroup>` size their columns and paint their backgrounds, and `visibility: collapse`, `empty-cells: hide`, and `display: inline-table` work. A `rowspan` now stops at the end of its row group.

### Free the layout data of a page once it is drawn

`render_pages` and `render` free the layout data a page held, such as its text lines and cached layouts, once the page is drawn and no later page paints from it. The source tree and the tree of boxes stay in memory for the whole render, so peak memory still grows with the size of the document. A document that lays out to its end before the first page is drawn frees nothing early. A page that would paint from a released page fails with `Error::PageReleased` instead.

### Resolve conflicting `tw` utilities in Tailwind's order

Two `tw` utilities or `@apply` entries that set the same property now resolve as Tailwind's compiled CSS does, whatever their order. `pt-2 p-4` and `p-4 pt-2` both pad the top by `pt-2`, where before the later class won. To keep the old behavior, merge the class list first with a tool such as `tailwind-merge`.

### Support `text-decoration-inset`

`text-decoration-inset` now pulls the ends of a decoration line in or pushes them out, as in Chrome. `auto` keeps adjacent decorations apart, a percentage measures the whole decorated run, and `box-decoration-break` decides whether each line of a wrapped run insets on its own.

### Match and shape SVG text fonts as HTML text does

SVG `<text>` now picks fonts with the CSS font matching HTML text uses, falls back per character through the same font list, and shapes through the same shaper. `font-variant="small-caps"` now synthesizes small capitals for a font without them. `font-weight`, `font-style`, and `font-stretch` pick faces and variation axes as CSS does.

### Run SVG filters in takumi

SVG `filter` elements and `filter` functions on SVG elements now resolve through the CSS cascade and run in takumi, and the `resvg`, `usvg`, and `svgtypes` dependencies are gone. Text in an SVG image that uses a filter is drawn again. `feGaussianBlur` blurs like CSS `blur()`, `feDisplacementMap` moves pixels by its `scale` instead of its square, and `saturate()` and `contrast()` use the Filter Effects coefficients, so filtered pixels can differ by a few levels.

### Style `::before` and `::after` from `tw` with `before:`, `after:`, and `content-[…]`

The `tw` prop now takes `before:` and `after:` variants, which style the element's `::before` and `::after`, and `content-['…']`, `content-[attr(…)]`, and `content-none` set what they show. They combine with structural variants and breakpoints, as in `first:before:content-['→']`. Like Tailwind, a `before:` or `after:` utility makes the box even without `content-*`.

### Isolate an SVG group with `isolation: isolate`

A `<g style="isolation: isolate">` inside an SVG image or inline `<svg>` now composites its content as one group, as in Chrome, so a descendant's `mix-blend-mode` blends only with what the group paints instead of with the page behind it.

### Resolve `inherit`, `initial`, and `unset` on custom properties

A custom property set to `inherit`, `initial`, or `unset` now takes the value the keyword names, as in Chrome. `inherit` takes the parent's value, `initial` takes the `@property` initial value or leaves the property unset so `var()` uses its fallback, and `unset` acts as `inherit` or `initial` by whether the property inherits. Before, `var()` substituted the keyword itself, so `--w: inherit; width: var(--w)` became `width: inherit`.

### Repeat a fixed box from the page it starts on

In paged output, a `position: fixed` box now repeats on the page that holds its static position and on every page after it, no longer on the pages before.

### Draw inline boxes that have no content

An inline element with no content, such as `<span style="padding: 0 10px; background: red"></span>`, now paints its background, border, and outline, as browsers do. It used to take its space on the line but paint nothing.

### Style list rows with `first:`, `odd:`, and other structural variants in `tw`

The `tw` prop now applies structural variants, which match the element's place in the tree or, for `empty:`, its contents. They are `first:`, `last:`, `only:`, `odd:`, `even:`, the `*-of-type:` forms, `empty:`, `nth-3:` and its relatives, `nth-[2n+1]:`, `not-*:`, and arbitrary variants on the element such as `[&:nth-child(3)]:`. They combine with breakpoints, as in `md:first:mt-0`. Before, a class with one of these variants was ignored.

`:empty` in a stylesheet now also matches an element whose only children are text nodes with no characters, as in Chrome.

### Center a block's content with `align-content`

`align-content: center` and `end` now move the content of a block container with a fixed height, as Chrome does, and `space-around` and `space-evenly` center it. Content that overflows stays at the top unless the value says `unsafe`, as in `unsafe end`. A container with an `align-content` other than `normal` becomes a block formatting context. `align-content` and `justify-content` now keep `unsafe` and accept `flow-start` and `flow-end`. Table cells honor `unsafe` too.

### Paint outside list markers as boxes of the page

An outside list marker now paints and stacks as Chrome paints it. In a tagged PDF, the text of a list item stays in one marked-content region instead of being split around its marker.

### Pick an inline block's baseline with `baseline-source`

`baseline-source: first` lines an inline block up by its first line, and `last` by its last line. `auto` keeps the default, which is the last line of an inline block and the first baseline of an inline flex or grid container. A `vertical-align` declared after `baseline-source` resets it to `auto`, as Chrome does.

### Line up inline blocks and inline images where Chrome does

An inline block now sits on the baseline of its last line as Chrome places it, also when its `height` cuts that line off, and a percentage size inside an inline box resolves against its containing block as Chrome resolves it.

### Draw `feTurbulence` noise as Chrome does

`feTurbulence` now follows Skia's Perlin noise. It samples pixel centers without the specification's lattice offset, looks the lattice up once per corner, stores gradients in 16 bits, stitches tiles at the primitive subregion's whole size, and caps octaves at 9 as Blink does. Its noise now matches Chrome's to within rounding, where it used to differ visibly, and it runs about a third faster.

### Break boxes inside a positioned inline box across pages

In paged output, an absolutely positioned box whose containing block is a `position: relative` inline box now moves to the next page when it starts past the page end, and breaks across pages when it is taller than the space left.

### Expose `rgba_len` for sizing RGBA buffers

`resources::image_buffer::rgba_len` returns the byte length of a `width` by `height` RGBA buffer, or `None` when it overflows `usize`, so backends check sizes the same way the core does.

### Parse every `break-before`, `break-after`, and `break-inside` keyword

`break-before` and `break-after` now accept `avoid`, `avoid-page`, `avoid-column`, `column`, `recto`, and `verso`, and keep `left` and `right` as their own values. `break-inside` accepts `avoid-page` and `avoid-column`. In a PDF, `recto` and `verso` force a page break, and `break-inside: avoid-page` keeps a box on one page as `avoid` does. A PDF does not yet avoid a break between boxes for `break-before` or `break-after`.

### Apply the dimension limit to each GIF frame

A GIF frame wider or taller than 8192 pixels now fails to decode, as a GIF whose canvas is that large already does.

### Start a step animation at its first step

An animation at the very start of an iteration now samples the interval from its first keyframe, as in Chrome, so `steps(n, start)` shows its first step at time zero instead of the starting keyframe.

### Draw disc, circle, square, and disclosure list markers as shapes

These markers are now filled or stroked shapes sized from the marker's font, as Chrome draws them, in raster, SVG, PDF, and paint-tree output. They used to be text glyphs, so their size and position followed whichever font had the bullet character. An outside marker now sits as far from its item's text as it does in Chrome.

### Break positioned boxes across the pages of flex, grid and table containers

In paged output, an absolutely positioned box in a flex, grid or table container now breaks across pages with its container, and one placed in a grid area that starts on a later page lands on that page.

### Paint a block inside an inline box as Chrome does

A block inside an inline box, such as a `<div>` in a `<span>`, now paints its background before the line's inline boxes, and its positioned boxes stack with the rest of the page. A percentage height inside it now resolves against its containing block.

### Decode images without the `image` crate

PNG and JPEG images now decode straight into RGBA through `png` and `zune-jpeg`, so `takumi-core` no longer depends on `image`. A 16-bit PNG channel now keeps its high byte instead of rounding to the nearest 8-bit value, and decode errors read differently. Raw bitmaps that SVG output embeds as PNG now compress with `png`'s fast setting, trading some size for encode time.

### Parse `filter` as Chrome does

`filter` now accepts `url(#id)`, which an HTML element ignores. A filter function with no argument uses its default amount, a negative amount is invalid, `hue-rotate()` takes only an angle with a unit or `0`, and `blur()` takes only a length.

### Run SVG color filters in floats as Chrome does

`feColorMatrix`, `feComponentTransfer`, and the conversions between sRGB and linearRGB now run as Skia's color filters do, in floats on unpremultiplied colors with Skia's `approx_powf`. A run of them stores bytes once instead of after each step. `saturate` above 1 now oversaturates, a `values` list of the wrong length leaves the colors as they are, and `feComponentTransfer` truncates its tables as Blink does. A chain of these filters now matches Chrome to within a level of rounding.

### Set any style property with a builder method

`Style` now has one builder per longhand and shorthand, so `Style::default().font_size(32.0.px())` replaces `Style::default().with(StyleDeclaration::font_size(...))`. The `LengthUnit` trait adds `px`, `percent`, `em`, `rem`, `vw`, and `vh` to `f32`, each returning a `Length`. The `Style::with_<shorthand>` methods are deprecated in favor of the shorthand's builder of the same name.

### Collect images from Tailwind `list-image-*` and `content-*`

`Node::image_urls` now returns the images that `list-image-[url(...)]` and `content-[url(...)]` reference, as it does when the same properties are set in `style`. Before, it returned only the images from Tailwind `bg-*` and `mask-*`.

### Size tables inside flex and grid containers as Chrome does

A table that is a flex or grid item now takes the size its container gives it.

### Rasterize SVG images from the same ops as PDF

takumi-core now rasterizes an SVG from the `SvgOp` list with tiny-skia, so resvg's renderer is gone and the raster, PDF, and SVG backends draw one flattened tree. `SvgOp` gains anti-aliasing, the radial focal radius, and a `miter-clip` join, which resvg drew and the ops had dropped. `BlendMode::to_tiny_skia` replaces takumi-raster's private conversion.

### Place outside list markers outside the list item's border box, as Chrome does

An outside marker now hangs from the list item's border edge, so padding or a border on the item moves the text but not the marker. A marker taller than the first line, such as a large `list-style-image`, now pushes the content down so the two share a baseline.

### Draw an SVG's bitmaps and filtered groups in a PDF without rasterizing

takumi-pdf embeds the PNG, JPEG, and WebP images inside an SVG as PDF images, and draws an SVG group without its filter. A CSS color `filter` on an SVG `<img>` or `background-image` recolors the SVG instead of rasterizing it, and takumi-svg writes an SVG's bitmaps as `<image>` elements. `SvgOp::Image` and `SvgOp::PushFilter` replace `SvgOp::Raster`, `SvgSource::vector_ops` no longer takes a raster scale, and resvg's renderer moves behind the `svg-raster` feature, on by default.

### Unset a property whose `var()` substitutes to nothing valid

A declaration such as `width: var(--missing)` now resets the property as `unset` does when the variable is missing or substitutes to an invalid value, as in Chrome. It used to be skipped, so an earlier value for the same property stayed in effect.

### Place margins, floats, and positioned boxes where Chrome does

Block layout now collapses margins and places floats, cleared boxes, and positioned boxes as Chrome does. Positions round to 1/64px, so text can move by up to 0.01px.

### Draw bitmap emoji in SVG text

SVG `<text>` now draws bitmap glyphs, such as Noto Color Emoji's, in their own colors and the text's `fill-opacity`, as HTML text does. These glyphs used to be left out.

### Style SVG with `fill`, `stroke`, and the other SVG properties

Stylesheets now parse `fill`, `stroke` and its longhands, `marker`, `paint-order`, `stop-color`, `flood-color`, `lighting-color`, `text-anchor`, `dominant-baseline`, `baseline-shift`, `vector-effect`, `mask-type`, and the shape properties `x`, `y`, `cx`, `cy`, `r`, `rx`, `ry`, and `d`. `color-rendering` and `buffered-rendering` are not parsed. A `clip-path: path()` whose string is not valid path data is now an invalid declaration, as in Chrome. Code that builds a `ComputedStyle` with a full struct literal must add the new fields or end with `..Default::default()`.

### Apply effects to inline images

An `<img>` or `<svg>` that sits in a line now paints as an atomic inline, as in Chrome, so its `opacity`, `filter`, `transform`, `clip-path`, `mask`, and `mix-blend-mode` take effect. They were ignored before unless the element was `inline-block` or a block.

### Lay out and paint a document a page at a time

`PagedLayout` lays a render tree out one `next_page` call at a time, `LayoutView` reads it while it goes on, and `PageStream` hands out the scene of each page once no later page can paint onto it. `Scene::enter`, `PagedScene::page_origin` and the `LayoutResults` methods `is_repeated_fragment`, `table_fragment`, `is_hidden_for_paint` and `is_line_clamp_clipped_float` are gone, in favor of `Scene::view`, `SceneRef::page_origin` and the same methods on `LayoutView`. `TextClip::of`, `TableDecorations::of` and `paint_collapsed_borders` read a `LayoutView`, and the last two take the `NodePaint`.

### Support `:dir()`

The `:dir(ltr)` and `:dir(rtl)` selectors now match an element by its directionality, taken from the `dir` attribute on the element or its nearest ancestor, and `ltr` when none sets one.

### Support `vector-effect: non-scaling-stroke`

An SVG shape with `vector-effect: non-scaling-stroke` now strokes its outline in the space of the SVG's viewport, as in Chrome, so the stroke keeps its width however the shape is transformed, and its markers scale with that width.

### Apply `opacity` to SVG text spans

The `opacity` of a `tspan`, `textPath`, or `a` in SVG text now fades the characters it holds, as in Chrome. It was ignored before.

### Support the `all` shorthand

`all: initial`, `all: inherit`, and `all: unset` now set every property except `direction`, `unicode-bidi`, and custom properties, as in Chrome. `all: revert` is ignored, as `revert` is on every other property.

### Share a shaped run's font bytes without copying them

`ShapedRun::font_blob` is now public, and `FontBlob::shared_data` returns the font's bytes as a shared `Arc`, so a backend can keep them without copying the file.

## takumi-core@0.32.0

### Match fonts once per style in a render

Each run of inline text matched its fonts and fallback faces again, even when an earlier run had the same font style. Runs with the same font style now share one fallback list for the whole render.

### Shape SVG text with the registry's faces

SVG `<text>` shapes with the faces the font registry holds, sharing their shaping tables instead of building new ones for each text chunk.

### List the images a stylesheet references

`StyleSheet::image_urls` lists the `url()`s its rules and keyframes reference, as `Node::image_urls` does for a node tree, so a caller can load them before rendering.

### Read `ch` and normal line height from the font that draws

`ch`, `line-height: normal`, and an inline box's ascent now come from the same primary font the text draws with, at its variation instance. With `font-optical-sizing: auto`, `ch` used the parent's font size to pick the optical size, so a `10ch` box in a 64px Inter came out 11px wider than in Chrome.

### Honor emoji and text variation selectors in font fallback

Since 2.17.0, the first font with a glyph drew a character whatever variation selector followed it, so `‼️` came out monochrome after a text font and `‼︎` in color after an emoji font. A font that lacks a variation sequence now hands it to a later font that draws it the way it asks, as Chrome does, and only when none does does the base character's glyph stand in.

### Lay out nested inline blocks in linear time

Each level of nested `inline-block` boxes laid out the level below it several times over, so a few levels deep took minutes. An inline block now keeps the layout it took in each available space.

### Share the font registry between renders

A render's font snapshot shares the registry instead of copying it, and SVG `<text>` builds its face store once per set of registered fonts instead of once per render.

### Skip an SVG too large to rasterize instead of failing the render

An SVG image or background that would rasterize past the pixel budget, such as `background-size: cover` on an SVG with an extreme `viewBox`, is now left undrawn. The whole render used to fail with `InvalidPixmapSize`.

### Generate `::before` and `::after` whose `content` is empty

A pseudo-element with `content: ""` now gets a box, so a clearfix, a decorative bar, or an absolutely positioned overlay drawn by one shows up. It used to be dropped because it held no text.

### Speed up `feMorphology`

`feMorphology` read every pixel of its radius rectangle for each output pixel. It now sweeps rows, then columns, with the same result. A large radius runs several times faster.

### Keep a background whose shorthand names an attachment

`background: red url(a.png) no-repeat fixed` used to drop the whole declaration over `fixed`. The shorthand now accepts `scroll`, `fixed`, and `local`; a still image paints them alike.

### Keep a line whole around a `display: none` element

A `display: none` element inside a line of text, such as `Only <span style="display: none">sold out</span>$20`, no longer breaks the line in two. Such an element now gets no box at all, so `measure()` leaves it out of the children it returns.

### Reject negative padding and sizes

A negative `padding`, `width`, `height`, `min-*`, or `max-*`, including their logical forms, is now invalid, as in browsers: a stylesheet drops it and keeps the earlier declaration, and a style object reports it as an invalid value instead of using it.

### Parse `flex: none` as `0 0 auto`

`flex: none` now keeps a flex item from growing or shrinking, as CSS defines it. It used to reset the item to `0 1 auto`, so the item still shrank to fit its container.

### Support `white-space: break-spaces`

`white-space: break-spaces` and `white-space-collapse: break-spaces` keep every space and let a line wrap after any of them, so spaces that reach the end of a line wrap onto the next instead of hanging past it.

### Keep scene bounds past the canvas's top and left edges

`SceneBounds` fields are now `i32`, and a node that reaches past the canvas's top or left edge gets negative bounds instead of bounds clamped to zero.

### Hide images an ellipsis cuts off

Since 2.17.0, an inline image at or past a `text-overflow: ellipsis` cut was still painted, over the ellipsis or in its place. It is now left out, and an ellipsis that lands right after an image paints as well.

### Shape every size of a face with one font

A face builds its shaping tables once while it stays registered, instead of once for each size, variation, and render that uses it.

### Support the `ch` unit

`ch` lengths, alone or in `calc()`, resolve to the advance of the `0` glyph in the first font that covers it, or half the font size when that font has no `0`.

## takumi-core@0.31.0

### Wrap loose table parts in anonymous tables

A `display: table-row` or `table-cell` outside a table, with text or inline elements in it, made rendering panic. Loose table parts now sit in an anonymous table, cells outside a row and a row group's other children in an anonymous row, and anything else in a row in an anonymous cell, as Chrome builds them. A table part inside a flex or grid container lays out as a block.

### Support `line-break`

`lineBreak` sets how strictly lines break around CJK punctuation and small kana: `strict` keeps a small kana with the character before it, while `normal` and `loose` break before it. `anywhere` breaks between any two characters, mid-word included.

### Support the remaining logical properties

The block-axis longhands (`margin-block-start`, `inset-block-end`, …), the logical sizes (`inline-size`, `max-block-size`, …), and the logical borders and corner radii (`border-inline-start`, `border-block-color`, `border-start-end-radius`, …) now parse. Inline start and end follow `direction`, and `inset-inline` and `border-inline-width` now do too.

### Support `text-justify`

`textJustify` takes `auto`, `none`, `inter-word`, and `inter-character`. With `text-align: justify`, `inter-word` widens only the spaces, `inter-character` spaces out the letters too, and `none` leaves the line unjustified.

### Support `hyphens` and `hyphenate-character`

`hyphens: none` stops lines from breaking at soft hyphens (U+00AD). `hyphenateCharacter` sets the string a line ends with where it breaks at one. `hyphens: auto` breaks only at soft hyphens, as `manual` does, because takumi has no hyphenation dictionaries.

### Match fonts as Chrome does

Within a family, a renderer now picks the face closest to `font-weight`, `font-stretch`, and `font-style` with the CSS font matching algorithm, as Chrome does. A variable face takes its `wght`, `wdth`, and `slnt` from the style, and a family split by `unicodeRange` keeps every subset for fallback.

### Draw an inline image inside its margins

An `<img>` or other replaced element in a line of text was drawn across its margins, stretched and with its border and background reaching into them. It now draws in its border box, and its margins stay empty space on the line.

### Transform text case as browsers do

`text-transform: capitalize` no longer lowercases the rest of each word, and a word split across inline elements is capitalized once. `uppercase` and `lowercase` follow the `lang` of Turkish, Azerbaijani, Greek, Lithuanian, and Dutch text, and uppercased Georgian keeps its usual letters.

### Drop line and column from CSS value errors

`cssparser` 0.38 no longer tracks where a parse error happened, so an invalid style value reports the token it stopped at but no longer its line and column.

### Shape with HarfBuzz 14.5.1

Shaping moves to harfrust 0.14, which matches HarfBuzz 14.5.1: Bengali ra-phala such as গ্র joins again, marks attach correctly after a ligated multiple substitution, and Hangul runs apply `calt` to the characters around them. A PDF now draws a glyph from a font's SVG table only when that glyph has SVG data.

### Support `unicode-bidi`

`unicodeBidi` with `direction` sets how a box's text joins the bidi algorithm: `embed` and `isolate` give an inline box its own direction, `bidi-override` and `isolate-override` lay its characters out in that direction whatever they are, and `plaintext` lets each paragraph's first strong character pick its direction.

### Space inside list markers as Chromium does

A `list-style-position: inside` marker now lays out as an inline box, as Chromium's does. A `disc`, `circle`, or `square` marker starts 1px earlier. A `disclosure-open` or `disclosure-closed` marker keeps a 0.4em gap from the text instead of 1em.

### Parse an image list that starts with `none`

`background-image: none, url(a.png)` and `mask-image: none, none` were dropped as invalid. A list may now start with `none`.

### Support `full-width` and `full-size-kana` in `text-transform`

`textTransform` takes `full-width`, which puts characters in their full-width forms, and `full-size-kana`, which puts small kana in their full-size forms, alone or with a case: `uppercase full-width`. A space becomes U+3000 only where white space is preserved, as in Chrome.

In Rust, `TextTransform` is now a struct of a `TextTransformCase` and the two flags; `TextTransformCase` converts into it.

### Support `font-language-override`

`fontLanguageOverride` takes an OpenType language system tag, such as `"TRK"`, which picks glyphs and localized forms in place of the system the content language maps to: `lang="ja"` with `font-language-override: "KOR"` draws Korean forms.

### Lay out inline text as Chrome does

Text and inline boxes now lay out with a port of Chromium's inline layout. `text-overflow: ellipsis` and `line-clamp` cut at a character instead of a whole word, a tab advances to the next tab stop, a float that no longer fits beside a line moves below it, and `text-wrap: balance` leaves a paragraph with floats unbalanced, as Chrome does.

### Support `text-align-last`

`textAlignLast` aligns the last line of a block, and a line before a forced break, apart from the others. `text-align: justify; text-align-last: justify` justifies every line, and `auto` keeps aligning a justified block's last line to the start.

### Support the `font` shorthand

`font: italic bold 16px/1.5 Geist, sans-serif` sets the style, weight, size, line height, and family in one declaration, and resets the other font properties it covers. System font keywords such as `caption` are not supported.

`font-weight` now rejects numbers outside 1 to 1000, and `font-family` rejects unquoted CSS-wide keywords and `default`, as browsers do.

### Release fonts a renderer no longer needs

`unregisterFont({ name })` removes a family with all its `unicodeRange` subsets, and `clearFonts()` goes back to the bundled fallback font. A later render that lists a released font registers it again. In Rust, use `Fonts::unregister_family`.

### Keep a keyframe when one of its declarations is invalid

`StyleSheet::parse_loosy` dropped a whole keyframe when one declaration in it failed to parse. Now it drops only that declaration, as it already did in style rules.

### Clamp with `-webkit-line-clamp` only in a vertical `-webkit-box`

As in browsers, `-webkit-line-clamp` now cuts lines only together with `display: -webkit-box` and `-webkit-box-orient: vertical`. Use `line-clamp` to cut lines on any block. `-webkit-box-orient` now sets the axis of a `-webkit-box` only, which ignores `flex-direction`, as in browsers.

## takumi-core@0.30.0

### Read a run's outlines one glyph at a time

`TextRun.outline()` is now `outlines()`, which returns each glyph's outline as SVG path data in the order of `glyphs`, with `null` for a glyph the run's color does not fill. A renderer can draw, animate, or hit-test each letter on its own. Replace `run.outline()` with `run.outlines().join("")`. In Rust, `PaintTree::run_outline` is now `run_outlines`.

### Map each glyph of a paint tree back to its text

A `Glyph` now has `cluster`: where its cluster starts in the run's `text`, in UTF-16 code units. Glyphs of one cluster share it, so a renderer can split a run into words or animate it a letter at a time without guessing from glyph positions.

## takumi-core@0.29.1

### Keep every line `line-clamp` allows

`line-clamp` now limits text by line count alone, as Chrome does. A paragraph that fits its clamp exactly no longer loses its last line to rounding, such as two lines of 42px text at `line-height: 1.04`.

## takumi-core@0.29.0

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

### Embed fonts at their `font-variation-settings` in PDF

PDF output and the paint tree now instance a variable font at the axes `font-variation-settings` sets. Before, they used the default instance, so glyphs drew at the wrong weight or width while the layout used the right one.

### Check small-caps support in each run's own font and script

`font-variant-caps` now checks the font that draws each run, and that font's caps features for the run's script, as Chrome does. A fallback font keeps the small capitals it ships, and a font that lists them only for some scripts synthesizes them for the rest.

## takumi-core@0.28.0

### Keep no fragment items for hidden subtrees

Laying out a `display: none` box no longer keeps fragment items for the boxes under it, which paint never reads. A hidden 48-card panel costs 0.3 ms instead of 2.1 ms per render.

### Shape repeated text once per render

Text that several boxes repeat with the same style is shaped once per render again. A box that reused another's measurement used to drop the shared shape after drawing, so every later box shaped it anew.

### Composite pixels faster

Blending, masking and PNG scanline work run in 16-bit vector lanes, with the same pixels as before. Real templates render about 3% faster.

### Read repeated style values once

Reading a node tree parses each distinct style value once per property and reuses it wherever the tree repeats it. A 48-card dashboard reads its styles in 0.16 ms instead of 0.26 ms.

### Divide by 255 in 16 bits

`div_255` and `mul_div_255` replace `fast_div_255` and `fast_div_255_u32`. Both take bytes or byte products, so their arithmetic fits 16-bit vector lanes.

### Redraw rounded boxes faster

A rounded background drawn at the same place and size as in an earlier render reuses its rasterized mask from the glyph cache. A mask may take at most `glyph_cache::max_entry_bytes`, a 32nd of the budget. `PathCommand::digest` hashes a path for such keys.

### Rasterize inline SVG images once

An `<img>` whose `src` is SVG markup now goes through the render's image cache, as `data:` URIs already do. Repeated renders reuse its parsed tree and rasters instead of redrawing them. Real templates render about 3% faster.

### Parse inline styles faster

A CSS value that fails one way of parsing no longer builds an error message before trying the next. Building nodes from HTML with inline styles takes about 40% less time.

## takumi-core@0.27.0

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

### Write glyph outlines only when a run asks for them

`paint()` no longer writes every run's outline up front. `run.outline()` builds it when called. A 2,000-section document paints 3 times faster in about a third of the memory.

In Rust, `TextRun::outline` is replaced by `PaintTree::run_outline(node, run)`.

### Expand each font stack once per render

A `font-family` stack is matched against registered font subsets once per render, not on every text style. Large documents lay out about 4% faster.

### Write SVG output faster

SVG output and the paint tree's glyph outlines write numbers below 1,000 without float formatting, with the same bytes. A text-heavy SVG renders about twice as fast.

### Read each glyph's ink box once

A glyph's ink box is worked out when the glyph is resolved, not on every use. Large documents lay out about 7% faster.

`ResolvedOutlineGlyph::Plain` and `ResolvedOutlineGlyph::Color` gain an `ink` field, which `outline_ink` computes from their paths.

## takumi-core@0.26.0

### Repeat table headers and footers on every page, as Chrome prints them

- A `tfoot` no taller than a quarter of the page repeats below the last row on each page. The structure tree keeps one `TFoot`.
- A header or footer group repeats only with `break-inside: avoid`. The `thead` and `tfoot` presets set it, as Chrome's print stylesheet does.

### Share computed styles between boxes

Boxes share the parts of their computed style they leave unchanged, as Chrome's do. An 11,000-row table takes about a quarter less memory.

`ComputedStyle` fields now sit in groups named after Blink's, each behind an `Rc`. `RenderContext::style` is an `Rc<ComputedStyle>`, and `RenderContextBuilder::style` still takes a `Box<ComputedStyle>`.

```rust
let width = style.box_data.width;
let color = style.inherited_data.color;

Rc::make_mut(&mut style.box_data).width = Size::default();
```

### Refuse node trees nested deeper than 512 levels

A deeper tree now fails with `nodes nest deeper than 512 levels`, Blink's parser limit, instead of crashing the process. `takumi_html::DEFAULT_MAX_DEPTH` is now `takumi_core::layout::node::MAXIMUM_DOM_TREE_DEPTH`. `takumi::DEFAULT_MAX_DEPTH` keeps its name.

### Break pages as Chrome prints them

- A page break falls between line boxes. A paragraph taller than a page no longer leaves the first page blank, and short paragraphs can split too.
- A line or image taller than a page moves to the next page, then continues over the pages after it.
- A box's top and bottom border and padding stay with its first and last line.
- A table row whose cell padding does not fit moves to the next page whole.

### Lay text out once

Painting, page breaking and PDF output reuse the lines layout made instead of shaping text again. A 1,500-page document renders in about a sixth less memory and a tenth less time.

`FragmentItems`, `OwnContent::fragment_items` and `RenderContext::release_shaped_text` are new.

### Lay out tables as Chrome does

- An `auto`-width table shrinks to fit its content.
- Columns share the width through the CSS table algorithm. Percentage, `min-width` and `max-width` cell widths size their columns.
- `width: min-content`, `max-content`, `fit-content` and `stretch` size a table from its columns.
- `thead`, `tbody` and `tfoot` default to `vertical-align: middle`, as in Chrome.
- `vertical-align: baseline` cells line up on the row's deepest baseline.
- A non-cell inside a row gets wrapped in an anonymous cell.
- Tables with more than 10,000 rows lay out every row. Rows past the 10,000th used to pile up.

### Lay out a node's inline content in one call

- `OwnContent::lay_out_inline` returns a `PaintedInline` with the node's spans, text and runs. Painting the node again in the same content box reuses it, unless an ellipsis cut the content.
- `PositionedInlineRun::resolved_glyphs` is a `ResolvedGlyphs`, an `FxHashMap` keyed by glyph id. Code that only calls `get` keeps working.

### Render in less memory

- An 11,000-row table renders in about 110MB less memory, since the layout tree is freed once layout finishes.
- Anonymous boxes share one layout style, and scenes give back unused list room, so large tables use less memory.
- A clip that covers the whole image, such as `overflow: hidden` on the root, no longer keeps a second mask.
- A full-width `blur-3xl` on a 1200×630 image peaks 38% lower.

## takumi-core@0.25.0

### Report a capped WebP animation as unfinished

A WebP stream cut at the frame cap now reports the same unfinished flag as APNG and GIF instead of claiming it ended.

### Rename the background layer inputs

`BackgroundLayerInput::resolve` and `BackgroundLayersInput::resolve` replace the `Resolve*` structs and free functions.

### Drop unused paint re-exports

`takumi_core::paint` no longer re-exports the tile position helpers, the gradient row states, or `LinearGradientFastPath`; a few layout helpers are crate-private now.

### Clip animation frames that start outside the canvas

A GIF or WebP frame whose origin lies beyond the logical screen no longer panics the decoder. The frame is clipped away instead, as browsers do.

### Build gradient tables through ColorLut

Gradient tiles carry one `lut: ColorLut`. `ResolvedGradientStop::resolve` and `ColorLut::new` replace the free functions.

### Move the border helpers onto their types

`side_bands`, `border_dash_pattern`, `inset_size`, and `rect_offset` are now methods on `BorderProperties`, `BorderStyle`, `Size`, and `Rect`.

### Name the values the paint helpers pass around

`BorderStyle::dash_pattern` returns a `BorderDash`. `resolve_inline_runs`, `inline_background_path`, `glyph_outlines`, and `run_decorations` are methods on `BuiltInlineLayout`, `InlineBackgroundFragment`, and `ShapedRun`.

### Read render settings through RenderContext methods

`time_ms`, `draw_debug_border`, and `dither_gradients` are methods now. `RenderContext::builder()` is unchanged.

## takumi-core@0.24.0

### Break lines where Chromium breaks them

Soft wrap opportunities follow Chromium's table instead of plain ICU, so
`ISBN-2026408` wraps after the hyphen the way a browser wraps it. Text under
`word-break: break-all` still breaks at every character.

### Apply `@media print` rules to PDF output

PDF renders now match the `print` media type, and image renders match
`screen`. `Viewport::media_target` picks which one a render resolves against.

### Round normal line heights like browsers

`line-height: normal` resolves from the primary font as
`round(ascent) + round(descent) + round(line gap)`, as Blink computes it, so
line stacks match browser pixel positions. Fallback-font runs still grow the
line to their own rounded height. Subset groups expand in registration order
when ranks tie, so the primary font is the first registered subset.

### Treat layout values a browser reads as equal as equal

Text outline fragments, uniform border widths, and the ellipsis overflow check
all compare against 1/64px now, the step Blink stores layout on. Each used to
carry its own tolerance, so the same difference counted three ways.

### Paint inline span backgrounds

A `display: inline` span fills its `background-color` under the text, one
rounded fragment per line. Horizontal padding reserves space on the line and
the fragment grows by it, so badge and pill markup renders instead of
silently dropping the background.

### Register multi-family font files in face order

A font file carrying several families (a ttc) registers them in face order.
Fallback selection no longer varies between renderers loading the same file.

### Match browser thickness for text-decoration auto

`text-decoration-thickness: auto` resolves to a tenth of the font size with a
1px floor, as Blink computes it; `from-font` keeps the font's own metric.

### Interpolate legacy-color gradients in sRGB

A gradient with only legacy color stops (hex, named, non-relative `rgb()`,
`hsl()`, `hwb()`) interpolates in sRGB, as browsers do. Modern stops keep
Oklab, and Tailwind gradient utilities pin `in oklab`.

### Combine media queries with `or` and nested groups

`@media (min-width: 600px) or (min-height: 900px)` and nested groups such as
`(width > 100px) and ((height < 500px) or (orientation: portrait))` now parse.
`not` applies inside a group as well.

### Stop decorating line-end whitespace

Underline, overline, and line-through no longer extend over the collapsed
whitespace at a line break, matching browsers for LTR text. RTL is
approximate: the trim lands on the visual right edge.

### Keep parsing a stylesheet past an unknown media query

An unknown media feature such as `(prefers-color-scheme: dark)` used to fail
the whole stylesheet. The query now matches nothing and the rest of the sheet
still applies, as the spec requires.

### Size corner-keyword radial gradients like browsers

An ellipse `radial-gradient` sized `farthest-corner` (the default) or
`closest-corner` passes through that corner, as browsers do; both keywords
previously stopped at the box sides. Side distances are measured absolute,
so a center outside the box keeps positive radii.

### Accept media query range syntax

`@media (width >= 768px)` and `@media (400px < height <= 700px)` now parse
alongside `min-width` and `max-width`. A bare `(width)` matches any non-zero
viewport width.

### Dither gradients under the dithering option

With `dithering` set, gradient fills add ordered Bayer noise before 8-bit
quantization, as Chrome does, so slow ramps stop banding. The old output pass
that reduced every pixel to 128 levels is gone; `floyd-steinberg` is now a
deprecated alias of `ordered-bayer`. The default output is unchanged.

### Match `resolution` and `aspect-ratio` media queries

`@media (resolution >= 2dppx)` reads the render's device pixel ratio, in
`dppx`, `x`, `dpi`, or `dpcm`. `@media (aspect-ratio >= 16/9)` reads the
viewport's ratio. Both take the range syntax and the `min-`/`max-` prefixes.

## takumi-core@0.23.1

### Apply text-fit to text with letter or word spacing

`text-fit` shrink and grow now scale text that sets `letter-spacing` or
`word-spacing`. Both used to disable the fit silently, so a spaced headline
overflowed instead of shrinking.

## takumi-core@0.22.0

### Stop drawing a hairline on borderless sides

A border on only some sides drew faint lines along the sides that had none, in PDF and in SVG. Those sides now draw nothing.

### Capture fixed and absolute descendants with transforms and filters

Transforms, transform properties, offset paths, filters, and backdrop filters now capture fixed and absolute descendants. Those descendants position against that ancestor, matching Blink.

### Add `units` for the absolute length constants

`takumi_core::units` exports the CSS absolute units in 96 dpi pixels, so page geometry and CSS lengths resolve through one set of constants instead of each crate rederiving them.

### Embed JPEG and WebP images

`images` took bytes in any raster format, but only PNG reached the page: a JPEG or a WebP failed the whole render. Both embed now, and a JPEG keeps its own compression instead of being decoded and re-encoded.

### Draw list markers for `<ol>` and `<ul>`

List items rendered with no bullet or number. A `display: list-item` box now generates a marker: `list-style-type`, `list-style-position` and `list-style-image` pick what it draws and where it sits, and `<ol start>` and `<li value>` set the count.

### Snap border and outline widths to whole device pixels

`border-*-width`, `outline-width` and `outline-offset` now follow the CSS `snap a length as a border width` rule. Anything thinner than one device pixel draws as one, so a hairline stops fading in and out with its position. The rest rounds toward zero, so `1.5px` draws as `1px`.

## takumi-core@0.21.0

### Honor emoji variation selectors in font selection

When emoji render from registered fonts (`emoji: "from-font"`), a codepoint followed by `U+FE0F` now picks a registered color font and one followed by `U+FE0E` a registered monochrome font. `font-family` order does not affect either. Bare codepoints keep following the stack, matching browsers.

### Honor `widows` and `orphans` at page breaks

A cut through a paragraph keeps at least `orphans` lines at the bottom of the page and `widows` lines at the top of the next. Both are inherited CSS properties and default to 2, the Chromium print default. Set both to 1 to disable the limits. Minimums the page cannot fit are dropped for that page.

## takumi-core@0.20.0

### Resolve `rem` against the viewport instead of the outermost node

`rem` used the computed `font-size` of the tree's outermost node, so a `text-2xl` there silently scaled every `rem` length below it, including the whole Tailwind spacing scale. `rem` and `rlh` now resolve against the viewport's font size. A tree rooted at an `<html>` element keeps the old basis, since CSS makes that element the root; the JS `fromHtml` returns one for a full document.

## takumi-core@0.19.1

### Accept `text-decoration: none`

`none` is the initial value of `text-decoration-line`, but the parser rejected it and failed the whole render. Both `text-decoration` and `text-decoration-line` now parse `none` as no decoration.

## takumi-core@0.19.0

### Restore JPEG, WebP and GIF decoding

`takumi` disables `takumi-core`'s default features and never re-enables image decoding, so every build decoded PNG and ICO only. A WebP source failed with `The image format could not be determined`. `image-decoding` is now a `takumi` feature as well, on by default, and it splits into `jpeg`, `webp` and `gif` for a build that wants one format and not the others. The napi and wasm bindings turn it on too.

## takumi-core@0.18.1

### Replace the unmaintained `paste` with `pastey`

`paste` has been unmaintained since 2024, and `cargo audit` reports RUSTSEC-2024-0436 for it. `pastey` is a maintained fork with the same macro surface, so the generated code is unchanged.

## takumi-core@0.18.0

### Map a cluster's glyphs to its source text once

In Devanagari and other scripts that attach marks to a base letter, the base and its mark form separate clusters over the same source text. Every glyph claimed that whole range, so `मोटा` came out of the PDF text layer as `ममोटटा`. Overlapping glyphs now share one range and one `/ActualText`, and every glyph gets a codepoint mapping so a viewer without `/ActualText` support does not read a raw glyph index.

### Key text layout on the stroke width

Two passages of the same words in the same font shared one shaped layout, so a `-webkit-text-stroke` width set on the second was drawn at the first one's width.

### Widen a clipped background by the text stroke

A transparent `-webkit-text-stroke` reveals a ring of the background painted through the glyphs. In PDF that ring was missing: the background pass widened the coverage by the faux bold alone, so the output disagreed with the image and SVG backends.

### Stroke the span that asked for it

`-webkit-text-stroke` was read off the element holding the text, so a `span` setting it for itself came out unstroked, and a nested one turning it off still got the parent's outline. The stroke now travels with the text run, in every backend.

## takumi-core@0.17.0

### Decide an inline outline's stroke once

`SizedFontStyle::outline_stroke` says whether a `<span>`'s `outline` paints and how to dash it. Five items in `takumi_core::layout::inline` no longer leave the crate.

### Build an inline layout request from the box it fills

`InlineLayoutRequest::in_content_box` and `in_available_space` build a request from the box it fills.

### Animate colours in sRGB

An animated or transitioned colour now interpolates in sRGB with premultiplied alpha, the space CSS Color 4 gives legacy colours, instead of Oklab. Midpoints between distant hues shift to match a browser.

### Paint a border ring from one place

`paint_border` fills a border ring, two for `double`, or strokes a uniform dashed or dotted one. `PaintDevice` gains `stroke_shape`. A fully transparent border no longer reaches the output.

### Paint a background colour from one place

`PaintDevice` and `FillShape` let shared painting code drive a rasterizer, an SVG writer or a PDF writer.

### Route shared codepoints to the subset that declares them

A Google Fonts subset encodes more than the `unicode-range` it was cut for, and the Cyrillic and Greek ones also carry the ASCII space and the Latin capitals. Selection took the first subset whose glyphs covered a character, in family-name order, so those codepoints left the Latin subset and every word split into separate runs. Subsets now rank by the range they declare, lowest first.

### Draw every border ring from the shared painter

The SVG backend draws its borders through the shared painter. A `double` border fills two rings instead of stroking two centerlines.

### Place replaced content from one place

`object-fit` and `object-position` place replaced content from one place. An `object-position` past 100% now clips to the content box.

### Ask a background layer once whether it paints

`BackgroundImage::paints` replaces the three spellings each backend had for the same question.

PDF used to treat a `url()` layer as unpaintable when built without the `images` feature, which skipped the whole background-image pass rather than that one layer.

### Resolve background layers once, for every backend

`takumi_core::layout::background` works out how many tiles a `background-image` layer paints and where each one goes. The raster and SVG backends each carried a copy of that arithmetic. Rasterizing a tile stays with the backend that draws pixels.

### Decide a box's paint in one place

`BoxPainter` decides what a box paints — its background shape, colour, shadows and outline — for every backend.

### Skip the ink an underline runs through, in every backend

`text-decoration-skip-ink` breaks an underline where the glyph outlines cross it, in every backend. A gap inside a letter stays a gap.

### Paint text decorations from one place

`paint_run_decorations` paints a run's underline, overline and line-through for every backend.

### Rotate hue from the same matrix everywhere

`takumi_core::filter::ColorMatrix` turns a colour-transforming `filter` function into the matrix Filter Effects defines for it. The raster backend had written the `hue-rotate` coefficients out a second time and rounded the angle to whole degrees first, so `hue-rotate(45.5deg)` rotated by 45.

### Collect a box's shadows once

`BoxPainter::shadows` resolves `box-shadow` and splits it into the layers inside the box and the ones outside, so a backend no longer walks the list itself.

A fully transparent shadow is dropped. Two backends used to keep it and paint nothing.

### Stack text shadows the way a browser does

The raster backend painted `text-shadow` in list order, putting the last one on top. CSS puts the first one there, so a stack of glows came out inverted. `SizedFontStyle::painted_text_shadows` walks them back to front for every backend, and drops the ones nobody sees.

### Resolve inline boxes once, for every backend

`resolve_inline_box` places an inline box's replaced content or nested subtree, shared by the SVG and PDF backends.

### Shade a 3D border in every backend

`inset`, `outset`, `groove` and `ridge` borders now shade their sides in the SVG and PDF backends, as the raster backend already did.

### Keep the rest of a `style` attribute when one declaration fails

A value this crate cannot read, such as `width: fit-content`, discarded every other declaration in the same `style` attribute. It now invalidates only itself, which is the recovery CSS asks for and what a `<style>` sheet already did.

### Paint the outline above the content

An `outline` painted under the box's own text and images, so a negative `outline-offset` disappeared behind them. CSS 2.1 Appendix E paints the outline last, and every backend now does.

### Draw dashed, dotted and double borders in PDF

`dashed`, `dotted` and `double` borders and outlines now draw in PDF instead of falling back to solid.

## takumi-core@0.16.0

### Clip elements with `clip-path`

`inset()`, `ellipse()`, `polygon()` and `path()` now clip an element and its decorations, as a real PDF clipping path rather than a rasterized mask.

`clip_shape_commands` in takumi-core resolves a basic shape to path commands, which is where the raster backend's copy of that geometry now lives too.

### Link to anchors inside the document

`<a href="#section">` now resolves to the element with that `id` and lands on the page holding it, so a table of contents works inside the PDF. A fragment matching no element is dropped rather than written as a link that goes nowhere.

`Node::id` is public, alongside the existing `href`, `alt` and `tag_name` accessors.

### Bound allocations and loops driven by untrusted input

Three denial-of-service paths are closed. SVG rasterization and canvas allocation now cap at 16M pixels and return an error past it, instead of aborting on a huge allocation. A `background-size` past `i32::MAX` no longer wraps a repeat step negative and loops forever.

## takumi-core@0.15.0

### Vendored resvg updated to 0.48.1

Pulls the upstream parser and filter fixes: nested `svg` transforms are no longer applied twice, a missing `width`/`height` is computed from the viewBox aspect ratio, `href` takes precedence over `xlink:href`, `fr` is inherited for radial gradients referenced via `href`, and oversized filter regions no longer panic.

### `Node::alt` keeps empty values

`alt()` now returns `Some("")` for an explicitly empty attribute, so callers can tell a decorative image apart from a missing `alt`.

## takumi-core@0.14.1

### Render bare `border-t`/`border-r`/`border-b`/`border-l`/`border-x`/`border-y`

The side utilities only parsed with a width suffix, so plain `border-b` drew nothing.

## takumi-core@0.14.0

### Add PDF hyperlinks, outline, and document metadata

Anchors with an `href` become clickable link annotations, at the box for block anchors and per text run for inline ones. An `outline: true` option builds PDF bookmarks from `h1`–`h6` headings, and a `metadata` option fills the document's title, description, authors, keywords, and creator.

## takumi-core@0.13.0

### Add corner-shape

`corner-shape` and its per-corner longhands render `round`, `squircle`, `bevel`, `scoop`, `notch`, `square`, and `superellipse(<number>)` corners, and interpolate in animations per the spec. The shape applies wherever `border-radius` does: borders, backgrounds, box shadows, masks, and overflow clipping. Corner curves use Chromium's superellipse approximation, so a squircle here matches one drawn by a browser.

## takumi-core@0.12.0

### Add box-decoration-break

`box-decoration-break: slice | clone` parses. The paged PDF backend uses it to decide how a box painted across page fragments closes its edges: `slice` (the default) leaves the edge at a break open, matching browser print behavior, while `clone` paints every fragment's complete borders and background. Cloned padding is paint-only and does not reserve layout space.

### Paint fractional border widths evenly

Layout rounding snapped border widths to whole pixels per edge, so a uniform 2.5px border could come out as a 2px top and a 3px bottom depending on where each edge landed on the pixel grid. Border widths now keep their fractional values through layout rounding and paint with coverage antialiasing, matching how browsers draw them.

### Add break-before, break-after, and break-inside

The three fragmentation properties parse with their page values: `break-before: page`, `break-after: page`, and `break-inside: avoid`. Raster and SVG output ignores them; the paged PDF backend consumes them. `ShapedRun` now carries its source text range and per-glyph cluster ranges for text-extraction backends, and the JPEG, WebP, and GIF decoders sit behind a new default-on `image-decoding` feature so slim builds can drop them.

## takumi-core@0.11.0

### Place the underline below descenders with text-underline-position

`text-underline-position` now parses and applies. `under` puts the underline at the bottom edge of the em box rather than at the font's underline metric, so it clears descenders. `auto` and `from-font` keep the font's underline metric, which is what the renderer already did. `left` and `right` are rejected, since they only mean something in vertical writing modes, which takumi does not support.

## takumi-core@0.10.0

### Register a font from bytes the caller already holds

`FontSource::from_shared` takes an `Arc<dyn AsRef<[u8]> + Send + Sync>` and passes it to the font system untouched, so a memory-mapped face stays paged from disk instead of being copied onto the heap, which for a CJK family is tens of megabytes that never reach the heap at all. WOFF and WOFF2 still decompress into a fresh buffer.

### Register a font straight out of the binary

`FontSource::from_static` takes a `&'static [u8]`, so an `include_bytes!` face is read where it already sits, in the read-only segment, and the caller writes no `Arc` of its own: the one held internally wraps the slice reference, never a copy of the font. Its blob id comes from the address and length instead of a hash of the content, so registering a 30 MiB CJK face no longer reads through every page of it and the face is paged in a glyph at a time.

## takumi-core@0.9.0

### Bound calc() depth, var() substitution size, and list interpolation length

Four places in the CSS value layer let caller-supplied text drive unbounded recursion or allocation. `calc()` recursed once per leading unary sign and once per nested `calc(`. `var()` substitution capped neither its nesting nor its total substituted bytes; its cycle guard is pushed and popped per reference, so it stops a property referencing itself but not fan-out, and `--n: var(--n-1)var(--n-1)` doubles per link. `RepeatToLcm` list interpolation allocated the full LCM of the two list lengths. A `calc()` resolving to NaN or infinity reached taffy unclamped, where every other `Length` arm is clamped on its way through `to_px`.

Release builds abort on panic, so a stack overflow or a failed allocation here took down the host process instead of returning an error. The limits match Blink: depth 100, 2 MiB of substituted text (the value the spec and Firefox use as well), and 1000 interpolated list entries.

### Replace `ResolvedGlyphPlacement` with `geometry::Placement`

`Placement` moves into `takumi_core::geometry` and takes over from `ResolvedGlyphPlacement`, which described the same four fields. `BuiltInlineLayout::resolved_glyphs` is now keyed to `Arc<ResolvedGlyph>`, so a glyph cache hit stops copying the outline commands.

### Key the glyph caches on font content instead of blob identity

`Blob::new` draws its id from a global counter, and that id is part of the key for the shared resolved-glyph and glyph-mask caches, as well as parley's shaping data cache. Registering the same face again produced a fresh id, so a second renderer, or one rebuilt to reclaim memory, missed every glyph the face had already resolved and filled the budget with entries nothing would hit again. The id is now a hash of the decoded font bytes, so identical faces share cache entries no matter how often they are registered.

### Couple the overflow axes and stop mixed overflow from blanking a node

`overflow-x` and `overflow-y` were read straight off the computed style, so `overflow-x: hidden` next to `overflow-y: visible` stayed mixed. CSS Overflow 3 says a `visible` axis paired with one that is neither `visible` nor `clip` computes to a scrolling value instead, which is why Chrome clips both axes there. `resolve_overflows` now applies that coupling, so the pair reaches layout, painting, and the SVG backend already resolved. `clip` next to `visible` is a legal combination and still passes through untouched.

That legal pair then hit a second bug. The mask builder marks an unclipped axis with `u32::MAX`, and the identity-transform fast path narrowed it with `as i32`, which truncates to `-1` rather than saturating. The clip rectangle came out empty, so the node rendered nothing at all. The comparison now clamps before narrowing, matching the rotated path, which had always compared in `u32`.

## takumi-core@0.8.0

### Share the glyph caches across worker threads

The glyph mask and resolved-glyph caches were thread-local maps under one process-wide byte counter, but eviction only pruned the inserting thread. An idle worker kept its share forever, so real retention multiplied with the thread pool (the emoji-bitmap growth noted in #1023). Both caches are now process-global `quick_cache` instances splitting the same 8 MiB budget: a glyph resolved on one thread is a hit on every thread, and eviction is global. `GlyphCache` methods take `&self` and `get` returns a clone; `set_glyph_cache_max_bytes` now applies to caches not yet used, so call it before the first render.

## takumi-core@0.7.0

### Move resolved-glyph types to `resources::glyph`

Glyph rasterization — resolving a shaped glyph to a bitmap or vector outline — now lives in its own `resources::glyph` module, split out of the font registry it was tangled with. `ResolvedGlyph`, `ResolvedOutlineGlyph`, and `ResolvedColorLayer` move there from `resources::font`; imports of those types need updating.

### Decode animated GIF frames on demand instead of holding the whole timeline

Once a render scrubbed past the first frame, an animated GIF decoded and kept every remaining frame, so the encoded bytes, the first frame, and all later frames stayed resident at once — and none of it counted against the image cache budget. Frames past the first now decode at draw size when they are sampled and drop right after, so a GIF holds only its encoded bytes and first frame. Output is unchanged.

### Stop untrusted SVG from reading local files via `<image href>`

An `<image>` or `<feImage>` element whose href is a filesystem path is no longer read from disk when parsing untrusted SVG markup or applying SVG filters. The string href resolver is disabled at both entry points, matching the nested-SVG path that already ignored external references. `data:` URI images keep working.

### Bound the thread-local glyph caches by bytes

The resolved-glyph and glyph-mask caches were thread-local maps capped at 4096 entries each: per-entry size was unbounded, the cap multiplied per worker thread, and overflowing flushed the whole map so hot glyphs paid the rebuild cost. Both caches now weigh entries in bytes against one process-wide 8 MiB budget, tunable through `takumi_core::resources::glyph_cache::set_glyph_cache_max_bytes`. Going over budget first drops entries no recent render touched, then only as many fresh ones as the overage requires; the map is never flushed whole. A retention test renders the same content 200 times and asserts live heap bytes stay flat, so budget regressions fail in CI.

### Halve peak memory for native WebP decode

Native WebP decode now writes straight into a caller-owned buffer via `WebPDecode` with external memory, dropping the extra full-frame copy `WebPDecodeRGBA` required. Already-RGBA sources decoded through the `image` crate also skip one transient full-frame clone (`into_rgba8`). Output is bit-identical.

### Cut wasted work in style matching

`record_matches` no longer pushes entries for empty declaration blocks, and the per-node ancestor bloom filters (one multi-kilobyte copy per node) are replaced by a single counting filter walked along the DFS ancestor chain. Rendered output is unchanged.

### Unify decoded resources behind one budgeted cache

Decoded images had a byte budget, but each SVG kept up to 32 rasterized pixmaps outside it, and every render re-parsed its stylesheets from scratch. `ImageCache` is now `ResourceCache`: SVG sources, their rasterized pixmaps, and parsed stylesheets all weigh against the same budget as decoded images. The default budget drops from 64 MiB to 16 MiB and becomes configurable — `new Renderer({ cacheMaxBytes })` in the bindings, `ResourceCache::new(max_bytes)` in Rust, with `0` disabling caching. SVG rasters and parsed stylesheets now also survive across renders, so a server re-rendering the same template stops re-rasterizing and re-parsing per request. Rust callers: `RenderOptions.stylesheet` is now `Arc<StyleSheet>`; pass `sheet.into()`.

### Skip the style-match arena allocations when no CSS rules apply

`match_stylesheets_view` now filters the stylesheet rules before it builds the per-node match buckets, and returns early when nothing survives. Renders driven only by inline styles or Tailwind classes (the common case) no longer allocate the per-node bucket vectors or walk the matcher for zero rules. Rendered output is unchanged.

### Decode downscaled WebP at the target size

Native WebP sources drawn smaller than their pixel size now decode through libwebp's `use_scaling`, so the full-size frame is never allocated (~6 MB instead of ~48 MB for a 12 MP hero). libwebp's rescaler replaces the in-house resampler on this path, which can shift pixels slightly; wasm keeps the full-decode path.

### Add `font-kerning` and `tab-size`

`font-kerning: auto | normal | none` toggles the shaper's `kern` feature; an explicit `font-feature-settings` still wins on a tag conflict. `tab-size: <number>` expands preserved tabs to that many spaces (default 8) before shaping. Preserved tabs previously reached the shaper as U+0009 and rendered a font-dependent glyph, so tab characters under `white-space: pre` now render correctly.

### Share one path-builder helper between layout and raster

`takumi-core` and `takumi-raster` each kept a private single-impl trait wrapping `Vec<PathCommand>` pushes, plus two more one-method traits that existed only for method-call syntax. The push helpers now live once as the public `takumi_core::geometry::PathBuilder` trait; the private traits are gone. Rendered output is unchanged.

## takumi-core@0.6.3

### Drop whitespace between absolute-only block siblings

When every element child of a block container was absolutely positioned, the whitespace text nodes from pretty-printed HTML formed an inline formatting context that swallowed the out-of-flow boxes, so none of them rendered. The whitespace drop now also runs when the only in-flow content is whitespace, keeping the absolute children in the layout.

### Serialize `text-fit: none` without its target and limit

The computed value of `text-fit` kept the target and limit keywords after `none`, so `none per-line 50%` round-tripped verbatim. Chromium drops both, since neither scales anything when the value is `none`. The serializer now stops after `none`.

### Keep whitespace collapse state across empty inline spans

An empty span with `white-space: pre` reset the cross-span collapse state, so a boundary space next to it could double up or vanish. Empty spans now leave the state untouched, matching Blink's opaque-to-collapsing empty text items.

### Honour per-element white-space when collapsing inline text

Inline whitespace collapsing read the block's white-space value for every span, so a `white-space: pre` child inside a normal-collapsing parent lost its spaces and line breaks. Each span now collapses against its own value. `<br>` also carries a `white-space: pre` preset, so its line break survives.

## takumi-core@0.6.2

### Ellipsize nowrap text without a break opportunity

`text-overflow: ellipsis` with `white-space: nowrap` only kicked in when the text could wrap, so a single long token was clipped with no ellipsis. Overflow detection now also checks the line's inline advance against the box, matching how Blink truncates any overflowing line at a character boundary.

## takumi-core@0.6.1

### Include glyph ink extents in text paint bounds

Text paint bounds only covered the advance × (ascent + descent) metrics box, so isolation surfaces (opacity, filters) clipped ink outside it: synthetic-italic overhang, faux-bold outset, and negative bearings. Node paint bounds now merge each glyph's ink extents.

## takumi-core@0.6.0

### Accept raw RGBA pixels as an image source

An image node's `src` takes `{ width, height, data, premultiplied? }` and renders the pixels without decoding; the `Bitmap` JSX helper wraps it as an `<img>`.

## takumi-core@0.5.1

### Feed filter layers to resvg without a PNG roundtrip

Hand the premultiplied layer pixels to the vendored resvg pipeline through a new raw image kind, dropping the unpremultiply + PNG encode/decode in `apply_svg_filter`.

### Fix inherited resvg filter and parser bugs

Correct the spotlight Y offset, drop-shadow sRGB double conversion and displacement-map premultiplied reads; guard href cycles, turbulence seed overflow, convolve-matrix size overflow and oversized blur/morphology radii; make `<switch>` skip text branches and paint fallbacks apply for non-paint-server references.

### Prune the dead text node chain from vendored resvg

Remove `Node::Text`, the text tree types and their render, clip and paint-server arms; the parser already dropped text elements with the text feature stripped.

### Route vendored resvg image decoding through the core decoders

SVG-embedded raster images now decode through the shared image pipeline, dropping the imagesize and zune-jpeg dependencies and tiny-skia's png-format feature.

### Apply filter references without building a render tree

Parse `<filter>` markup straight into resolved filters and run them on the layer pixels, skipping the synthetic document render.

### Vendor resvg into takumi-core

Replace the external resvg dependency with a vendored copy of usvg + resvg 0.47, stripped of the text, svgz, system-fonts, memmap-fonts and writer features and the CLI. Rendering output is unchanged.

### Stop blend isolation from clipping text descenders

Include plain text nodes' glyph ink in scene paint bounds; `mix-blend-mode` on a text node no longer cuts glyphs that overflow the line box. Bounds now report unknown instead of underestimating for styles whose ink extent is not measured (shadows, outlines, text strokes), falling back to full-viewport isolation.

### Sample conic gradients deterministically

Replace the per-pixel libm `atan2` in conic gradient sampling with Skia's `xy_to_unit_angle` polynomial, so every platform renders identical conic output and sampling gets cheaper.

## takumi-core@0.5.0

### Apply filter references without the base64 roundtrip

`apply_svg_filter` hands the layer to resvg through a custom href resolver as fast-compressed PNG bytes, dropping the base64 encode, data-URI decode, and multi-megabyte XML parse.

### Support SVG filter references in `filter`

`filter` and `backdrop-filter` accept `url(data:image/svg+xml,...)` with inline `<filter>` markup, mixing freely with filter functions. The raster backend executes the graph through resvg; the SVG backend emits the markup verbatim.

### Accept SVG sources without xmlns

Inline SVG image sources no longer need an `xmlns` declaration. Data-URI decoding and base64 encoding are shared through `resources::image` (new `to_data_url`).

## takumi-core@0.4.0

### Decode GIF frames on the raw `gif` decoder

Composite frames on one reused canvas instead of the `image` crate's per-frame allocations; skipped frames no longer allocate or premultiply.

### Decode GIF frames lazily

Decode only the first GIF frame up front and the rest on first sample past it; static renders no longer decode the whole animation. `GifSource::frame_at_time` returns `Arc<ImageBuffer>` and `RenderedImage::Borrowed` becomes `Sampled`.

### Claim generic font families from the JS font API

Font descriptors accept `generic` (e.g. `"monospace"`), so stacks like Tailwind's `font-mono` resolve to registered fonts without naming the family.

### Stream PNG decode at draw size

Non-interlaced PNGs decode row-by-row through a streaming resampler, so downscaling never materializes the full-size buffer. Output is byte-identical to decode-then-resize.

### Decode bitmaps at draw size

Bitmaps loaded through `ImageCache` stay encoded until draw time, decode scaled to the box they are drawn into, and cache per content and target size. Adds `ImageSource::Encoded`; `get_or_decode` returns it instead of `Bitmap` for PNG/JPEG/WebP. `cache: "none"` keeps returning an eagerly decoded `Bitmap`.

### Memoize GIF frames at draw size

Frames past the first decode scaled to the box the GIF is drawn into, so an animation's memoized timeline holds draw-sized frames instead of canvas-sized ones. Adds `GifSource::frame_at_time_covering`.

## takumi-core@0.3.3

### Ignore null style values

Skip `null` and `undefined` style declarations instead of failing to deserialize the style.

### Fix inline SVG data URIs truncated at `#`

Percent-escape `#` in data URI bodies so inline SVGs are not cut off at the first fragment delimiter.

## takumi-core@0.3.2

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

## takumi-core@0.3.1

### Fix gradient stop snapping panic for oversized stop lists

Gradients with more color stops than the LUT can hold no longer panic. The
sample-index clamp and normalization passes stay within LUT bounds.

### Cap image decode dimensions and GIF frame volume

Decoders reject images beyond 8192x8192 (via `image::Limits` for PNG and JPEG,
dimension checks for WebP) and GIFs beyond a total-frame pixel budget, stopping
decode-bomb OOM.

## takumi-core@0.3.0

### Refactor `font_families` and `lang` option type

Now both option takes resolved value instead of raw strings.

## takumi-core@0.2.0

### Drop `background-blend-mode` from the `background` shorthand

The `background` shorthand parsed a blend-mode token and reset
`background-blend-mode`, unlike browsers, where the shorthand touches neither. It
now leaves `background-blend-mode` alone; set it through the longhand. The
`blend_mode` field is gone from the `Background` shorthand value.

### Seal the `parlance` font model out of the public `style` API

`#916` grepped only `parley::`, so it missed `parlance` (the parley font
model) leaking through `style`. This follow-up seals it:

`FontFeature`, `FontVariation`, and `Tag` are now takumi-owned structs,
replacing `parlance::tag::{FontFeature, FontVariation, Tag}` in
`ComputedStyle::font_feature_settings`/`font_variation_settings`.
`FontWeight::Absolute` holds a plain `f32` instead of
`parlance::font::FontWeight`. `ComputedStyle::lang` is now `Option<Lang>`, a
takumi-owned BCP-47 tag, instead of `Option<parlance::language::Language>`.
`FontStretch`, `FontStyle`, `FontWeight`, `FontFamily`, and
`resources::font::GenericFamily` lose their `From<_>`/`Into<_>` impls
targeting `parlance` types; the conversions are now `pub(crate)` inherent
methods (`into_parlance`/`to_parlance`/`from_parlance_generic`) called only
at the shaping boundary.

Also dropped two unused `From<FontFamily> for parlance::FontFamily` impls
with no callers in the crate.

### Seal remaining `taffy`/`parley` leaks out of the public `style` API

`Position`, `Display`, `AlignItems`, `JustifyContent`, `BoxSizing`, `Direction`,
`FlexDirection`, `FlexWrap`, `Overflow`, `TextAlign`, `GridPlacement`,
`GridAutoFlow`, `GridRepetitionCount`, and `GridTemplateAreas` no longer
implement `From<_>` for their `taffy`/`parley` counterparts; the conversions
are now `pub(crate)` inherent methods (`into_taffy`/`into_parley`).
`TextWrapMode`, `WordBreak`, and `OverflowWrap` lose their `parley` `From`
impls the same way. `ResolvedVerticalAlign::apply` is now `pub(crate)`.

`takumi-raster`: dropped the unused `From<OutputFormat> for image::ImageFormat`
impl, which pinned the `image` crate into the public API without being called
anywhere.

### Represent the `none`/`normal` initial values of `max-*` and gaps

`max-width` and `max-height` are now a `MaxSize` value whose initial is `None`
(unbounded), instead of borrowing `Length`'s `auto`. `column-gap`, `row-gap`, and
the `gap` shorthand are now a `Gap` value whose initial is `Normal`. Rendering is
unchanged — `none` resolves like the old unbounded default and `normal` computes
to `0` — but the values now round-trip through `to_css` as `none`/`normal`.

### Seal `tiny_skia` and `image` types out of the public API

Glyph outline paths now use core-owned `geometry::PathCommand`/`geometry::Point`
instead of `tiny_skia::PathSegment`/`Point`. `ResolvedBitmapGlyph::pixmap`
(`tiny_skia::Pixmap`) is now `image: ImageBuffer`. `ImageBuffer::from_rgba`
(`Cow<RgbaImage>`) is now `from_rgba_bytes(Vec<u8>, width, height)`.
`layout::border::BorderProperties`'s path-building methods take
`Vec<geometry::PathCommand>` instead of `Vec<tiny_skia::PathSegment>`.

### Seal `parley::Layout` out of the inline-layout boundary

`BuiltInlineLayout::{layout, custom_inline_boxes}` are now private; the
measure-only walk moves into `BuiltInlineLayout::measure_runs`, returning
core-owned `MeasuredInlineRun`/`MeasuredInlineBox` (run text borrows the
layout). `get_parent_font_metrics`, `resolve_inline_line_metrics`,
`resolve_inline_line_states`, and `scale_text_fit_x` are no longer public.

### Replace `parley::GlyphRun` with a core-owned `ShapedRun` at the paint boundary

`PositionedInlineRun::glyph_run` is now `ShapedRun` (owned glyphs, brush, metrics,
font data) instead of `parley::GlyphRun<'l, InlineBrush>`; `PositionedInlineRun`
and `InlineRunLayout` drop their lifetime. `run_decorations` takes `&ShapedRun`.

### Seal `taffy` geometry types out of the public API

`layout::border::BorderProperties`, `shadow::SizedShadow`, `layout::inline::InlineBoxItem`,
and the other geometry-touching public items now use core-owned
`geometry::{Size, Rect, Point}` instead of `taffy::{Size, Rect, Point}`.
`layout::tree::LayoutResults::layout` returns an owned `geometry::ComputedLayout`
instead of `&taffy::Layout`. `LayoutTree::compute_layout` and the paint scene
(`build_stacking_contexts`, `NodePaint`, `layout::tree::OrderedChild`) now use
core-owned `geometry::{AvailableSpace, NodeId}` instead of `taffy::{AvailableSpace,
NodeId}`; `NodeId::ROOT` replaces the removed `root_node_id()` accessors. `taffy`
remains the layout engine at the `compute_layout` internals and `Style`
construction.

## takumi-core@0.1.0

### Merge `takumi-css` into `takumi-core`

Fold the CSS parsing, cascade, value types, selector matching, and `@keyframes`
layer back into `takumi-core` and drop the separate `takumi-css` crate. The
`style` module is reachable through `layout::style` as before; `matching` is now
crate-private. Core builds at `opt-level = "z"`, shrinking the napi `.node` ~7%
and the wasm binary ~8% with no render-path regression.

### Hide internal style/layout items from the public API

Roughly 200 CSS value types, parsing helpers, and internal accessors across `style::properties`,
`style::stylesheets`, `style::tw`, `style::selector`, and `layout` are now crate-private; they were
never meant to be constructed or matched on directly. `StyleSheet::property_rules` and
`apply_stylesheet_animations` are crate-private; use `StyleSheet`'s public parsing/query surface
instead. Gradient direction/keyword helpers (`GradientKeywordDirection`, `HorizontalKeyword`,
`VerticalKeyword`) stay public since they're reachable through `LinearGradientDirection`.

### Render backdrop-filter in the SVG backend

SVG has no native backdrop source, so the backdrop is the scene replayed up to
the element, run through an SVG `<filter>` chain, then clipped to the border
box and attenuated by the element's mask and clip-path. Adds
`ComputedStyle::has_shape_mask` and `Filter::is_drop_shadow`.

### Drop `serde_bytes::ByteBuf` from `ImageSourceInput::Buffer`

The `Buffer` variant exposed `serde_bytes::ByteBuf` in the public API. It now
holds a `Vec<u8>` with `#[serde(with = "serde_bytes")]`, keeping the FFI
bytes wire format while keeping `serde_bytes` out of the surface.

### Match the Chromium UA stylesheet for default element styles

Parse the relative font keywords `bolder`/`lighter` (`font-weight`) and
`larger`/`smaller` (`font-size`), resolving to the values Chromium uses. Expand
the default element presets to cover lists, `sub`/`sup`, `ins`/`del`, forms,
`details`/`summary`, and `search`.

### Seal `parley` out of the font API

`FontResource::override_info` takes a takumi-owned `FontOverride` (family name,
weight, style, width, axes) instead of `parley`'s `FontInfoOverride`, and
`FontResource::generic_family` takes a takumi-owned `GenericFamily` newtype with
named constants (`GenericFamily::SANS_SERIF`, …) re-exported from the prelude.
`FontSource` is an opaque struct over raw bytes. Callers no longer depend on
`parley`.

### Make subset-group font selection deterministic

Subsets registered under one logical family (via `FontResource::subset_of`) were kept
in registration order. Callers commonly register fonts concurrently, so that order — and
therefore which subset won for a codepoint covered by more than one (e.g. overlapping
weight subsets, where the loser is faux-bolded) — varied per process. Identical input
could render to different bytes run to run.

Subsets are now held in a `BTreeSet`, ordered by their family name, so expansion and
selection no longer depend on registration timing. Same input renders identically.

### Rename `resource` naming to `image`

`Node::resource_urls`/`Style::resource_urls`/`StyleDeclarationBlock::resource_urls` are now
`image_urls`, and `ImageResourceError` is now `ImageError` — everything they cover is image
loading, so the names say so.

### Mark public enums `#[non_exhaustive]`

The node and image enums (`NodeKind`, `ImageSource`, `ImageSourceInput`,
`ImageCacheMode`), the property identifiers (`LonghandId`, `ShorthandId`,
`PropertyId`, `StyleDeclaration`), and the spec-tracking value enums (`BlendMode`,
`Filter`, `BasicShape`, `ContentValue`, `TextTransform`, `WhiteSpaceCollapse`,
`OffsetPath`, `ImageScalingAlgorithm`, `Position`) can gain variants without a
breaking change. Match them with a wildcard arm.

### Serialize filter, grid track, and gradient values as valid CSS

`filter`/`backdrop-filter` and grid track lists were comma-joined
(`blur(3px), grayscale(0.5)`, `50px, 100px`) where CSS wants spaces, via the
shared `Vec` serializer. `ToCss` now carries a per-type `LIST_SEPARATOR`
(default `, `), overridden to a space for `Filter` and `GridTemplateComponent`.
Linear, radial, and conic gradients also placed the color-interpolation method
after a comma (`to right, in srgb`); it now sits in the leading clause
(`to right in srgb`). The output re-parses instead of dropping these
properties.

### Seal `selectors`, `tiny_skia`, `image`, and `smallvec` out of the public API

Selector matching moved into a `matching` module generic over a caller-supplied
`MatchableNode`; `CssRule`, `LayerName`, `Ident`, `SelectorImpl`, `PseudoClass`,
and `PseudoElement` are crate-private, keeping `selectors` off the public API.
The `From<Color>` conversions to `image::Rgba` and
`tiny_skia::PremultipliedColorU8` are gone; the raster backend converts
internally. `StyleDeclarationBlock::declarations` and
`DeclarationImportance::custom_properties` are crate-private with `len`/`is_empty`
accessors, dropping `smallvec` from the API. Gradient LUT, tile-position, and
transfer-table helpers plus the gradient tile types moved into a `paint` module
the backends use directly, keeping `tiny_skia` off the prelude.

### Seal `cssparser` and parse values via `FromCssStr`

`FromCss`, `ParseResult`, `CssToken`, `CssSyntaxKind`, and `CssExpectedMessage`
are now `pub(crate)`, keeping `cssparser` off the public API. Parse CSS value
types from strings through the new `FromCssStr` trait
(`Length::from_css_str("12px")`), which returns an owned `ParseError`
(`PartialEq`/`Eq`). The value-list types are plain aliases rather than newtypes:
`Filters` = `Vec<Filter>`, `GridTemplateComponents` = `Vec<GridTemplateComponent>`,
and `BackgroundImages`/`BackgroundSizes`/`BackgroundRepeats`/`PositionValues` =
`Box<[_]>`.

### Remove taffy/parley/image types from the public API

`Affine::transform_point`, `ComputedStyle::local_transform`/`has_non_identity_transform`,
`OffsetAnchor::resolve`, `PositionValue::to_point`, and `BorderRadiusPair::to_px` now take
separate `width`/`height` (or `x`/`y`) `f32` params and return tuples instead of `taffy::Point`/
`taffy::Size`. `Affine::decompose_translation` is removed; read `.x`/`.y` directly.
`SizingContext::container_size` is private; use the new `set_container_size` setter.
`ComputedStyle::to_taffy_style`/`creates_stacking_context`, `LineHeight::into_parley`,
`Float::resolve`/`Clear::resolve` are now crate-private. Dropped the `From<image::RgbaImage>`
impls for `ImageSource`/`ImageData`; convert through `ImageBuffer::from_rgba` instead.
`style::fast_div_255`/`fast_div_255_u32` moved under `style::math`. `NodePaint::container_size`
and `build_stacking_contexts` take `(Option<f32>, Option<f32>)` tuples instead of `taffy::Size`,
and the new `Error::InvalidLayoutNode` variant replaces the `From<taffy::TaffyError>` conversion.

### Hide the encoder and layout crates behind opaque `Error` variants

`Error::PngError`, `WebPEncodingError`, `GifEncodingError`, `ImageError`, and
`LayoutError` exposed the `png`, `image_webp`, `gif`, `image`, and `taffy`
crates. They collapse into `Error::Encode` (an opaque boxed source, built via
`Error::encode`) and `Error::Layout(String)`, so the public API no longer
tracks those crates' versions. `EmptyAnimationFrames` and
`MixedAnimationFrameDimensions` also drop their `format` fields.

### Stop exposing the parsed SVG tree as a public field

`SvgSource::tree` was a public `resvg::usvg::Tree` field, leaking `usvg` into
the API. It is now `pub(crate)`, with a `dimensions()` accessor for the canvas
size that callers actually need.

## takumi-core@0.1.0-rc.4

### Merge `takumi-css` into `takumi-core`

Fold the CSS parsing, cascade, value types, selector matching, and `@keyframes`
layer back into `takumi-core` and drop the separate `takumi-css` crate. The
`style` module is reachable through `layout::style` as before; `matching` is now
crate-private. Core builds at `opt-level = "z"`, shrinking the napi `.node` ~7%
and the wasm binary ~8% with no render-path regression.

### Remove taffy/parley/image types from the public API

`Affine::transform_point`, `ComputedStyle::local_transform`/`has_non_identity_transform`,
`OffsetAnchor::resolve`, `PositionValue::to_point`, and `BorderRadiusPair::to_px` now take
separate `width`/`height` (or `x`/`y`) `f32` params and return tuples instead of `taffy::Point`/
`taffy::Size`. `Affine::decompose_translation` is removed; read `.x`/`.y` directly.
`SizingContext::container_size` is private; use the new `set_container_size` setter.
`ComputedStyle::to_taffy_style`/`creates_stacking_context`, `LineHeight::into_parley`,
`Float::resolve`/`Clear::resolve` are now crate-private. Dropped the `From<image::RgbaImage>`
impls for `ImageSource`/`ImageData`; convert through `ImageBuffer::from_rgba` instead.
`style::fast_div_255`/`fast_div_255_u32` moved under `style::math`.

### Mark spec-tracking CSS value enums `#[non_exhaustive]`

`BlendMode`, `Filter`, `BasicShape`, `ContentValue`, `TextTransform`,
`WhiteSpaceCollapse`, `OffsetPath`, `ImageScalingAlgorithm`, and `Position` can
gain variants as their specs grow without a breaking change.

### Hide internal style/layout items from the public API

Roughly 200 CSS value types, parsing helpers, and internal accessors across `style::properties`,
`style::stylesheets`, `style::tw`, `style::selector`, and `layout` are now crate-private; they were
never meant to be constructed or matched on directly. `StyleSheet::property_rules` and
`apply_stylesheet_animations` are crate-private; use `StyleSheet`'s public parsing/query surface
instead. Gradient direction/keyword helpers (`GradientKeywordDirection`, `HorizontalKeyword`,
`VerticalKeyword`) stay public since they're reachable through `LinearGradientDirection`.

### Seal `parley` out of the font resource API

`FontResource::override_info` now takes a takumi-owned `FontOverride` (owned
family name, weight, style, width, axes) instead of `parley`'s
`FontInfoOverride`. `FontSource` is an opaque struct over raw bytes rather than
an enum exposing a `parley` blob. Callers no longer depend on `parley`.

### Rename `resource` naming to `image`

`Node::resource_urls`/`Style::resource_urls`/`StyleDeclarationBlock::resource_urls` are now
`image_urls`, and `ImageResourceError` is now `ImageError` — everything they cover is image
loading, so the names say so.

### Hide the encoder and layout crates behind opaque `Error` variants

`Error::PngError`, `WebPEncodingError`, `GifEncodingError`, `ImageError`, and
`LayoutError` exposed the `png`, `image_webp`, `gif`, `image`, and `taffy`
crates. They collapse into `Error::Encode` (an opaque boxed source, built via
`Error::encode`) and `Error::Layout(String)`, so the public API no longer
tracks those crates' versions. `EmptyAnimationFrames` and
`MixedAnimationFrameDimensions` also drop their `format` fields.

### Seal `cssparser` and parse values via `FromCssStr`

`FromCss`, `ParseResult`, `CssToken`, `CssSyntaxKind`, and `CssExpectedMessage`
are now `pub(crate)`, keeping `cssparser` off the public API. Parse CSS value
types from strings through the new `FromCssStr` trait
(`Length::from_css_str("12px")`), which returns an owned `ParseError`
(`PartialEq`/`Eq`). The value-list types are plain aliases rather than newtypes:
`Filters` = `Vec<Filter>`, `GridTemplateComponents` = `Vec<GridTemplateComponent>`,
and `BackgroundImages`/`BackgroundSizes`/`BackgroundRepeats`/`PositionValues` =
`Box<[_]>`.

## takumi-core@0.1.0-rc.1

### Make subset-group font selection deterministic

Subsets registered under one logical family (via `FontResource::subset_of`) were kept
in registration order. Callers commonly register fonts concurrently, so that order — and
therefore which subset won for a codepoint covered by more than one (e.g. overlapping
weight subsets, where the loser is faux-bolded) — varied per process. Identical input
could render to different bytes run to run.

Subsets are now held in a `BTreeSet`, ordered by their family name, so expansion and
selection no longer depend on registration timing. Same input renders identically.

## takumi-core@0.1.0-rc.0

### Drop `serde_bytes::ByteBuf` from `ImageSourceInput::Buffer`

The `Buffer` variant exposed `serde_bytes::ByteBuf` in the public API. It now
holds a `Vec<u8>` with `#[serde(with = "serde_bytes")]`, keeping the FFI
bytes wire format while keeping `serde_bytes` out of the surface.

### Own `GenericFamily` so callers don't depend on `parley`

`FontResource::generic_family` took a `parley::GenericFamily`, forcing callers
to add `parley` as a dependency. It now takes a takumi-owned `GenericFamily`
newtype exposing the families as named constants (`GenericFamily::SANS_SERIF`,
etc.), re-exported from the prelude.

### Mark the core node and image enums `#[non_exhaustive]`

`NodeKind`, `ImageSource`, `ImageSourceInput`, and `ImageCacheMode` can now gain
variants without a breaking change, so the surface stays stable across 1.0.

### Stop exposing the parsed SVG tree as a public field

`SvgSource::tree` was a public `resvg::usvg::Tree` field, leaking `usvg` into
the API. It is now `pub(crate)`, with a `dimensions()` accessor for the canvas
size that callers actually need.

## takumi-core@0.1.0-beta.6

### Support `text-underline-offset`

Add the `text-underline-offset` property, accepting `auto` or a `<length-percentage>` that shifts the underline away from the text. Percentages resolve against `1em`. Applies to the raster and SVG backends.

### Support `font-variant` properties

Add `font-variant` and its `font-variant-ligatures`, `font-variant-numeric`, `font-variant-east-asian`, `font-variant-caps`, and `font-variant-position` longhands. Each maps to OpenType features and resolves before `font-feature-settings`, which still wins on a tag conflict. `font-variant-alternates` and `font-variant-emoji` are out of scope, and missing features are not synthesized.

### Support `background-origin`

Add the `background-origin` property (`border-box`, `padding-box`, `content-box`), which sets the area that `background-position` and `background-size` resolve against. The `background` shorthand reads `<box>` values: the first sets origin and clip, a second overrides clip.

The initial value is `padding-box`, matching CSS, so backgrounds on bordered boxes now position against the padding box instead of the border box.

## takumi-core@0.1.0-beta.3

### Render text language-aware with the `lang` attribute

The `lang` attribute sets a node's language and inherits to its descendants; a
nested `lang` overrides, and an empty or invalid value clears it. The language
reaches the shaper as the locale, so the same code point draws its
language-specific glyph (Han unification across `ja` / `zh` / `ko`) and lines
break per language. Pass `lang` in the render options to set a default for the
whole tree.

## takumi-core@0.1.0-beta.2

### Expand subset font-family without borrowing the font context

A render holds the font context borrowed while it builds text layout, so per-element
`font-family` skipped subset-group expansion and routing relied on the fallback bucket, which
followed `fontique`'s hash iteration order. Content registered with `subset_of` (Rust) or
`subsetOf` (JS) could route to the wrong subset, and the result changed between renders.
Expansion now reads the subset groups without that borrow, and the fallback bucket follows
registration order.

## takumi-core@0.1.0-beta.1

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

## takumi-core@0.1.0-beta.0

### Split `takumi` into `takumi-core`, `takumi-raster`, and `takumi-svg` behind a re-export facade

### Minimize the public API

`takumi::prelude` exposes the stable data structures, entry-point functions sit at the crate root, the full backend crates move behind an `unstable` feature, and backend internals drop to `pub(crate)`.

### Rename the `raster` feature to `raster-backend`

This mirrors `svg-backend`, and `rayon` no longer enables it implicitly.
