## takumi-pdf@0.28.0

### Clearer errors and option hints for common mistakes

Calling `render()` with `format: "svg"` now points to `renderSvg()`, calling `renderAnimation()` with two arguments points to the single-object form, and unknown option warnings now hint at `timeMs`, `emoji`, `outline`, `size`, `pdfa`, `authors`, `description`, and `lang`.

```ts
await render(card, { width: 1200, height: 630, format: "svg" });

// Before
// Error: InvalidArg, unknown variant `svg`, expected one of `webp`, `png`, `jpeg`, `ico`, `raw`

// After
// TypeError: render() does not output SVG. Call `renderSvg(element, options)` instead.
```

### Render paged documents as one image per page

- Render paginated documents as one PNG, JPEG, WebP, or SVG per page with a `%d` (or zero-padded `%03d`) placeholder in `-o`, matching the PDF layout (`@page` rules, margin boxes, `--page`, `--margin`, `--pages`, `--header`, `--footer`, `--background`, `--dpr`, and `--quality`).

  ```sh
  takumi report.html -o page-%02d.png --dpr 2
  # writes page-01.png, page-02.png, ...
  ```

### Add bleed to printed pages

Set `@page { bleed: 3mm }` to print 3 mm beyond each edge. The PDF records the finished size in TrimBox and the extent of the bleed in BleedBox. Page backgrounds paint to the bleed edge.

### Smaller WebAssembly downloads

With gzip, the image module is 4.8 KB smaller and the PDF module is 6.5 KB smaller. With Brotli, they are 3.3 KB and 4.6 KB smaller. The uncompressed files grow by about 18 KB each.

### Large pages with utility classes resolve styles four times as fast

A page whose stylesheet registers many `@property` rules, as Tailwind CSS v4 writes them, no longer copies a custom property whose value stays the same. The style tree of a large page takes 97 ms instead of 388 ms. The output does not change.

### PDFs and page images show animations of headers, footers, and narrow pages at their end

The CLI draws a PDF or a page image when its CSS animations have ended. It now also counts animations in `--header` and `--footer`, and those in `@media` rules for the width between the margins.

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

## takumi-pdf@0.27.0

### Large tables and text render faster

PDF rendering reads font metadata once on load and reuses its buffers from one text run to the next.

### `text-box` trims the space above and below text

```jsx
<div style={{ padding: 16, textBox: "trim-both cap alphabetic" }}>Buy now</div>
```

With `textBox` on a button or a title, its text is measured from the cap height of the first line to the baseline of the last. Equal padding then looks equal above and below the label. `text-box-trim` and `text-box-edge` work on their own too.

### The first render in a new process starts sooner

The JSX converter loads only when a document uses JSX, and the CommonJS build of `takumi-pdf` no longer starts the ES module loader. The first PDF of a new Node process is ready about 6 ms sooner from CommonJS and 1 ms sooner from an ES module.

### Long PDFs without `position: fixed` render faster

A PDF of a 2,000-row table takes about 8% less time on four threads, and about 5 MB less memory at its peak.

### Repeated paragraphs render faster

Takumi can reuse the glyphs and positions of a whole paragraph when the text and font settings match. Longer paragraphs take up more of the font’s existing shaping budget.

### Long tables render faster

Rows with the same styles and structure share their layout work, and equal text in a column is measured once. A PDF of a 2,000-row table takes about 6% less time on native and 8% less in WebAssembly.

### Clearer hints for relative font paths, uncovered PDF characters, and root paths

A relative path in `fonts` now explains that a string is fetched as a URL.

```js
await render(card, { fonts: ["./fonts/Brand.woff2"] });
// Before: the error of `fetch`
// After: Cannot fetch relative font path "./fonts/Brand.woff2". Pass a full http(s) URL, or read the file and pass its bytes in { data }.
```

`PdfError::UncoveredCharacters` now mentions setting `uncoveredText` to `"placeholder"` or `"blank"`. In `takumi-cli`, a denied path directly under `/` or a drive root now explains that a leading `/` resolves from the filesystem root instead of suggesting `--allow-read /`.

### The WebAssembly downloads are smaller

Font code that takumi never runs is left out of `@takumi-rs/wasm` and `takumi-pdf`.

## takumi-pdf@0.26.4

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

## takumi-pdf@0.26.3

### Unknown style object names log a warning

When a React `style` object contains a property name takumi does not support, such as `bakgroundColor` or `msrgin`, the render now warns once telling you to check its spelling. The `unsupported-css` warning matches the code used for stylesheets. Vendor-prefixed names, inert properties such as `cursor`, and entries set to `""` or `false` stay quiet.

```tsx
await render(<div style={{ bakgroundColor: "red" }} />, { width: 100, height: 50 });

// Before: no warning
// After:  takumi: ignored the property `bakgroundColor` in a `style` object, since takumi does not support it. Check its spelling.
```

### Scaled WebP photos render faster and use less memory

Scaling large WebP images down to card size is faster on both native and WebAssembly with byte-for-byte identical output. On a 2400x1600 photo scaled to 1200x800, a full native render drops from 38 ms to 26 ms for lossy WebP and from 42 ms to 18 ms for lossless WebP, while peak memory for lossless WebP drops by 4.5 MB. In WebAssembly, the same render drops from 53 ms to 37 ms for lossy WebP and from 63 ms to 31 ms for lossless WebP.

### Fonts name the source that could not be read

When a font fails to decode, the error identifies it by name, URL, or byte length. URLs from `fonts` and `fontFromUrl` omit credentials, queries, and fragments. Data URLs are labeled `data URL` with the byte length when available.

```ts
await renderer.registerFont({ name: "MyFont", data: badBytes });

// Before: Error: Unsupported font format
// After:  Error: Unsupported font format (MyFont, 2 bytes)
```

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

### Clearer errors for `margin` strings and the unknown `page` option

Passing a string other than `"auto"` to `margin` now lists the accepted forms and points to CSS `@page` rules for lengths with units. Passing an unknown `page` option now explains that `size`, `landscape`, and `margin` belong at the top level or in a CSS `@page` rule.

```ts
await render("<p>Hi</p>", { margin: "16mm" });
// Before: Error: InvalidArg, unknown variant `16mm`, expected `auto`
// After:  Error: `margin` takes a number in CSS px, `"auto"`, or `{ top?, right?, bottom?, left? }`, not "16mm". Set `margin` in a CSS `@page` rule for lengths with units.

await render("<p>Hi</p>", { page: { size: "A4" } });
// Before: Warning: ignored the option `page`, since `render` has no option of that name. Did you mean `pages`?
// After:  Warning: ignored the option `page`, since `render` has no option of that name. Pass `size`, `landscape`, and `margin` at the top level, or set them in a CSS `@page` rule. `pages` is for per-page `header` and `footer` overrides.
```

## takumi-pdf@0.26.2

### Values from `var()` count toward the style memory limit

A long `font-family` or a `marker` URL that comes from `var()` now counts toward the 256 MiB that the styles of one render may copy.

### Large tables lay out and render faster

Tables with single-line cells now reuse measured lines directly and skip empty table decoration work, reducing layout and PDF generation time without changing output.

### `pages` errors show the accepted object shape

A `pages` value that is not an object now throws an error that names the accepted shape (`{ first?, last?, odd?, even? }`). For a string such as `"A4"` it also says that paper size belongs in `size`. Invalid `pages.first` / `last` / `odd` / `even` entries also name `{ header?, footer? }`.

### Bytes passed as the document throw an error

A `Buffer` or `Uint8Array` was drawn as its byte values, and an `ArrayBuffer` as `[object ArrayBuffer]`. All three now throw a `TypeError` that says to decode the bytes first.

```ts
const html = await readFile("card.html");

// Before: draws "60100105118…". After: throws a TypeError
await render(html);

// Decode the bytes first
await render(html.toString("utf8"));
```

### Rules under the same `@scope` share their roots

Rules of one style sheet that repeat the same `@scope` now find its roots once.

### Many elements with the same animation render faster

Elements that share an `@keyframes` rule now also share its merged keyframes.

### Scaled photos render much faster

Scaling large PNG and JPEG photos down to card size takes far less time on both native and WebAssembly. On a 2400x1600 photo scaled to 1200x800, a full native render drops from 24 ms to 16 ms for PNG and from 33 ms to 19 ms for JPEG, and the same render in WebAssembly drops from 35 ms to 23 ms for PNG and from 43 ms to 31 ms for JPEG.

Opaque pixels of the photos we measured stay within 1 of 255 per channel of earlier versions. Edges that are almost transparent can change more in their stored color, and some that came out in a wrong color are right now. Update any stored checksums of rendered images that scale bitmaps.

## takumi-pdf@0.26.1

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

## takumi-pdf@0.26.0

### Elements that match the same rules share one list of them

Such elements now take less memory. A render holds at most 33,554,432 rules across its different lists. Elements past that keep only their own styles, with a warning.

### Image limits account for the work each filter does

A raster image can now use 4,294,967,296 units of drawing work, twice the previous allowance. Backgrounds and offscreen layers count toward the total. SVG convolution and noise filters count their samples. CSS and SVG blurs count the pixels written at each resolution.

A render that exceeds the allowance returns `TooManyPixels`. The largest output image still has 67,108,864 pixels.

### Warnings for skipped selectors and SVG content

A nested selector that is too large, and SVG content past one of the SVG limits, are still left out. Each now reports a warning.

### Very large `line-height` values stay finite

A `line-height` that works out too large is now held at the largest finite number, and one that is not a number becomes 0.

### Floats that move across pages lay out faster

PDF layout now does less work for the lines beside floats that moved to a later page.

### An `inline-flex` box inside a flex item keeps its height

A line that holds an `inline-flex` box with a flex child now sits on the baseline of that child's first line. In a flex item such a line was too tall. With 16px Geist it shrinks from 26px to 21px, the height it already has in a block. A table row with baseline-aligned cells can grow by 5px. PDF pages can break at other places.

### PDFs reuse the shape of repeated text shadows

Several shadows on the same text can share one mask when they have the same blur radius. Each shadow keeps its own color and position. The edges of overlapping shadows can look slightly different.

### Clip paths count toward the paint limit in PDFs

A PDF writes a `clip-path` path again for every element it clips, so each copy now counts toward the paint commands of the document. Past the limit the clipped content is left out and the render reports a warning.

### The downloads of a render can hold 256 MiB together

The images and `@font-face` files of one render now share a limit of 256 MiB, next to the limit of 32 MiB for each file. A render that goes past it rejects with an error that names the file. At most 16 files download at a time. When you set `images.maxBytes` above 256 MiB, all the files together can hold that much.

### `allowUrl` receives the URL as it is requested

`allowUrl` and a custom `fetch` now receive each URL the way `new URL(url).href` writes it. `https://example.com` gains its `/`, a default port is dropped, spaces become `%20`, and `..` segments are resolved. A relative path is normalized too and stays relative, so `img/../a.png` becomes `a.png`. If `allowUrl` or your `fetch` compares whole strings, write them in that form.

A renderer now asks a render's `allowUrl` before it draws with a font it kept from an earlier render, as it already does for images. It asks about the URL the file came from after redirects.

### Text in many inline layers paints faster

Each inline layer now reads only its own text and backgrounds.

### The lists in the styles of a document can take 256 MiB

An element whose style differs from its parent's can have its own copy of lists such as `box-shadow`, `filter` or `grid-template-columns`. When the copies of a document take more than 256 MiB, the elements after that are drawn without styles, with a warning.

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

### Boxes that share a path resolve it once

Boxes of the same style and size share the shape of their `clip-path`, and boxes that move along the same `path()` with `offset-path` measure it once. This takes less time and memory.

In `takumi-core`, `ClipKind::Shape` and `ClipKind::ClipPath` hold an `Arc<FillShape>`, and `ClipKind::shape` returns the region of either kind.

## takumi-pdf@0.25.0

### Detailed color fonts keep their colors

A PDF or SVG may now draw 67,108,864 path commands of color glyphs, four times as many as before. A PDF that used many different letters of a detailed color font, such as Bitcount Grid Single Ink, drew the later ones in the text color. Text that goes past a color glyph limit now reports a warning.

In the `takumi-core` crate, `ColorGlyph::record` takes the `Warnings` it reports to.

### Migration

```diff
-ColorGlyph::record(&font, location, glyph, &budget)
+let warnings = Warnings::empty();
+ColorGlyph::record(&font, location, glyph, &budget, &warnings)
```

## takumi-pdf@0.24.0

### Many fonts register quickly

Registering a font no longer copies the fonts a renderer already holds. Renders that list many fonts finish sooner and take less memory. A render that runs while a font is added keeps the fonts it started with.

### WebAssembly starts faster in Node.js

`takumi-pdf` and `takumi-paint` no longer load Node.js's HTTP client to start their WebAssembly module, and `@takumi-rs/helpers` builds its `Intl.Segmenter` on first use.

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

### PDFs report a glyph with too many points

A CFF2 or variable font whose glyph has more points or contours than an embedded font can store now fails with an error.

```ts
// `font` has a glyph with 70,000 points.
await render(html, { fonts: [font] });

// Before
// A PDF whose font counts 4,464 points.

// After
// The render rejects.
```

### PDFs accept more fonts and use less memory

These fonts now work in a PDF. Before, the render failed.

- CFF fonts that use `div`, `dotsection` or arithmetic, or that draw an accented letter with `endchar`
- Fonts whose `post` table names fewer glyphs than the font has
- Fonts whose `hhea` table counts more or fewer advances than `hmtx` has
- Fonts with a record in the `name` table that points outside it, which the PDF leaves out

Interlaced grayscale and palette PNG images keep their bit depth in a PDF. They take less memory, and palette images make a smaller file.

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

### Limit the stops a repeating radial gradient writes into a PDF

A PDF has no repeating radial gradient, so `takumi-pdf` writes every repeat as stops of its own. A `repeating-radial-gradient()` with hundreds of color stops could write hundreds of thousands. It now writes about 65,000 at most. Past that its repeats become wider, as they already did past 512 repeats.

### Emoji fonts take less memory

Fonts that store their emoji as pictures, such as Noto Color Emoji, keep each emoji at the size it is drawn instead of its full size. An emoji whose picture is damaged still draws its outline, in a PDF now in the color of the text.

### The first picture in a Node.js process is ready sooner

Importing a renderer opens fewer files, and a font passed as bytes takes less time in the first render that uses it.

When you pass bytes or a compiled `WebAssembly.Module` to `@takumi-rs/wasm`, `init()` no longer loads Node.js's HTTP client. With either input, you can call `initSync()` while `init()` is pending. Renderers you create after `initSync()` keep working when `init()` finishes.

### PDFs with a lot of text are smaller

Spacing between glyphs is now written without digits that nobody can see. A long text of 900 paragraphs takes less than half the space, and no glyph moves by more than 0.05 thousandths of the font size.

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

### A figure in a tagged PDF is named after the image it shows

A `<figure>` with a hidden image before the visible one took the alternative text of the hidden one. It now takes the text of the first image it draws.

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

### WebAssembly renderers stop after a trap

If a WebAssembly call traps, the first call reports the original error. Later calls on that instance explain how to start again. Reload the page to load the module again. On Cloudflare Workers, the module loads again when the platform starts a new isolate. A new renderer in the same module still shares the failed instance.

Ordinary errors, such as an invalid font, leave the renderer ready for the next call.

### Use the same JSX and font options for PDF and paint

Pass a promise for your font list directly to `fonts`. The `jsx` option also applies to PDF headers, footers, and page overrides. Pass `signal` to cancel `paint()` or `measure()` even after preparing a document. To download images from `graphemeImages` or `loadFallbacks`, use `prepare()`.

```ts
// Before
await render(invoice, { fonts: await fonts });

// After
const options = { fonts, jsx: { tailwindClassesProperty: "classes" } };
await render(invoice, options);
await paint(invoice, options);
```

### Long wavy underlines render faster

A wavy underline that reaches far past the page now costs about what its visible part costs.

### Clearer errors for PDF options of the wrong shape

The error for `size`, `margin`, `pageRanges` or `tagged` now names the accepted forms.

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

### Table rows in PDFs have no lines between their cells

The backgrounds of cells that touch and share a color are now drawn as one rectangle. This removes the hairlines some PDF viewers showed between them, and makes PDFs with long tables smaller.

### A refused redirect is reported under the URL you asked for

When `allowUrl` refuses a redirect, or a redirect leads to an address that cannot be fetched, the error now names the URL the render asked for. Renders that wait for the same download share that error.

### WebAssembly renderers keep a smaller cache by default

The default `cache.maxBytes` drops from 128 MiB to 32 MiB per WebAssembly renderer. This leaves more memory for drawing on workers with limited memory. If you reuse many large images or fonts, the renderer may have to load them again sooner. Native renderers still default to 128 MiB. Your own `cache.maxBytes` setting still takes precedence.

### A deeply nested `calc()` no longer overrides a valid width

If a `calc()` expression without variables nests more than 75 levels deep, Takumi ignores the declaration and lists it in `ignoredDeclarations`. For example, a preceding `width: 10px` now stays at 10px instead of reverting to `auto`.

### Renderers keep fewer copies of one-off documents

When you render different documents from HTML or JSON strings in succession, the renderer now releases each parsed tree after drawing it. Preparing a document first still lets the next render use that tree. If you draw the same document repeatedly, the renderer keeps its parsed tree for reuse.

### Write PDFs to a file or stream in Rust

Use `takumi_pdf::render_to` to send a PDF to any `std::io::Write`. It sends each page as soon as it is finished. The pages look the same, but object numbers and file IDs can change.

### Migration

`render` still returns a `Vec<u8>`. To write to an open file, pass it directly. If you match on every `PdfError` variant, handle `PdfError::Io` for write failures.

```diff
- let bytes = takumi_pdf::render(options)?;
- file.write_all(&bytes)?;
+ takumi_pdf::render_to(options, &mut file)?;
```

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

### A lower limit for nested tables in WebAssembly

In WebAssembly, tables nested more than about 64 levels now return the "too deep" error, and other boxes keep the limit of 192 levels. Native renders use a stack of 16 MiB (`RENDER_STACK_SIZE`), and in Node.js a render returns an error when its render workers cannot start.

### Pasted control characters no longer stop a PDF

Text copied from a word processor can hold U+000B, its line break inside a paragraph, and other control characters nobody sees. The PDF shows the font's empty box there, as an image does. PDF/A, PDF/UA and `uncoveredText: "blank"` leave a gap instead.

```ts
const pdf = await render("<p>line\u000Bbreak</p>");
// Before: throws `No font the text can use draws (U+000B)`
// After: a PDF, and the copied text has a space there
```

With `uncoveredText: "placeholder"`, the box of a missing character now copies as that character.

### Generated images sit in the line like any other image

An image from `content: url()` lays out and paints as an `<img>` in the same place would.
`takumi-core` no longer has `ReplacedInlineBox`, `VisualInlineBox`, `InlineBoxKind`, `MeasuredInlineBox` or `PaintedInline::inline_boxes`.

Measuring a render no longer lists an absolutely positioned box among text a second time, with no size.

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

### takumi-pdf renders on worker threads in Node.js and Bun

`takumi-pdf` now renders with `@takumi-rs/core` in Node.js and Bun, so your server keeps answering requests while a PDF renders. Your code stays the same.

```ts
import { render } from "takumi-pdf";

const pdfs = await Promise.all(invoices.map((html) => render(html)));
```

In Next.js, add `takumi-pdf` to `serverExternalPackages`, so a standalone build or a deploy includes the native binary.

Where `@takumi-rs/core` does not load, `takumi-pdf` still renders with WebAssembly and warns once. Browsers, edge runtimes such as Cloudflare Workers, and Deno keep using WebAssembly.

The native binary of `@takumi-rs/core` now holds the PDF renderer too and is about 4% larger to download on Linux x64.

`takumi-pdf` now also builds in a Next.js route with Turbopack, and with esbuild for Node.js. Both failed on the WebAssembly import before.

A CSS `filter` on a JPEG image renders on the native binding. The WebAssembly build still rejects it with `Image could not be decoded`.

### JSX sends less data for repeated elements

When the bindings send a node tree as JSON, each built-in preset travels as its tag name. A table with hundreds of cells sends `"td"` for each cell instead of repeating the same declarations. `fromJsx` still returns the declarations, and custom presets keep their values.

### Repeated emoji with shadows take less time to draw in PDFs

PDF rendering does less work when the same bitmap emoji appears several times on a line with a blurred `text-shadow`.

### Keep one layout candidate per box

When a box continues onto another page, its parent already holds the fragment it chose. Layout now keeps only the latest candidate for reuse. A box that resumes at a different break still lays out again.

### A PDF holds only the images its pages show

An image in a box across several pages was written on each of them, also where only the empty part of the box shows. With `pageRanges`, the file could hold an image that none of its pages shows. The image is now written on the pages where it shows.

### Named `@page` rules take less memory

PDFs with named `@page` rules now take less memory.

### PDFs keep the reading direction of right-to-left text with marks

A glyph and its marks can share one character. Takumi now marks the surrounding text as right-to-left in the PDF even when several glyphs share that character. Copying text still depends on how the reader handles PDF reading order.

### Long tables render in about half the time

A PDF of a table with 2,150 rows renders in 158 ms in WebAssembly, down from 298 ms, and its file is 11% smaller. In Node.js and Bun, where `takumi-pdf` now uses the native binding, it takes 67 ms. The same table with inline styles, drawn as an image, takes 110 ms instead of 214 ms.

### Font downloads take only the documented `images` options

Fonts and `@font-face` files download with the `fetch`, `timeout`, `maxBytes` and `allowUrl` of `images`. Other properties of that object stay out of the font request.

### Long PDFs render faster on machines with more than one core

The native binding and the CLI now compress finished pages on other cores while the next pages are laid out. The file is the same byte for byte. Rust users can turn this on with the new `rayon` feature of `takumi-pdf`.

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

### Two versions of a font stay apart in a PDF

Two font files with the same names, metrics and checksum field were embedded as one font, so text in the second one could show or copy the glyphs of the first. A PDF now tells fonts apart by the content of their files.

### The tags of a PDF name only the pages in it

With `pageRanges`, a tagged PDF kept the text of the headings on the pages left out, in the structure tree. It now holds the headings and link targets of the pages that are written.

### `background-clip: text` shows each page its own lines

In a PDF, a block with `background-clip: text` that breaks over pages drew all of its lines on top of each other on every page. Each page now shows only its own lines, and the gradient continues from page to page.

### The background of `<body>` covers the whole picture

The background of `<html>` now covers the whole image. If `<html>` has no background, Takumi uses the background of `<body>` unless either element has CSS containment. It used to stop at the element's box, so a `<body>` with a margin, rounded corners, or little content left the rest of the image transparent.

In a paged PDF it covers the area inside the margins of every page. A gradient or an image takes its size and position from the box of `<html>` and repeats from there.

Node trees and JSX without `<html>` or `<body>` render as before.

If you draw a scene with `takumi-core` yourself, handle the new `ChunkPart::Canvas`, which paints this background. `BoxPainter::of_canvas` prepares it.

### Fonts with `cache: "none"` leave every renderer

A document can be prepared by one renderer and rendered by another. A font with `cache: "none"` stayed in the renderer that prepared it. Now both let it go once the render settles, and the next render that lists the font loads it with its own loader. A document that nobody renders lets its fonts go when it is garbage collected.

### A shared cache finds entries by 128-bit keys

A shared cache now finds images, stylesheets, fonts and glyphs by a longer key that each process makes for itself. For images and Tailwind classes it also compares the content it holds with the content you passed. Your output stays the same.

`FontResource::id()` now differs from one process to the next, so do not store it. When an optional font passed as bytes fails to load, the warning gives its size instead of an internal key.

### PDFs with images use less memory

An embedded JPEG or PNG keeps the bytes it came in, and a decoded image splits its transparency in place. Fonts, masks and patterns are no longer copied on their way into the file.

### The PDF module no longer includes `write-fonts`

`takumi-pdf` writes the outlines of variable and CFF2 fonts itself. The files stay the same.

## takumi-pdf@0.23.3

### Keep Next.js routes small

A Node.js route that imports `takumi-pdf/next` no longer packs the whole project when Next.js builds it with Turbopack. Such a route could pass the size limit of the host and fail to deploy.

## takumi-pdf@0.23.2

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

### Smaller WebAssembly files

The WASM files of `takumi-pdf` and `takumi-paint` are smaller. The output is unchanged.

### Renders with bitmaps read the styles once

A render given or fetching PNG, JPEG, WebP or GIF images resolved the styles a second time, and WASM copied every image for it. Only SVG images need that now.

The first render also loads the renderer and runs your components at the same time.

### JPEG images decode in half the time in the WASM build

The WASM build decodes JPEG images about twice as fast and is smaller. Colors now match Chrome's, which moves a pixel by a few levels out of 255 in some images. A damaged JPEG draws the part that can be read, or reports that it failed to load.

### Pasted line separators no longer break a PDF

Text copied from a document or a CMS can hold U+2028 or U+2029, which nobody sees. A PDF failed with an error about a missing glyph, and an image drew an empty box. They now draw as a space, as in Chrome.

### The WebAssembly module is about 130 KB smaller

`@takumi-rs/wasm` and `takumi-pdf` now read WebP images with a decoder of Takumi's own, and `@takumi-rs/wasm` writes lossless WebP files with its own encoder. The files it writes stay byte for byte the same.

### Inset shadows follow `corner-shape`

An inset `box-shadow` on a box with `corner-shape: bevel`, `scoop` or another shape was cut with round corners. Its inner edge now has the shape of the box.

A mask that uses `mask-composite` or `mask-clip` no longer prepares its layers twice.

### An option with a wrong name is reported

`takumi-pdf` and `takumi-paint` now print a warning for an option they do not have, and suggest one whose name is close. The option is still ignored.

```ts
await render(html, { heder: "Draft" });

// Before
// Nothing was printed, and the PDF had no header.

// After
// takumi: ignored the option `heder`, since `render` has no option of that name. Did you mean `header`?
```

## takumi-pdf@0.23.1

### Tagged PDFs with long tables are smaller

A tagged PDF now stores its structure tree and its object table more compactly, and marks neighboring decorations, such as the borders of a table's cells, as one artifact. The pages and tags are the same.

### `tabular-nums` works with the built-in font

Columns of numbers now line up without loading a font. The built-in Geist had lost its tabular digits when it was cut down to Latin, so `font-variant-numeric: tabular-nums` changed nothing.

### Phone photos are no longer drawn sideways

Takumi now applies the EXIF orientation of a JPEG, PNG or WebP image, as browsers do with the initial `image-orientation: from-image`. Before, it drew the pixels in the order the file stored them.

The natural size of a rotated image changes with it. A photo stored as 4032×3024 with a quarter-turn orientation now measures 3024×4032, so a box sized from the image lays out differently.

### A PDF render no longer fails on `blur()` or `drop-shadow()`

An element with `filter: blur()` or `drop-shadow()` used to fail the whole PDF render. PDF output now draws the element without that function and warns once for each such function. Color functions in the same `filter` still apply.

```diff
- A PDF cannot draw filter: blur(4px)
+ takumi: left out `blur(4px)` of the `filter` of <div>, since a PDF cannot draw it.
```

## takumi-pdf@0.23.0

### A list item's marker stays on the page the item starts on

A list item that continued on another page had its bullet or number beside the first line of its last page. In a long document it could show on the first page and again on the last. It now shows once, beside the first line of the item.

### PDF dates take what `toISOString()` writes, and keep a UTC offset

`metadata.creationDate` and an attachment's `modificationDate` now accept `new Date().toISOString()` and an offset such as `+08:00`. Both failed with `invalid creationDate`. The PDF keeps the offset you give, and drops the fraction of a second.

In Rust, `PdfDate` has a new field, `utc_offset_minutes`. Set it to `0` for UTC.

### Copy and search reordered scripts in logical order

Text that shaping reorders, such as Devanagari हिन्दी, now extracts in the order it was written, also in viewers that ignore `/ActualText`.

### Lossless and transparent WebP images render in a PDF

A WebP image that is lossless or has an alpha channel now renders. Before, most of them failed with `RuntimeError: unreachable`, while opaque lossy ones rendered.

### Keep the center of each conic gradient in a PDF

Two conic gradients with the same colors in the same box could share one center, the first one's. Each now turns about its own.

### A PDF names the weight of a variable font it embeds

The PDF now names the instance of a variable font that each text uses, and gives its stem width and slant. Before, every weight had the name of the font's default instance, so programs that read the weight from the name took all text for the same one.

```diff
  Noto Sans TC at 400 and 700
- NotoSansTC-Thin, NotoSansTC-Thin
+ NotoSansTC-Regular, NotoSansTC-Bold
```

### Smaller WebAssembly downloads for image, PDF, and paint rendering

The WebAssembly packages now use JavaScript's `String` methods and `Intl.Segmenter` for `text-transform`, `line-break: anywhere`, justification, and grapheme images. If your runtime uses older Unicode data than Takumi, case conversion and word or grapheme boundaries may differ for newer characters.

### The Rust crates need Rust 1.101

The minimum was 1.91. Run `rustup update stable` before you upgrade. If you cannot, stay on the Takumi version you use now. The npm packages and the prebuilt CLI binaries need no Rust.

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

### `prepare()` in `takumi-pdf` and `takumi-paint` takes `loadFallbacks`

TypeScript now accepts `loadFallbacks` in the options of `prepare()`. It already worked at runtime, so you can draw emoji as images without a color font.

```ts
import { defaultFallbacks, prepare, render } from "takumi-pdf";

const pdf = await render(await prepare("<p>Launch 🚀</p>", { loadFallbacks: defaultFallbacks() }));
```

### Tagged PDFs with long tables take less time

Text drawn with an empty alternative, such as `content: "•" / ""`, searched the whole document once per box. A table with 8000 such rows now takes less than half the time.

### Checkboxes, radio buttons, `<progress>`, and `<meter>` draw

These took up no space and drew nothing. They now draw as Chrome's light theme does, as vector shapes, from HTML and JSX. JSX `defaultChecked` checks the box.

- `checked`, `disabled`, and `accent-color` change a checkbox or radio button. `appearance: none` leaves your own CSS box.
- `<progress>` reads `value` and `max`, and draws an indeterminate bar at its start. `<meter>` also reads `min`, `low`, `high`, and `optimum`.
- `appearance`, `accent-color`, and the `appearance-none`, `appearance-auto`, and `accent-*` utilities are new.
- The content inside `<progress>` and `<meter>` is hidden, as in browsers that support them.
- A translucent stroke, such as a translucent `circle` list marker, keeps its alpha in PDF.

### Gradient borders made with `mask-composite` render

`mask-composite`, `-webkit-mask-composite`, `mask-clip`, and `mask-origin` now work, also inside the `mask` shorthand. Before, a gradient border drawn with two masks and `exclude` came out as a solid block.

### Draw generated content that has alternative text

`content` now accepts alternative text after a `/`. Before, the whole declaration was dropped, so an icon written this way was missing.

```css
.icon::before {
  content: "\f015" / "";
}
```

In a tagged PDF, the content is read as its alternative text, and an empty alternative makes it decorative. An image in `content` takes it as its alt text. SVG output does not carry it.

### A page-margin box squeezed to no width keeps its content

A page-margin box that its neighbor leaves no room, such as `@top-right` beside `@top-left { width: 100% }`, now draws its content overflowing the box, as Chromium prints it. Before, it disappeared.

### `overflow: auto`, `word-wrap`, and `position: sticky` work

- `overflow: auto` and `scroll` clip like `hidden`. No scrollbar is drawn. They were ignored, so the content spilled out of the box.
- `word-wrap` is read as `overflow-wrap`, the property it was renamed to.
- `position: sticky` keeps the box where it lays out and holds the absolute boxes inside it. `top` and the other offsets do nothing.
- `min-width` and `min-height` accept `min-content`, `max-content`, `fit-content`, and `stretch`, as `width` and `height` do.
- In a table that names a height, a percentage-height box with `overflow: auto` or `scroll` takes its `min-height` while the rows are sized.
- A wrapped inline span with `background-clip: text` no longer paints the glyphs of one line with the background of the next.

The Tailwind classes `overflow-auto`, `overflow-scroll`, and `sticky` work too.

A box with a fixed height and `overflow: auto` now cuts off what does not fit. Set `overflow: visible` to keep it.

### PDF/A and PDF/UA errors say which rule failed

A document that breaks a PDF/A or PDF/UA rule used to fail with `validation failed with 1 error`. The error now lists each broken rule with its standard and what to change.

## takumi-pdf@0.22.2

### Fractional sizes and times render instead of throwing

`width`, `height`, `timeMs`, `fps`, and a scene's `durationMs` now round a fractional number to the nearest integer, so a size computed as `width * devicePixelRatio` renders. A `quality` above 100 renders at 100. A value that cannot fit, such as a negative `width`, throws an error that names the option.

```ts
await render(node, { width: 333.5, height: 175.2, timeMs: 33.33 });
// Before: throws "invalid type: floating point `333.5`, expected u32"
// After: renders 334 by 175 pixels at 33 ms

await render(node, { width: -1, height: 8 });
// Before: throws "invalid value: integer `-1`, expected u32"
// After: throws "`width` must be a number from 0 to 4294967295, got -1"
```

## takumi-pdf@0.22.1

### An image that cannot be decoded no longer fails the render

When an image's bytes are not an image takumi can decode, such as an HTML error page a server sends with status 200, the render now leaves that image out and warns instead of rejecting. This holds whatever `images.throwOnError` says, as a browser draws a broken image and still renders the page.

```ts
// Before: rejects with "An error occurred while decoding the image data: the image format is not supported"
// After: renders without the image, and warns "Failed to decode the image https://example.com/a.png, so it is left out: …"
await render(<img src="https://example.com/a.png" />, { images: { fetch } });
```

## takumi-pdf@0.22.0

### PDF form bounds around strokes follow the raster stroker

A form's bounding box around a stroke in PDF output now comes from the same stroker raster uses.

- Where a stroke runs along a curve, the box can move by a few thousandths of a point.
- A dashed stroke's box now covers its whole undashed outline.

### `:root` matches `<html>` in a PDF

In a PDF, `:root` now matches the document's root element, such as `<html>`. It used to match the box takumi-pdf lays the page content out in, which sits above `<html>`. So:

- A `:root` rule beats an `html` rule by specificity, as it does in Chrome.
- `:root > body` and `html:root` match.
- Custom properties declared on `:root` resolve after a rule on `<html>` overrides what they refer to, so a theme such as `[data-theme="dark"]` takes effect.

No selector reaches that layout box anymore, so a `*` rule no longer adds its margin or padding around the page content.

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

### Node trees carrying large images use about the memory of HTML

Rendering a node tree that carries large `data:` URIs, such as one from `fromHtml` or JSX, no longer peaks several times above rendering the same HTML string.

### PDF reuses a bitmap's deflated streams across renders

A PDF that embeds the same decoded bitmap as an earlier render sharing its `Cache` now reuses the deflated color and alpha streams instead of splitting and deflating the image again. A document that repeats a photo renders about 85% faster from the second render on.

`Cache::encoded_image` keeps what a backend encodes from an image, keyed by the encoding's type, `ImageBuffer::content_hash`, and a variant for anything else the encoding depends on.

### Backgrounds continue across page breaks instead of restarting

A box that breaks across pages now paints its background image or gradient once down the whole box, so each page goes on where the page before stopped. Before, the background restarted at the top of every page and fitted only that page's part of the box.

Under `box-decoration-break: clone`, the background still starts again on each page, now sized to the whole box.

A `background-clip: text` background still restarts on each page.

### Nitro, Webpack, and Web Worker builds load takumi without extra setup

Nitro's `node-server` and `bun` presets now use the native backend instead of inlining the wasm as base64, and the browser and Vite entries of `takumi-pdf` and `takumi-paint` no longer use top-level `await`, so they load in classic Web Workers and pass Vite's `optimizeDeps`.

- `takumi-js` picks the native backend before `unwasm` on Node and Bun. WebContainer still falls back to wasm at runtime, and edge runtimes such as `edge-light` and `workerd` still pick wasm.
- The browser and Vite entries of `takumi-pdf` and `takumi-paint` start loading the wasm on import and wait for it on the first call that needs it.
- The Bun entries of `takumi-pdf`, `takumi-paint`, and `@takumi-rs/wasm` read the wasm synchronously.
- Webpack builds for the browser bundle `takumi-pdf`, `takumi-paint`, and `@takumi-rs/wasm` without a Vite-only `?url` import that Webpack cannot resolve.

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

### PDF document IDs are written in hex

A PDF's document ID and XMP instance ID are now the hash's 32 hex digits instead of base64, as Skia writes its PDF IDs.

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

### Render Hono JSX and `html` templates

`render`, `ImageResponse`, and takumi-pdf's `render` draw Hono JSX and Hono's `html` template as Hono's `c.html()` would send them.

- Context reaches its consumers, and `Suspense` and `ErrorBoundary` behave as they do in Hono.
- A JSX element whose tag is `image`, `text`, or `container`, such as an SVG `<image>`, is no longer taken for a node tree.
- The markup Hono renders is parsed as HTML in Rust, as an HTML string is, so implied end tags and comments between text parse as a browser parses them.

```tsx
/** @jsxImportSource hono/jsx */
import { Suspense } from "hono/jsx/streaming";
import { ImageResponse } from "takumi-js/response";

const Title = async () => <h1>{await getTitle()}</h1>;

new ImageResponse(
  <Suspense fallback={<h1>Loading</h1>}>
    <Title />
  </Suspense>,
);
// Before: draws the markup as text, one character per node
// After: draws the title
```

### Gradients with transparency draw as CSS does in PDFs

Gradients with transparent or translucent stops now draw in PDFs as they do in browsers:

- A gradient whose alpha changes interpolates premultiplied, as CSS does, so a fade toward `transparent` no longer darkens through black.
- A linear gradient whose stops are each opaque or transparent, with the alpha changing only at hard stops, such as the highlighter `linear-gradient(transparent 55%, yellow 55%)`, draws without a soft mask. Apple's PDF renderer can draw a soft mask wrong.

### `graphemeImages` draws a grapheme as an image of your own

The new `graphemeImages` option maps a grapheme to the image drawn in its place, whatever the fonts draw. It takes the same shape as satori's option of that name, so satori code carries over. The `src` can be a URL, a `data:` URI, or SVG markup.

```tsx
await render(<div>Ship it 🚀</div>, {
  graphemeImages: { "🚀": "https://example.com/rocket.svg" },
});
```

The image draws one em tall and keeps its aspect ratio, with 0.1em of space before it, 0.05em after it, and its bottom 0.1em below the baseline. Shadows and `background-clip: text` take its alpha. In PDF, an SVG image casts no blurred `text-shadow`.

In Rust, the option builders take `grapheme_images`, a `GraphemeImages` collected from `(grapheme, src)` pairs.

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

### Stop a box at the top of a page from painting a line on the page before

A box that starts a page no longer paints a thin line along the bottom of the page before it when the page area is not a whole number of pixels, such as an A4 page of 793.7 × 1122.52 px.

The page area now rounds up to whole pixels, as in Chromium:

- Content lays out on the rounded area, and PDF pages clip to it. The PDF page size does not change.
- Page images take the rounded size, so they can be a pixel larger.
- Viewport units take the rounded area too, so `vh` can be a pixel taller than in Chromium.

### A flex gap at a page break no longer opens the next page

In a PDF, when a page break falls between two flex items or two flex lines, the `gap` between them is left out, as in Chrome's print. The item after the break now starts at the top of the next page instead of one `gap` lower. This holds for a forced break such as `break-before: page` and for an item or line that moves to the next page because it does not fit.

## takumi-pdf@0.21.3

### `render()` returns bytes you can pass to `Response`

`render()` was typed to return `Uint8Array<ArrayBufferLike>`, which TypeScript 5.7 and later reject as a `BodyInit`, so `new Response(pdf)` failed to typecheck. It now returns `Uint8Array<ArrayBuffer>`, as `takumi-js` does.

```ts
const pdf = await render(html);

return new Response(pdf, { headers: { "content-type": "application/pdf" } });
```

### takumi-pdf and takumi-paint run under `nitro dev` and in Nuxt builds without config

Two setups no longer fail:

- `nitro dev` used to fail with `Cannot find module .../pkg/takumi_pdf_wasm_bg.js`.
- A Nuxt production server used to fail with `ERR_MODULE_NOT_FOUND` for `bundlers/node.mjs`.

Remove the workaround if you added one. Both still work if you keep them.

```diff
 // nitro.config.ts
 export default defineConfig({
-  noExternals: ["takumi-pdf"],
 });

 // nuxt.config.ts
 export default defineNuxtConfig({
-  nitro: {
-    externals: { traceInclude: ["node_modules/takumi-pdf/bundlers/node.mjs"] },
-  },
 });
```

## takumi-pdf@0.21.0

### Reuse downloaded bytes across renders, and load Google Fonts for known text

Renderers now keep the images, `@font-face` files, and font URLs they download in a 32 MiB store keyed by URL, so a later render skips the download. A render that passes its own `fetch` skips the store, since that `fetch` may send credentials.

```ts
import { googleFonts } from "takumi-js/helpers";

const fonts = googleFonts({ families: ["Noto Sans JP"], text: "東京の夜景" });
```

- `googleFonts` takes `text` to load one file holding just those characters.
- A font in a render's `fonts` list takes `cache: "none"`, which drops the font once the render settles. `googleFonts` sets it on every subset through `cacheMode: "none"`.
- Under the default `"auto"`, a `googleFonts` subset loaded for `text` drops once its render settles too, since another render rarely asks for the same characters. Range subsets and other fonts stay as before.
- `CacheMode` names the `"auto" | "none"` policy that images and fonts share. `ImageCacheMode` stays as a deprecated alias.

### Migration

`images.fetchCache` is deprecated, since renders keep their downloads without it.

```diff
- await renderer.render(node, { images: { fetchCache } });
+ await renderer.render(node);
```

### `unregisterFont` leaves the built-in Geist in place

`unregisterFont` now removes only the fonts you registered. Before, unregistering `Geist` also removed the built-in Geist, so text that no registered font covered drew nothing.

```ts
// @takumi-rs/core and @takumi-rs/wasm. Use `new Painter()` in takumi-paint and `new PdfRenderer()` in takumi-pdf.
const renderer = new Renderer();

// Before: true, and the built-in Geist is gone
// After: false, since no registered font is named Geist
renderer.unregisterFont({ name: "Geist" });
```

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

### An image whose header claims too many pixels fails to load instead of aborting a PDF

A PNG or WebP whose header claims an edge longer than 8192 pixels, the limit every decode already enforced, now fails to load like any other undecodable image. A PDF used to embed such a PNG as is and abort the whole process when it sized a buffer from that header.

### Damaged fonts and extreme transforms no longer crash a PDF render

`takumi-pdf` used to panic on a few inputs that a damaged font or an extreme style can produce. The PDF now renders in each case:

- A font whose italic angle is `NaN` embeds with an italic angle of `0` in its PDF font descriptor.
- A clip path whose transform overflows `f32` clips everything inside it.
- A glyph whose bounds come out `NaN` falls back to a unit box for its paint bounds.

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

### Download fonts listed as URLs with the render's fetch options

A URL string in a render's `fonts` list now downloads with the `fetch`, `allowUrl`, `timeout`, `maxBytes`, and `signal` the render's images use, so `allowUrl` refuses it too.

```tsx
await render(<div>Hello</div>, {
  width: 1200,
  height: 630,
  fonts: ["https://fonts.example.com/Brand.woff2"],
  images: { allowUrl: (url) => url.startsWith("https://cdn.example.com/") },
});
// Before: downloads the font
// After: rejects with "URL blocked by allowUrl policy: https://fonts.example.com/Brand.woff2"
```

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

### A style value Takumi cannot read is ignored instead of failing the render

A node's `style` object now drops a declaration whose value is invalid, such as a negative `height`, and renders the rest, as a browser does with a `style` attribute. Where a render used to reject, `console.warn` now prints the same message after `takumi: ignoring`, and in Rust the message is a `log` warning under the `takumi::style` target.

### Every renderer takes its cache size in one `cache` option

`Renderer`, `PdfRenderer`, and `Painter` take a `cache` option. Its `maxBytes`, 128 MiB by default, is one pool for everything a renderer reuses. Setting `images`, `glyphs`, or `fonts` to `"none"` keeps none of that kind. The options apply when the renderer is created.

```ts
const renderer = new Renderer({
  cache: {
    maxBytes: 256 * 1024 * 1024,
    glyphs: "none",
  },
});
```

### Migration

`cacheMaxBytes`, `fontCacheMaxBytes`, and `FontCacheOptions` are deprecated. In `@takumi-rs/core` and `@takumi-rs/wasm`, `setGlyphCacheMaxBytes` is deprecated, and only `0` still changes anything.

```diff
- setGlyphCacheMaxBytes(0);
- const renderer = new Renderer({ cacheMaxBytes: 64 * 1024 * 1024 });
+ const renderer = new Renderer({ cache: { maxBytes: 64 * 1024 * 1024, glyphs: "none" } });

  // types
- let options: FontCacheOptions;
+ let options: RendererOptions;
```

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

### `PdfError::Krilla` is now `PdfError::Writer`

The variant that carries a failure from writing the PDF file is renamed, since the PDF writer is now takumi's own module. Match on `PdfError::Writer` where you matched on `PdfError::Krilla`. Its message is unchanged.

### Renders warn about what they could not draw, and load fonts for missing characters

A render now warns when it goes without a character's glyph, a font family, an optional font, or an image under `images.throwOnError: false`. Each warning prints through `console.warn` as `takumi: <message>`, the same form as the warnings for unsupported CSS, every time a render raises it. To collect the warnings somewhere else, wrap `console.warn`.

```txt
takumi: No font draws "世界". Add a font that covers them to `fonts`, or return one from `loadFallbackFonts`.
```

- `prepare()` prints the warnings it finds, and a later render of the prepared source warns only about a font that fails when it loads again.
- A `render()` without `prepare()` checks glyphs and families only when it passes `loadFallbackFonts`.
- `loadFallbackFonts(characters)` runs once when characters have no font, and the fonts it returns load with the render.
- In Rust, `RenderNeeds` has `missing_characters` and `unresolved_families`, and is now `#[non_exhaustive]`.

### A floated flex or grid item breaks across pages as any other item

`float` does not apply to a flex or grid item, but in a PDF an item with `float: left` or `float: right` was still treated as a float when pages broke. Its `break-after` was dropped, and the container's background could stop short on the next page. Such an item now lays out and breaks as any other item, as in Chromium.

### A box moved to the next page by `break-before: page` keeps its text

A paged PDF, or the pages `takumi-raster`'s `render_pages` streams, could lose the text of a box with `break-before: page` that came right after a flex container spanning several pages. The page that holds the box now matches the same document rendered in one pass.

### PDFs draw damaged color fonts, unsorted fonts, and zero-length lines correctly

A COLR color font with a palette index past its palette, or a layer with no clip, no longer crashes the render, and its colors come from the font's first palette. A font whose table directory is out of order now embeds, a zero-length SVG line with `stroke-linecap: round` draws a dot, and an image's ICC profile embeds whenever the PDF version supports that profile version.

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

### takumi-pdf and takumi-paint read their WebAssembly in Vite dev SSR from a package inside the root

With `ssr.noExternal`, the Vite dev server serves the WebAssembly binary from the package's own `pkg/` folder, and the first server render failed with `Unable to locate Takumi WASM asset for SSR`. The loaders now look there too, as `@takumi-rs/wasm` already does.

### An `<img>` without a source stays whole across pages

In a PDF, a tall `<img>` with no `src` split across two pages as an empty box. It now moves to the next page whole when it does not fit, as Chromium prints it, and it lays out at the same size as before.

### A gradient with more than two color stops no longer leaks memory

Every PDF that drew a gradient with three or more stops, such as `conic-gradient(red, yellow, green, blue)`, kept part of that gradient's function in memory after the render finished. A long-running process that renders many such PDFs now holds steady.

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

### A font one render lists no longer changes another render

Each render now draws with the fonts its own `fonts` list names and the fonts `registerFont` registered. Before, a renderer kept using the fonts earlier renders had listed, so the same request could come out differently.

```ts
await renderer.render(html, { fonts: [brandRegular] });
await renderer.render(html, { fonts: [brandBold] });
await renderer.render(html, { fonts: [brandRegular] });
// Before: the third render draws Brand with the bold face the second one listed
// After: the third render matches the first
```

A family that only another render listed now falls back to the next family. List the font in this render, or register it with `registerFont`.

The options types of `@takumi-rs/core` and `@takumi-rs/wasm` no longer list `failedFontFiles`, a field only the renderer itself sets.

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

### Render without a font that fails to load when the font is optional

A font in a render's `fonts` list takes `optional: true`. When an optional font fails to download, `allowUrl` refuses it, or its bytes do not decode, the render goes on without it instead of rejecting.

```tsx
await render(<div style={{ fontFamily: "Brand, Inter" }}>Hello</div>, {
  width: 1200,
  height: 630,
  fonts: [
    fontFromUrl("https://example.com/Inter.woff2"),
    fontFromUrl("https://cdn.example.com/Brand.woff2", { optional: true }),
  ],
});
```

### A flex row whose item margin runs past the page moves to the next page whole

In a PDF, a flex row whose item margin ran past the end of the page stayed on that page and spilled onto the next. The row now reaches as far as that margin, as in Chromium, and moves to the next page whole when it fits there.

```html
<!-- The item fits on the page, and its margin ends past it -->
<div style="display: flex">
  <div style="height: 80px; margin-bottom: 30px">Item</div>
</div>
```

### The `raster-images` feature of takumi-pdf is folded into `images`

`images` now brings the PNG, JPEG, and WebP decoders itself. A build that enabled `raster-images` alone should enable `images` instead, since without it the PDF never drew the raster images those decoders read.

### A font with a non-finite CFF number no longer crashes a PDF render

A CFF font that holds `NaN` or an infinite real number, as a damaged font file can, made `takumi-pdf` panic while it subset the font. The PDF now renders, and the number is written as `0`. A font matrix that overflows once scaled to the CID font's units now fails the subset, instead of writing a matrix that hides every glyph.

## takumi-pdf@0.20.0

### The `page` property puts content on named pages

An element with `page: cover` starts a page that `@page cover` rules size and margin, and the content after it that names no page goes back to the unnamed pages, as in Chromium. `PageSizer::new` now takes the page name with the page index, and `PageSizes::name` returns the name each page laid out as.

### A `unicodeRange` subset without a glyph falls back to the next family again

A font in `fonts` whose `unicodeRange` claims a character it has no glyph for now hands that character on to the next family in the stack, as a browser does and as 0.18 did. Before, the render left the next family's subset unloaded. The PDF render then failed with "No registered font covers". That error now reads "No font the text can use draws", and suggests checking each font's `unicodeRange` and the `font-family` stack, because a registered font can have the glyph and still be out of reach.

### Content moved past the last page gets pages of its own

A box that a transform or `position: relative` moved past the end of the content now adds the pages it reaches, as Chromium prints it. Before, the document ended on the last page of the content, and the moved box was cut off. A shadow, and content its box clips, add no page, as in Chromium.

### A `using` block frees a renderer

`Renderer`, `PdfRenderer` and `Painter` implement `Symbol.dispose`, so `using renderer = new Renderer()` frees the renderer's WebAssembly memory when the block ends, as calling `free()` does.

### PDF renders decode a repeated `data:` URI image once

A PDF that repeats a `data:` URI image, such as a table with the same signature in every row, used to decode and parse the image each time layout looked at it, so long documents rendered slowly. `PdfOptions` and `MeasureOptions` in the `takumi-pdf` crate take a `resource_cache` as the raster renderer's options do, and a render without one keeps its own. `PdfRenderer` passes its cache, so its renders share decoded images.

### The `takumi-pdf` crate is on crates.io

Rust programs can depend on `takumi-pdf` to write PDFs with selectable text, as the `takumi-pdf` npm package does. Its `render`, `measure`, and `needs` take the node tree, fonts, and stylesheet types from `takumi-core`.

### Paged PDFs keep the text a transform or a clip moves

In a paged PDF, text in a rotated or scaled box went missing from every page after the first. A line that an `overflow: hidden` box or the page edge cut in half went missing too. Each now draws on the page that shows it, as Chromium prints it, and the PDF holds its text. A line a transform moves across a page edge draws its part on each page, as Chromium prints it. One page holds its text, and the other draws outlines, so the text is not repeated. A line a transform moves above the first page or below the last also draws, on that page.

### `prepare` downloads the fonts `@font-face` rules load

An `@font-face` rule in `css` or a `<style>` element now loads its font in `prepare`, `render`, and `ImageResponse`. A `src` that fails to download falls back to the next one.

### An `href` on a table row or row group renders

An `href` on a `tr`, `thead`, `tbody`, or `tfoot` used to fail the whole render with `invalid tag tree: annotation identifier ... doesn't appear in the tag tree`. The link now covers the row or group as it does on other elements, and its `Link` element sits in the last cell the link spans.

### Content after a line taller than a page starts below it

When a line held something taller than a page, such as a tall `inline-block`, the lines after it started at the top of the next page and drew over the part that ran on. They now start below it, as Chromium prints them.

### `@page` rules size and margin the pages of a PDF

A `@page` rule sets the page `size` and margins and wins over the `size`, `landscape`, and `margin` options, as CSS does in Chromium with `preferCSSPageSize`. `:first` styles the first page, and `:left` and `:right` style pages by the side they fall on, so under `direction: rtl` the first page is a left page. Each page lays out its content, bands, and repeated boxes at its own size. `em`, `rem`, and `var()` in a rule read the root element, as Chromium's page style inherits it. `@media`, `@layer`, and `!important` order the rules as they order any other. `StyleSheet::page_descriptors` returns the descriptors that win for a page in a `PageContext`, which `PageContext::from_root` and `PageContext::from_initial_containing_block` take from a tree's root element. Margin boxes such as `@top-center` are not read yet.

## takumi-pdf@0.19.0

### `PdfRenderer` and `Painter` prepare a document too

`PdfRenderer.prepare` and `Painter.prepare`, and the shared `prepare` each package exports, fetch the images a document draws and load the font subsets its text uses, a PDF's header, footer, and page bands included. `render`, `measure`, and `paint` take the prepared document, a PDF with only file options such as `metadata` and `pdfa`.

### `render` in `takumi-pdf` takes an abort `signal`

Pass `signal` to stop a render before it reads the document or draws it, as `@takumi-rs/core` renders take one.

### Render on Nitro's `bun` preset instead of failing

Nitro's `bun` preset used to answer every request with a 500 and `ENOENT ... _libs/@takumi-rs/[object WebAssembly.Module]`. The WASM packages now load their binary through unwasm there, as they do on other Nitro presets.

### A class list splits on ASCII whitespace only

Selectors used to split an element's `class` attribute on any Unicode whitespace, so `class="a b"` matched `.a` as an ancestor. It now splits on ASCII whitespace, as HTML does, and `a b` is one class. The same applies to the page counter classes in PDFs.

### Parse HTML strings in Rust in every renderer

`takumi-paint` and `takumi-pdf` take HTML strings as `@takumi-rs/core` and `@takumi-rs/wasm` do, and `takumi-pdf` takes them for header and footer bands too. A `renderAnimation` scene can be an HTML string, its `<style>` rules applying to the animation. With `emoji: "from-font"`, `takumi-js` hands HTML to the renderer instead of parsing it in JavaScript.

### Font subsets load as a browser loads them

When `fonts` holds `unicodeRange` subsets, as `googleFonts` returns, a render now loads only the subsets that font matching reaches for each character, through that text's own font stack, weight, and style. With `font-family: Inter, "Noto Sans JP"`, Latin text no longer loads Noto Sans JP's Latin subset, and a bold subset loads only when bold text uses it.

The text comes from the styled tree, so a subset needed only by a stylesheet's generated content, a list marker, `text-transform`, the `text` elements of an SVG image, or a `takumi-pdf` page counter now loads. `collectCodepoints`, `LIST_MARKER_CHARACTERS`, and `subsetFonts` are deprecated.

### `takumi-pdf` and `takumi-paint` drop their deprecated options

`takumi-pdf` no longer takes `stylesheets`. Pass CSS through `css`, which takes one string or a list. The `subsetOf` and `subsetRank` font fields are gone from both packages. Register each subset under its family `name` with its `unicodeRange`.

## takumi-pdf@0.18.4

### Correct filter and backdrop clipping

Ancestor overflow clips and an element's `clip-path` and `mask-image` now apply after filtering, preserving source pixels for blur and drop shadows. Rounded mask images follow the border box, and raster backdrop filters respect opacity, ancestor clips, and nested effect isolation. In `takumi-core`, the paint property tree exposes separate effect stages and filter clip boundaries through `EffectNode::kind` and `ClipNode::kind`, and `PropertySink::pop_clip` receives the clip being removed.

### Faster renderer initialization

Renderers now load the bundled variable Geist font without decompressing WOFF2 or copying its bytes. Custom WOFF2 fonts remain supported.

## takumi-pdf@0.18.2

### Draw SVG images at the size they take up

An SVG in an `<img>`, a background, or an inline `<svg>` now lays out at the size it is drawn at, as in Chrome, instead of drawing at its own size and stretching. A `viewBox` keeps its `preserveAspectRatio` in a box of another shape, viewport units and percentages measure that box, and `object-fit: cover` crops the SVG instead of squeezing it. An SVG without a `viewBox` still stretches, as in Chrome.

### Lean a synthesized italic right and keep it where its advance puts it

A run slanted for a face with no italic of its own leaned left, and was drawn about a quarter of an em to the right, into the next word in LTR text and into the previous word in RTL text. It now leans right about its own baseline, as in PNG output.

### Lay out tables with Chromium's table algorithm

Tables now follow Chromium's table layout instead of a grid approximation, so column widths, row heights, and collapsed borders match Chromium. `<col>` and `<colgroup>` size their columns and paint their backgrounds, and `visibility: collapse`, `empty-cells: hide`, and `display: inline-table` work. A `rowspan` now stops at the end of its row group.

### Free the layout data of a page once it is drawn

`render_pages` and `render` free the layout data a page held, such as its text lines and cached layouts, once the page is drawn and no later page paints from it. The source tree and the tree of boxes stay in memory for the whole render, so peak memory still grows with the size of the document. A document that lays out to its end before the first page is drawn frees nothing early. A page that would paint from a released page fails with `Error::PageReleased` instead.

### Isolate an SVG group with `isolation: isolate`

A `<g style="isolation: isolate">` inside an SVG image or inline `<svg>` now composites its content as one group, as in Chrome, so a descendant's `mix-blend-mode` blends only with what the group paints instead of with the page behind it.

### Repeat a fixed box from the page it starts on

In paged output, a `position: fixed` box now repeats on the page that holds its static position and on every page after it, no longer on the pages before.

### Stream PDF documents with page counters, page-number bands or internal links

`render` now draws a page at a time for documents whose header, footer or content shows `pageNumber`, `totalPages` or `targetPageNumber`, or links to an element with `href="#id"`. Passes that only lay the pages out count them and find the targets first, so the output is unchanged and peak memory drops, at the cost of laying the content out once more. A counter that is still moving after three passes lays the document out to its end before the first page is drawn.

### Paint outside list markers as boxes of the page

An outside list marker now paints and stacks as Chrome paints it. In a tagged PDF, the text of a list item stays in one marked-content region instead of being split around its marker.

### Break boxes inside a positioned inline box across pages

In paged output, an absolutely positioned box whose containing block is a `position: relative` inline box now moves to the next page when it starts past the page end, and breaks across pages when it is taller than the space left.

### Parse every `break-before`, `break-after`, and `break-inside` keyword

`break-before` and `break-after` now accept `avoid`, `avoid-page`, `avoid-column`, `column`, `recto`, and `verso`, and keep `left` and `right` as their own values. `break-inside` accepts `avoid-page` and `avoid-column`. In a PDF, `recto` and `verso` force a page break, and `break-inside: avoid-page` keeps a box on one page as `avoid` does. A PDF does not yet avoid a break between boxes for `break-before` or `break-after`.

### Break positioned boxes across the pages of flex, grid and table containers

In paged output, an absolutely positioned box in a flex, grid or table container now breaks across pages with its container, and one placed in a grid area that starts on a later page lands on that page.

### Draw an SVG's bitmaps and filtered groups in a PDF without rasterizing

takumi-pdf embeds the PNG, JPEG, and WebP images inside an SVG as PDF images, and draws an SVG group without its filter. A CSS color `filter` on an SVG `<img>` or `background-image` recolors the SVG instead of rasterizing it, and takumi-svg writes an SVG's bitmaps as `<image>` elements. `SvgOp::Image` and `SvgOp::PushFilter` replace `SvgOp::Raster`, `SvgSource::vector_ops` no longer takes a raster scale, and resvg's renderer moves behind the `svg-raster` feature, on by default.

### Compose PDF pages while later pages still lay out

`render` draws a page as soon as no page still to lay out can paint onto it, so a long document holds one page's scene at a time. Layout errors, including `TooManyPages`, can now arrive after earlier pages were composed, so an error from drawing a page can come before one from laying out a later page.

## takumi-pdf@0.18.0

### Shape with HarfBuzz 14.5.1

Shaping moves to harfrust 0.14, which matches HarfBuzz 14.5.1: Bengali ra-phala such as গ্র joins again, marks attach correctly after a ligated multiple substitution, and Hangul runs apply `calt` to the characters around them. A PDF now draws a glyph from a font's SVG table only when that glyph has SVG data.

### Bound render fonts with `fontCacheMaxBytes`

Past this cap in decoded font bytes, a renderer releases the least recently used fonts that renders' `fonts` lists loaded, and a later render loads them again. Fonts from `registerFont` stay, and a running render keeps the fonts it started with. The wasm `Renderer` now passes its options, such as `cacheMaxBytes`, to the native renderer.

### Release fonts a renderer no longer needs

`unregisterFont({ name })` removes a family with all its `unicodeRange` subsets, and `clearFonts()` goes back to the bundled fallback font. A later render that lists a released font registers it again. In Rust, use `Fonts::unregister_family`.

## takumi-pdf@0.17.3

### Copy text correctly from PDF in viewers that ignore `/ActualText`

When several glyphs draw one cluster, such as `S` and an acute for `Ś`, or a Devanagari consonant and its matra, each glyph now maps to its own characters in the font's ToUnicode table. Before, each mapped to the whole cluster, so pdf.js (Firefox), pypdf, and pdfminer read `Świnoujście` as `ŚŚwinoujśŚcie`, `मोटा` as `मोमोटाटा`, and a plain `S` elsewhere in the document as `Ś`.

### Keep words whole when a letter is drawn as a base and a mark

PDF text extraction no longer splits a word after a letter the font draws as a base glyph and a combining mark, such as `Ś` from a font that has only `S` and U+0301. Before, `pdftotext` read `Świnoujście` as `Ś winoujś cie`.

## takumi-pdf@0.17.0

### Register font subsets with `unicodeRange`

A font now takes `unicodeRange`, the codepoint ranges its `@font-face` declares. It serves only those codepoints, as in Chrome, so each subset of a family registers under the same `name`:

```ts
const fonts = [
  { name: "Inter", data: latin, unicodeRange: [[0x0000, 0x00ff]] },
  { name: "Inter", data: cyrillic, unicodeRange: [[0x0400, 0x045f]] },
];
```

`googleFonts` returns its subsets this way. `subsetOf` and `subsetRank` are deprecated: `subsetOf` now only sets the family name, and `subsetRank` does nothing. In Rust, use `FontResource::unicode_range`.

### Stop leaking a direction mark into PDF text

Paragraphs set their direction directly instead of starting with an invisible U+200E or U+200F mark, so text extracted from a PDF no longer contains it. A right-to-left paragraph that starts with an inline box before any text still gets the mark.

### Support `font-optical-sizing`

Variable fonts with an `opsz` axis now set it to the font size, as Chrome does, so fonts like Inter draw their display cut at large sizes. `font-optical-sizing: none` or an `opsz` value in `font-variation-settings` turns this off.

### Embed fonts at their `font-variation-settings` in PDF

PDF output and the paint tree now instance a variable font at the axes `font-variation-settings` sets. Before, they used the default instance, so glyphs drew at the wrong weight or width while the layout used the right one.

## takumi-pdf@0.16.1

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

### Read each glyph's ink box once

A glyph's ink box is worked out when the glyph is resolved, not on every use. Large documents lay out about 7% faster.

`ResolvedOutlineGlyph::Plain` and `ResolvedOutlineGlyph::Color` gain an `ink` field, which `outline_ink` computes from their paths.

## takumi-pdf@0.16.0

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

### Draw outlines as Chrome does

- An inline element's outline draws `double`, `groove`, `ridge`, `inset` and `outset`.
- An inline outline wraps the element's border box on each line, nested elements included. `plain <b>bold</b> text` now gets one.
- A wrapped inline outline follows Chrome's shape, rounds by `border-radius`, and shades 3D styles per edge.
- A one-line inline outline paints like a box outline.
- Inline outlines are no longer 1px narrower than Chrome's.
- Dashed and dotted outlines start each edge on a dash, and translucent ones no longer darken at the corners.
- A box without `border-radius` keeps square outline corners.
- PDF draws an inline outline as one contour across lines, at the element's opacity.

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

### Show `background-clip: text` through the text Chrome shows it through

- The background shows through the text of child blocks, inline-blocks, floats and positioned children, not just the box's own text.
- Nested `background-clip: text` spans each show their background, outer span first.
- The background shows through underlines, overlines and line-throughs too.
- It shows through text at `opacity: 0` or `scale(0)`, and skips the floats and positioned boxes Chrome skips.
- `text-shadow` paints on top of the clipped background, and a child's own background covers it.
- A clipped background renders about 30% faster and peaks 35% lower in memory.

### Register WOFF2 fonts faster

Registering a WOFF2 font takes about 25% less time, so a cold start with a large CJK font is ready sooner.

### Fit text with `text-fit` as Chrome does

- Fixed `letter-spacing`, `word-spacing` and `line-height` keep their size when a line scales.
- Text strokes, shadows and decorations scale with the line.
- A line within 2px of its box stays unscaled, and so does one that spacing already fills.
- `grow` limits under 100% and `shrink` limits over 100% stop scaling.
- Indented, centered, right-aligned and right-to-left lines land where Chrome puts them, on the same baseline.
- Span offsets and backgrounds no longer scale twice.
- With `text-overflow: ellipsis`, a line that fits once scaled gets no ellipsis.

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

### Mix absolute units in `calc()`

`calc()` now adds `cm`, `mm`, `in`, `pt`, `pc` and `q` together, so mixing them no longer fails to parse.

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

### Break pages as Chrome prints them

- A page break falls between line boxes. A paragraph taller than a page no longer leaves the first page blank, and short paragraphs can split too.
- A line or image taller than a page moves to the next page, then continues over the pages after it.
- A box's top and bottom border and padding stay with its first and last line.
- A table row whose cell padding does not fit moves to the next page whole.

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

### Write smaller PDFs

- Each page writes only the clips and groups it shows. Documents with `overflow: hidden` or `opacity` come out smaller, and long ones render faster.
- A tagged PDF with more than 65,535 structure elements compresses its structure tree. An 11,000-row table is 3.5 times smaller.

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

### Fix PDF rendering bugs

- Gradients in repeated backgrounds no longer draw 4/3 too large or off-center.
- Text under `opacity`, a blend mode or a mask keeps the right edge of its last glyph.
- A tagged PDF no longer panics on an inline `<img>` with a background, border or shadow.
- A text shadow past a page break stays with its line instead of vanishing.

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

## takumi-pdf@0.15.0

### Trim an image to its content edge curve

A `border-radius` on an image was ignored unless the box also clipped its overflow, so a rounded picture came out square.

### Fill a page exactly with a box as tall as the content window

A box sized to the page snapped to a whole pixel past the fractional window and opened an empty page after it.

### Write the CIDFont default width as an integer

The PDF spec types `/DW` as an integer. Poppler ignores a real one and falls back to the spec default of 1000, so every glyph the entry covered advanced far too far in poppler-based viewers.

### Text wraps at the width layout measured

A box with a fractional width wrapped its text against the pixel-snapped content box at paint, so a nearly full line pushed its last word onto a line the layout never reserved and it overlapped the block below.

### Override the header and footer on some pages

`pages` takes `{ first, last, odd, even }`, each overriding `header` or `footer` for the pages it covers. A band is a node tree, or `false` to draw none.

### Accept object stylesheet rules in PDF bindings

Match the PDF binding's `css` type to the object rules already accepted at runtime.

### Render uncovered characters with `uncoveredText`

A single character no registered font covers used to fail the whole render, which leaves a server rendering text someone else wrote with no way through. `uncoveredText: "placeholder"` draws the font's glyph 0 instead, and `"blank"` draws nothing. Both keep the character's width, so the line does not reflow. The default stays `"error"`.

Every PDF/A level and both PDF/UA levels forbid glyph 0, so `"placeholder"` is now rejected there by name instead of failing as a generic write error.

### Forced page breaks no longer open empty pages

A `break-before: page` or `break-after: page` with only spacing beside it on its page is dropped, and trailing spacing past the last content box no longer opens a page.

### Resolve viewport units against the page area in paged output

`100vh` in paged content was `0` because the content column lays out at unbounded height; it now equals the page area height, as in print media.

## takumi-pdf@0.14.1

### Resolve a browser-only entry in client builds

Bundlers that resolve the `browser` condition (Vite client, webpack web) now
get `bundlers/browser.mjs`, which only fetches the `.wasm` asset by `import.meta.url`. Client builds
with `noExternal` stop failing with `Cannot bundle Node.js built-in "node:fs/promises"`.
The Vite server entry reads the asset through `process.getBuiltinModule`, so
no bundler sees a Node import. These packages, plus `takumi-js` and `@takumi-rs/image-response` on top of them, now require Node 20.19 or newer.

## takumi-pdf@0.14.0

### Apply `@media print` rules to PDF output

PDF renders now match the `print` media type, and image renders match
`screen`. `Viewport::media_target` picks which one a render resolves against.

### Paint inline span backgrounds

A `display: inline` span fills its `background-color` under the text, one
rounded fragment per line. Horizontal padding reserves space on the line and
the fragment grows by it, so badge and pill markup renders instead of
silently dropping the background.

### Select output pages with pageRanges

`pageRanges` keeps only the listed pages, like a print dialog. Each entry is
a 1-based page number or an inclusive `{ from, to }` span. Layout and page
counters still run over the whole document, so a kept page shows the numbers
it would in full output.

## takumi-pdf@0.13.0

### Tag tables with PDF structure elements

Tagged output maps `<table>` markup to `Table`, `THead`, `TBody`, `TFoot`,
`TR`, `TH` and `TD` structure elements, with `Caption` for `<caption>`,
`Scope` on header cells, and `RowSpan`/`ColSpan` on spanning cells. A table
that spans pages stays one `Table` element. Screen readers navigate the
table by row and column.

## takumi-pdf@0.12.0

### Resolve `tw` utilities through CSS variables

Utilities now read the CSS variables Tailwind compiles them to, falling back to the built-in value. Define tokens in `:root`. `--color-brand-500` makes `bg-brand-500` work, and spacing, fonts, shadows, animations and breakpoints follow the same rule.

Gradients now match Tailwind on two counts. Stops alone no longer paint without `bg-linear-*`, `bg-radial` or `bg-conic`, and a missing `to` stop fades to `transparent`.

### Let stylesheet rules win over `tw` utilities

Utilities now sit in the last cascade layer, below unlayered CSS and above rules in a named `@layer`. Important reverses that order. An important utility beats unlayered important CSS but loses to one in a named layer. Inline important declarations stay on top. A template that relied on `tw` beating a matching rule needs a fix. Move that rule into a layer, or mark the utility `!`.

### Parse `@theme` blocks as `:root` rules

A Tailwind v4 source stylesheet now works in `css` without compiling it first. `@theme` declarations land on `:root`, and `@keyframes` inside the block register. Modifiers like `reference` read the same way. The `prefix()` modifier is not supported.

### Name takumi in the PDF's `/Producer`

Every rendered PDF now carries `takumi-pdf` and its version in the info
dictionary's `/Producer` and in XMP's `pdf:Producer`, which identifies the
renderer that wrote the file. Documents that set no metadata get it too.

### Compose filters and transforms through custom properties

Filter, translate, scale and grid-line utilities now compose through `--tw-*` variables like Tailwind's compiled CSS. Stacked filters follow Tailwind's fixed chain order instead of class order.

### Embed opaque PNG images without decoding them

A PNG with no alpha channel now goes into the PDF as its own compressed stream
instead of being decoded and recompressed. Paletted sources keep their palette
as an `/Indexed` colour space rather than widening every pixel to RGB.

### Write a `css` entry as an object

A `css` entry can be a rule, `{ selector, style, rules }`, or an animation, `{ keyframes, steps }`. Takumi checks the selector and every value before the entry reaches the parser, so a token that comes from application data cannot escape the rule it was written for. The `keyframes` option is deprecated and goes away in v3.

### Turn on Preflight through `@import "tailwindcss"`

The import line at the top of a Tailwind v4 stylesheet now works. Preflight replaces the UA preset. Margins and padding go, lists lose their markers, and `h1` through `h6` drop their font sizing. It also brings the universal border reset, link and table resets, block-level images, and `hidden` on any element. Author rules outrank Preflight, apart from `hidden`, which it marks important. Other `@import` targets stay unsupported.

### Write a group of `css` entries as an object

A `css` entry can be `{ media, rules }`, `{ supports, rules }`, or `{ layer, rules }`. A layer without `rules` declares its order alone. Takumi reads each prelude with the grammar its rule takes, so it cannot close the rule and open another.

### Expand `@apply` inside stylesheet rules

`.card { @apply mt-4 bg-brand-500; }` now expands through the `tw` parser where it is written, `!` suffix included. Variants like `md:` are rejected. A static render has nothing for them to gate on.

### Rename the `stylesheets` render option to `css`

`css` takes inline CSS as one string or a list. The old `stylesheets` name still works everywhere and warns once on `takumi-js` and `takumi-pdf`.

### Render `<text>` elements in SVG image sources

SVG images with `<text>`, `<tspan>` and `textPath` now draw their text using
the registered fonts instead of dropping it. Glyphs render from font outlines;
color emoji glyphs inside SVG text are not supported.

## takumi-pdf@0.11.1

### Type `tw` from the primitives entry

Move the `tw` JSX attribute augmentation into `takumi-pdf/primitives`, so importing only the primitives types it too.

## takumi-pdf@0.11.0

### Measure a band with the page count the cut produced

A header or footer band was measured once with three-digit stand-in counters, so a counter wider than three digits could wrap and get clipped, and a narrow band reserved margin it never used. The band now re-measures with the real page count until its height settles, up to three passes, the same way content counters already converge.

### Type the bundler entries' default export

`export *` does not forward a default export, so the wasm init default was untyped on every bundler entry.

### Add page counter primitives

`PageNumber`, `TotalPages`, and `TargetPageNumber` components wrap the counter class hooks, with a typed `format` prop for the supported `@counter-style` names.

### Repeat a table's header rows on every page

A `<thead>` paints again at the top of each page its table continues onto, per css-tables-3 repeated headers; a header taller than a quarter of the page does not repeat.

### Update the font stack

parley 0.11.1, skrifa 0.44, and write-fonts 0.50, with the hinting-gate fork rebased so a single fontations version serves layout and subsetting.

### Render HTML and CSS list markers in PDF

Paint generated list markers in PDF output, including nested, paginated, and tagged (`Lbl`) lists. Font subsetting counts the characters the predefined marker styles generate in every backend.

### Count the pages a repeated box prints on

A page counter filled only inside a `header` or `footer` band. A footer written into the document itself, as a `fixed` box, printed empty hooks, so the numbers had to come from a render option standing beside the document. A repeated box now lays out again for every page it draws on, with that page's numbers, so a component can carry its own footer.

### Match Blink's spacing between a bullet marker and its item

An outside bullet keeps Blink's fixed 7px gap on top of its suffix space, an inside bullet separates with `1em`, and the `square` style draws `▪`, approximating Blink's painted size.

### Drop `reversed`, gradient marker images, and `menu`/`dir` list counting

An `<ol reversed>` now counts up, a gradient `list-style-image` falls back to the counter style, and only `ul`/`ol` scope a list's count.

### Fill a page counter in the content

A `pageNumber` or `totalPages` hook outside a band stayed empty, and nothing said why. It now takes the page its box lands on, and a hook laid out inline takes the page of the box that holds it. Numbering the content lays the document out a second time, since the page a hook sits on is only known once the content is cut into pages. A document without such a hook pays nothing.

## takumi-pdf@0.10.0

### Start a page at the margin Chromium prints at

The default margin was 48px, a number with no source behind it. It is now the 1cm Chromium uses for `kDefaultMargins`, and an axis shorter than an inch keeps no margin at all, the way Chromium drops it rather than leave the page with nothing to print on. Pass `margin` to keep the old geometry.

### Close the gap between two boxes on a fractional parent

A box's position snapped to the pixel grid against its parent while its size snapped against the page. A parent sitting on a fraction, such as a container padded in points, pushed the two apart and left a hairline of background between boxes that should meet.

### Cut once at a forced break

The anonymous box a text child lays out in copied `break-before` and `break-after` from its parent. A padded box carrying `break-after: page` cut twice, once at its content edge and once at its border edge, and the padding between them landed on a blank page of its own.

## takumi-pdf@0.9.1

### Default an omitted margin side to `auto`

A side left out of the `margin` object used to sit flush with the paper edge, which put a band on that side straight over the content. It now defaults to `"auto"`, the same as every other side. Pass `0` to get the old behaviour.

## takumi-pdf@0.9.0

### Take every page-size keyword CSS defines

`size` knew `"a4"` and `"letter"`, so a receipt on A5 or a US legal contract meant working out the millimetres. It now takes all ten page-size keywords CSS Paged Media defines, ISO and JIS sheets alongside the US ones.

### Load the wasm binary in a browser bundle

Vite, webpack and Turbopack set the same export conditions for a browser build. All three resolved the Vite entry, whose `?url` import only works in Vite. Each package now exports `wasm-url`, which resolves the binary through `new URL(specifier, import.meta.url)`, the call Vite, webpack and Turbopack rewrite to the asset they emit. Pair it with `takumi-pdf/no-init`, or with the new `takumi-js/wasm/no-init`, which keeps the auto-init entry out of the bundle.

### Pick the Node entry when webpack targets Node

A webpack build for Node resolved the Vite entry, because both environments set the `module` condition and it is listed first. The build then failed on that entry's `?url` import, which only Vite reads. A `webpack` condition now routes webpack's Node target to the Node entry, and every other bundler keeps the entry it already resolved.

### Say what a failed render needs

A failed render threw the error's Rust shape, such as `MissingGlyphs("क (U+0915)")` or `DecodeError(Unsupported(UnsupportedError { format: Unknown }))`. Every error now reads as a sentence that names the fix, and the ones wrapping another error carry its message instead of its debug form.

### Size the page margin to its band

A band draws inside the page margin, and a margin shorter than the band left content running underneath it. `margin` now takes `"auto"` on any side and starts there, growing to the space that side's band needs and never dropping below the 48 it began at.

### Render from a Next.js route without configuring the bundler

Turbopack bundles a server route's imports, and it resolved `takumi-pdf` to the Vite entry, whose `?url` import only Vite reads. The build failed unless the package was listed in `serverExternalPackages`. `takumi-pdf/next` hands Turbopack the binary in the form it emits, on the Node runtime and the Edge runtime alike.

## takumi-pdf@0.8.1

### Ship without skrifa's hinting interpreter

Every draw is unhinted, but skrifa's TrueType hinting interpreter and autohinter survived dead-code elimination through runtime branches. A patched skrifa gates them behind a `hinting` feature, cutting ~240KB from the wasm binaries with identical rendering.

## takumi-pdf@0.8.0

### Repeat fixed boxes on every page

Fixed boxes outside transformed or filtered ancestors now lay out against the page area and paint on every page. Watermarks no longer stop at the first page.

### Reject a page that would print wrong

An image whose bytes will not decode used to leave a hole, and `filter: blur()` or `drop-shadow()` used to be dropped without a word. Both now stop the render and name what went wrong, the way an uncovered character already did.

### Set the paper color

`backgroundColor` takes a CSS color and paints it under everything on every page, margins included. A watermark with a negative `z-index` sits above it, so the paper no longer has to come from a box in the tree.

### Pick the WASM entry from the bundler's export condition

Bundling `takumi-pdf` broke initialization, because every environment resolved to the Node entry and that entry locates the binary from `import.meta.url`. Vite, Next, workerd and Bun now each get an entry that finds the binary where that bundler puts it.

### Embed JPEG and WebP images

`images` took bytes in any raster format, but only PNG reached the page: a JPEG or a WebP failed the whole render. Both embed now, and a JPEG keeps its own compression instead of being decoded and re-encoded.

## takumi-pdf@0.7.0

### Honor `widows` and `orphans` at page breaks

A cut through a paragraph keeps at least `orphans` lines at the bottom of the page and `widows` lines at the top of the next. Both are inherited CSS properties and default to 2, the Chromium print default. Set both to 1 to disable the limits. Minimums the page cannot fit are dropped for that page.

## takumi-pdf@0.6.0

### Tag the structure inside an inline-block

An inline-block lays out in a subtree of its own, and that subtree drew without tagging anything. A heading or a list nested inside one never became a structure element, and its text was folded into the paragraph around the box. The subtree now tags its nodes where the document tree expects them.

### Print the page a link points at

A node classed `targetPageNumber` now renders the page number of the element the nearest enclosing `href` points at, which is what a table of contents needs. Counter styles apply the same way they do on `pageNumber`, and a fragment naming no element renders nothing.

Page numbers only exist once the document is paginated, so a document using the hook is paginated again with the numbers in place, up to three times, until they stop moving.

### Fill text clipped to its background with an image

`background-clip: text` could paint a colour or a gradient through the glyphs, but not an image. The layer was dropped, and since the idiom pairs the clip with a transparent colour, the text came out invisible. An image layer now draws into a pattern the glyphs are filled with.

### Reject a character no registered font covers

A character outside every registered font shaped to `.notdef`. It painted nothing and left nothing in the text layer, so the page looked finished with the character quietly gone. Rendering now fails with `MissingGlyphs`, naming each character and its codepoint.

### Map a cluster's glyphs to its source text once

In Devanagari and other scripts that attach marks to a base letter, the base and its mark form separate clusters over the same source text. Every glyph claimed that whole range, so `मोटा` came out of the PDF text layer as `ममोटटा`. Overlapping glyphs now share one range and one `/ActualText`, and every glyph gets a codepoint mapping so a viewer without `/ActualText` support does not read a raw glyph index.

### Key text layout on the stroke width

Two passages of the same words in the same font shared one shaped layout, so a `-webkit-text-stroke` width set on the second was drawn at the first one's width.

### Widen a clipped background by the text stroke

A transparent `-webkit-text-stroke` reveals a ring of the background painted through the glyphs. In PDF that ring was missing: the background pass widened the coverage by the faux bold alone, so the output disagreed with the image and SVG backends.

### Let a stroke be as transparent as what it outlines

Faux bold outlines a glyph in the colour it fills, and `-webkit-text-stroke` outlines it in its own. Both took the colour without its alpha, so translucent text came out ringed in solid colour. Text under `background-clip: text` is transparent by design, which made this a black outline around every gradient-filled glyph.

### Keep a clipped background out of the text layer

`background-clip: text` drew the run twice, once to fill the background through the glyphs and once for the text itself. Both landed in the text layer, so extraction, search and copy returned the text doubled. The background pass now paints the glyph outlines, which cover the same pixels without adding a second run of text.

### Keep clipped-away content off every page

Content an `overflow` clip cut away still reached the file when it sat far enough down the page to land on a later one. A clip keeps it off the page, but not out of the text layer, so a redacted or collapsed section came back out of any tool that reads text: search, copy, an accessibility reader.

### Declare a passage written in another language

A `lang` attribute reached shaping and line breaking but never the output, so a document carrying Arabic or Hindi inside an English page declared only the document language. A screen reader read every passage in the document voice. Content whose language differs from the document's is now marked with that language.

### Stroke the span that asked for it

`-webkit-text-stroke` was read off the element holding the text, so a `span` setting it for itself came out unstroked, and a nested one turning it off still got the parent's outline. The stroke now travels with the text run, in every backend.

### Stop counting pages at twenty thousand

Content tall enough to cut into millions of pages walked the whole document once per page, with nothing to stop it. A render taking untrusted markup could be handed a document whose only purpose was to spend the renderer's memory. Rendering now fails with `TooManyPages` rather than trying.

### Give a link target something to point at under PDF/UA-2

A link to `#some-id` names a structure element, and PDF/UA-2 requires every link inside a document to do so. Markup with nothing to say for itself, a plain `div` holding an id, left no element behind, so the link named one that was never written and the file failed validation while the render reported success.

### Count pages in more scripts

Page counters knew seven `@counter-style` names. They now know the digits of eighteen more scripts, from Devanagari and Thai to Tamil and Tibetan, and count through five alphabets including Latin letters, Greek, hiragana and katakana.

A face registered through `fonts` is kept only when its range covers something the page asks for, and a counter's characters appear nowhere in the document. A counter in a style other than decimal now keeps every registered face, so the one it needs survives.

## takumi-pdf@0.5.0

### Validate against PDF/UA-2

`tagged: "ua2"` writes PDF/UA-2, which pairs with PDF/A-4 and needs a document language.

### Draw inline images and containers

An `<img>` inside a paragraph now draws, and carries its `alt` into the structure tree.

### Follow a rounded axis with the `auto` one

`background-size` with one `auto` axis kept the size it was first given when `background-repeat: round` rescaled the other. The tile stopped matching the image's shape. It now follows, as it already did in the raster and SVG backends.

### Route shared codepoints to the subset that declares them

A Google Fonts subset encodes more than the `unicode-range` it was cut for, and the Cyrillic and Greek ones also carry the ASCII space and the Latin capitals. Selection took the first subset whose glyphs covered a character, in family-name order, so those codepoints left the Latin subset and every word split into separate runs. Subsets now rank by the range they declare, lowest first.

### Place replaced content from one place

`object-fit` and `object-position` place replaced content from one place. An `object-position` past 100% now clips to the content box.

### Ask a background layer once whether it paints

`BackgroundImage::paints` replaces the three spellings each backend had for the same question.

PDF used to treat a `url()` layer as unpaintable when built without the `images` feature, which skipped the whole background-image pass rather than that one layer.

### Skip the ink an underline runs through, in every backend

`text-decoration-skip-ink` breaks an underline where the glyph outlines cross it, in every backend. A gap inside a letter stays a gap.

### Report the measured tree's own width

`measure` handed back the width it laid the tree out against, so a box with `width: 100px` measured 793 on an A4 page. It now reports the size the tree itself took.

### Paint text decorations from one place

`paint_run_decorations` paints a run's underline, overline and line-through for every backend.

### Tag `<figure>` as a Figure

A `<figure>` becomes a `Figure` carrying its image's `alt`. The `<figcaption>` inside becomes a `Caption` child of it. Captions used to reach the document root, which no standard allows.

### Resolve inline boxes once, for every backend

`resolve_inline_box` places an inline box's replaced content or nested subtree, shared by the SVG and PDF backends.

### Shade a 3D border in every backend

`inset`, `outset`, `groove` and `ridge` borders now shade their sides in the SVG and PDF backends, as the raster backend already did.

### Correct the PDF 2.0 structure namespace

A tagged PDF/A-4 document now names its structure namespace `http://iso.org/pdf2/ssn`, the identifier ISO 32000-2 defines. The old one matched no known namespace, so PDF/UA-2 validators rejected every structure element in the file.

### Paint the outline above the content

An `outline` painted under the box's own text and images, so a negative `outline-offset` disappeared behind them. CSS 2.1 Appendix E paints the outline last, and every backend now does.

### Draw dashed, dotted and double borders in PDF

`dashed`, `dotted` and `double` borders and outlines now draw in PDF instead of falling back to solid.

## takumi-pdf@0.4.2

### Render the weight the text asked for

A variable font is embedded at the coordinates the run was shaped at, so `font-weight` and `font-stretch` reach the page instead of the font's default instance. A face with no bold or oblique of its own gets the same synthesized ones the raster renderer applies.

### Render HTML strings

`render()`, `measure()`, and the header and footer options accept HTML strings, the same input format as `takumi-js`. A `<style>` tag applies only to that render.

## takumi-pdf@0.4.1

### Attach files under PDF/A-4

`pdfa: "4f"` renders the PDF 2.0 archival level that takes attachments. The other `"4"` level still rejects them.

### Emit a structure tree PDF/UA accepts

Headings are renumbered by nesting depth, so a document that opens at `h2` or jumps from `h1` to `h4` no longer writes a tree the validator rejects. A list item outside a list now brings its own list. A heading whose text sits in child elements, such as `<h1>Plain <strong>bold</strong></h1>`, reaches the outline instead of being dropped, which used to fail a `tagged: "ua1"` render outright.

## takumi-pdf@0.4.0

### Write shorter paths

Box decorations wrote every corner point twice and spelled out the closing edge that `h` draws anyway. Rectangles now use the `re` operator, and segments that go nowhere are dropped. A two-page invoice loses 12% of its bytes and renders about 3% faster.

### Close the CSS paint gaps against the raster backend

`outline`, `text-shadow`, `-webkit-text-stroke`, `url()` background and mask layers, `background-origin`, `background-clip` (including `text` and `border-area`) and `background-blend-mode` now paint.

- outlines ride the border machinery: offset outward, following the radius, no layout impact
- text shadows draw as shifted glyph passes under the text; PDF has no blur operator, so a blurred one draws sharp
- `background-clip: text` fills the glyphs with the background color and gradient layers, so gradient text stays selectable vector text
- url() layers rasterize like a filtered image and honor intrinsic sizing, so `background-size: auto`, `cover` and `contain` resolve like the raster backend

### Draw `box-shadow`

Outer and inset shadows now paint. The offset, spread and rounded corners are exact: the shadow is the border box spread and moved, with the box itself cut out by an even-odd fill so nothing paints under an opaque element.

PDF has no blur operator, so a blurred shadow is approximated by eight bands whose opacity follows the Gaussian edge coverage CSS specifies, with a standard deviation of half the blur radius. The shifted, unblurred shape stays fully opaque underneath, and a shadow with no blur draws as one exact fill.

Inset shadows draw inside the padding box, so a border neither carries shadow paint nor widens the shadow.

### Mark backgrounds and borders as artifacts

Backgrounds and borders were painted outside any tagged content sequence. PDF/UA-1 validators reported untagged content on every page that drew one. They are now artifacts, like header and footer bands.

### Write colours to four decimals

An eight-bit colour component divided by 255 printed as `0.047058824`, once per painted element. Four decimals resolve finer than the value it came from, and readers see the same colour.

### Custom XMP metadata

`metadata.xmp` takes namespaces to write into the XMP packet, for metadata the renderer knows nothing about. One is the `fx:` schema that turns a PDF/A-3 with an attached invoice into a Factur-X file.

- each schema carries a prefix, a namespace URI, and its properties
- every property is written as a value and described in the `pdfaExtension:schemas` entry PDF/A requires, so the two cannot drift apart
- a prefix, property name or namespace the XMP writer cannot serialize rejects the render instead of writing a broken packet

### Fade elements with `mask-image`

Gradient mask layers now apply, as a PDF soft mask holding the mask's own vector content. The masked element and its descendants stay vector: nothing is rasterized to fade an element out.

`mask-size`, `mask-position` and `mask-repeat` place the layers, the same way they place a background. `url()` mask sources are still ignored, and the mask is an alpha mask, which is what `mask-mode: match-source` resolves to for an image source.

### Clip elements with `clip-path`

`inset()`, `ellipse()`, `polygon()` and `path()` now clip an element and its decorations, as a real PDF clipping path rather than a rasterized mask.

`clip_shape_commands` in takumi-core resolves a basic shape to path commands, which is where the raster backend's copy of that geometry now lives too.

### Write less per embedded font

`/DW` now states the width most glyphs share, so `/W` only lists the ones that differ, which empties it almost entirely for monospaced and CJK faces. The `CIDSet` stream is gone: only PDF/A-1b asks for one, and that level is not offered. `/FontBBox` comes from the subset's own box instead of a pass over every glyph outline.

### Apply the color `filter` primitives

`grayscale`, `sepia`, `saturate`, `hue-rotate`, `invert`, `brightness`, `contrast` and `opacity` now apply. They are linear transforms of the source color, so they fold into the colors written to the page, including gradient stops, text and decoded image pixels, instead of rasterizing the element.

- filters apply in order, clamping between them as CSS requires, and an ancestor's filter runs after the element's own, like the group it wraps
- SVG images rasterize while a filter is active, since the transform applies to pixels
- shadows follow the filter too, like every other color the element paints
- `blur()` and `drop-shadow()` need a convolution and are still ignored, as are referenced SVG filters
- transforming each color before compositing matches compositing first only while the filtered content is opaque; overlapping translucent content differs

### Link to anchors inside the document

`<a href="#section">` now resolves to the element with that `id` and lands on the page holding it, so a table of contents works inside the PDF. A fragment matching no element is dropped rather than written as a link that goes nowhere.

`Node::id` is public, alongside the existing `href`, `alt` and `tag_name` accessors.

### Place background layers

`background-size`, `background-position` and `background-repeat` now apply to gradient layers, which used to stretch across the whole box whatever those properties said.

- `repeat`, `space` and `round` become one PDF tiling pattern per layer, so a repeated gradient costs one shading rather than one per tile
- the positioning area is still the border box; `background-origin` is not read yet

### Bound repeating radial gradients

A repeating radial gradient whose stops all sit at one position expanded to millions of stops, since the period it tiles by collapsed to zero. The expansion now tiles at most 512 periods, stretching the period to keep covering the full radius.

### Pack the structure tree into an object stream

A tagged document wrote one small uncompressed dictionary per structure element, a third of a text-heavy file. They now share a single compressed object stream. A two-page invoice drops 31%, and the whole fixture suite 15%. Tagging, PDF/A and PDF/UA output are unchanged; veraPDF still passes every level.

## takumi-pdf@0.3.0

### Measure a tree without rendering

`measure` returns a tree's laid-out size in CSS px. With page options it lays out at the full-page width with counter hooks filled, exactly how `render` measures a header or footer band. The height tells you how much margin the band needs.

### File attachments

Attach files with `attachments`, the PDF/A-3 shape ZUGFeRD and Factur-X e-invoices use. `data` takes bytes or a UTF-8 string. `modificationDate` falls back to `metadata.creationDate`. Invalid `pdfa` combinations are TypeScript type errors. Without type checking they reject the render at runtime.

### Embed SVG image sources as vectors

SVG images previously rasterized at 2× their placed size, leaving small logos soft next to vector text. They now embed as real paths, gradients and clips, sharp at any zoom. Filters and bitmaps embedded inside an SVG still rasterize at 2×.

### PDF/A and tagged output

Output is now tagged by default, like Chromium's print-to-PDF. The structure tree comes from the HTML semantics: headings, paragraphs, figures with alt text, links, and header/footer artifacts. Decorative `<img alt="">` images are artifacts. `tagged: false` turns the tree off. `tagged: "ua1"` validates against PDF/UA-1.

Set `pdfa` to a level from `"2b"` to `"4"` to emit archival PDFs with an sRGB output intent and XMP metadata. The `a` levels require the structure tree and `metadata.creationDate`. A document that cannot conform rejects the render instead of writing a broken file.

## takumi-pdf@0.2.1

### Shrink the WebAssembly binary by 5%

Size-optimize the PDF serialization and font subsetting crates. The shipped wasm drops about 220KB with render speed and output bytes unchanged.

## takumi-pdf@0.2.0

### Draw header and footer bands in the page margins

Bands previously reserved their height inside the content window, so a footered document paginated earlier than Chrome's print output. They now lay out at full page width and draw in the margin areas with Chromium's 15pt edge inset. The content window always spans the full margin box.

## takumi-pdf@0.1.5

### Write page geometry in PDF points

Pages were sized in CSS px written as pt, so an A4 document came out 33% oversized when printed. Page size, annotations, and outline destinations now convert at 0.75 pt/px. Layout still runs in px.

### Fill the page content box like a browser body

A fit-content root resolved child percentage widths inconsistently across layout passes. Long documents could overlap trailing content and drop pages entirely.

## takumi-pdf@0.1.1

### Auto-height viewport

`viewport.height` is now optional. Omitting it sizes the single page to the laid-out content, like a thermal receipt.

### Render SVG image sources

SVG images passed via `images` came out as blank space; the backend only embedded bitmap sources. SVG sources now rasterize at twice their displayed size and embed like other images.

### Ship the `tw` prop type

Importing only `takumi-pdf` left JSX `tw` props failing to typecheck; the react module augmentation now ships with the package types.

## takumi-pdf@0.1.0

### Publish takumi-pdf, the wasm PDF package

`render(jsx)` turns a node tree or JSX into a paged PDF with selectable text and embedded subset fonts, on Node, Bun, and Cloudflare Workers. Options mirror Puppeteer's `page.pdf()`: `size` (`"a4"`, `"letter"`, `{ width, height }`), `landscape`, per-side margins, and repeating header/footer bands with Chromium-style `pageNumber`/`totalPages` class hooks and CSS counter styles, while `viewport` renders a fixed single page instead. Fonts, images, and stylesheets round out the options.
