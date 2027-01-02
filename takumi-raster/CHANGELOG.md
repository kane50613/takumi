## takumi-raster@0.16.0

### Render CSS animations, video, and contact sheets from the CLI

`takumi` now renders CSS `@keyframes` animations directly to `.gif`, `.apng`, and animated `.webp` (when timeline flags such as `--fps` are passed), encodes `.mp4`, `.webm`, and `.mov` through `ffmpeg`, samples any moment with `--at`, and builds labeled contact sheets with `--sheet`.

Still images and PDFs now default to the end of finite CSS animations so fade-in pages appear settled. Pass `--at 0s` to preserve the previous `0ms` frame:

```sh
# Before (rendered at 0ms)
takumi card.html -o card.png

# After (default settles finite animations; pass --at 0s for 0ms)
takumi card.html -o card.png --at 0s
```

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

### Repeated templates export to PNG faster

Large, detailed PNGs can render faster when a template changes text over the same photo or gradient. In a Node WASM dashboard benchmark, each render went from about 12.3 ms to 8.0 ms. Keep the same renderer alive across calls so it can reuse parts of the compressed PNG.

### Cards with a photo draw in half the time on x86

Sampling a photo uses the AVX2 or AVX-512 instructions of the CPU. A card with a JPEG background went from 5.1 ms to 2.4 ms of drawing on one core.

### PNG images encode almost three times as fast

On eight 1200x630 cards, encoding PNG takes 26 ms instead of 70 ms on one native core, and 24 ms instead of 41 ms in WebAssembly. Pixels stay the same and files are about 1% smaller. Animated PNGs that mix flat and detailed frames get up to 15% smaller. The bytes of PNG files change, also inside SVG output, and a GIF can list its colors in another order.

### Large and repeating backgrounds draw only what is visible

Pages with large gradient or blended backgrounds, or with tiny repeating tiles, render faster and use less memory. One wide page went from 8.6 s and 816 MB to 0.44 s and 56 MB. Pixels stay the same.

### Decoded bitmaps are scaled down once

A bitmap passed as decoded pixels is scaled down close to its drawn size once, and later renders draw from that copy. This covers `background-image`, which scaled it again for every image, and `<img>` with an odd width or height.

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

### The first image on a cold Worker takes 11% less CPU

The engine has less code to compile before it can draw. The first 1200×630 card in `workerd` went from 87 ms to 77 ms of CPU.

## takumi-raster@0.15.0

### Render animation frames on several cores

Rust's `render_animation` can draw frames on several cores for both single-scene and multi-scene animations. It returns the frames in playback order.

### `text-box` trims the space above and below text

```jsx
<div style={{ padding: 16, textBox: "trim-both cap alphabetic" }}>Buy now</div>
```

With `textBox` on a button or a title, its text is measured from the cap height of the first line to the baseline of the last. Equal padding then looks equal above and below the label. `text-box-trim` and `text-box-edge` work on their own too.

### Large photos shown small render faster

A photo drawn much smaller than its file is scaled down once and kept in the image cache. A card that shows one 2400 × 1601 photo as six 64px avatars renders in 2.0 ms instead of 27.1 ms on one core.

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

## takumi-raster@0.14.4

### Frosted glass and backdrop filters render faster

`filter: blur()` and `backdrop-filter` chains now run faster on both single-threaded and multi-threaded native renders. Upright elements produce byte-identical pixels, while a rotated `backdrop-filter` element samples what is behind it with a difference of at most 1 per channel.

## takumi-raster@0.14.3

### Non-sRGB gradients and linear color filters render faster

Color transfer stages now process chunks with inline rounding instead of per-channel `floorf` and `rintf` calls, allowing SIMD vectorization on native and WebAssembly builds while producing byte-for-byte identical pixels and a smaller binary.

## takumi-raster@0.14.0

### Elements that match the same rules share one list of them

Such elements now take less memory. A render holds at most 33,554,432 rules across its different lists. Elements past that keep only their own styles, with a warning.

### Image limits account for the work each filter does

A raster image can now use 4,294,967,296 units of drawing work, twice the previous allowance. Backgrounds and offscreen layers count toward the total. SVG convolution and noise filters count their samples. CSS and SVG blurs count the pixels written at each resolution.

A render that exceeds the allowance returns `TooManyPixels`. The largest output image still has 67,108,864 pixels.

### Warnings for skipped selectors and SVG content

A nested selector that is too large, and SVG content past one of the SVG limits, are still left out. Each now reports a warning.

### An `inline-flex` box inside a flex item keeps its height

A line that holds an `inline-flex` box with a flex child now sits on the baseline of that child's first line. In a flex item such a line was too tall. With 16px Geist it shrinks from 26px to 21px, the height it already has in a block. A table row with baseline-aligned cells can grow by 5px. PDF pages can break at other places.

### The lists in the styles of a document can take 256 MiB

An element whose style differs from its parent's can have its own copy of lists such as `box-shadow`, `filter` or `grid-template-columns`. When the copies of a document take more than 256 MiB, the elements after that are drawn without styles, with a warning.

### A render that needs too much layout work returns an error

Each layout pass and each page may make 10,000 layout calls plus 4,096 for each box. A render that needs more now returns a layout error.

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

## takumi-raster@0.13.0

### Detailed color fonts keep their colors

A PDF or SVG may now draw 67,108,864 path commands of color glyphs, four times as many as before. A PDF that used many different letters of a detailed color font, such as Bitcount Grid Single Ink, drew the later ones in the text color. Text that goes past a color glyph limit now reports a warning.

In the `takumi-core` crate, `ColorGlyph::record` takes the `Warnings` it reports to.

### Migration

```diff
-ColorGlyph::record(&font, location, glyph, &budget)
+let warnings = Warnings::empty();
+ColorGlyph::record(&font, location, glyph, &budget, &warnings)
```

## takumi-raster@0.12.0

### Photos take less time to save as lossless WebP

Native builds skip redundant searches when encoding photos. Cards with repeated patterns can also produce smaller files. The encoded bytes change, but the decoded pixels stay the same.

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

### Pages with progressive JPEGs render faster

Pages with progressive JPEGs render faster, especially when a large photo appears as a thumbnail. Those thumbnails also use less memory.

### Animated text strokes stop at zero width

When an easing curve overshoots, Takumi now clamps negative `-webkit-text-stroke-width` values to `0px`.

### Color fonts take less memory

The layers of a color glyph share their shapes instead of keeping a copy each. A font collection that lists a font twice registers it once.

A color glyph that needs more than 1,048,576 path commands, and any color glyph after a PDF or SVG has drawn 16,777,216 of them, is drawn without its color layers.

### JPEG compression follows the detail in each block

Takumi now leaves out faint detail that a busy block hides. The bytes of a JPEG at the same `quality` change, so compare decoded pixels when you test across versions.

### A picture that draws too many pixels fails

A render now ends with the error "The picture draws too many pixels" when the layers, patterns and filters of an SVG, or the CSS filters of a page, draw more than about 2.1 billion pixels. Such a picture used to keep the render running.

CSS filters can run over a whole 1200 × 630 card about 2,800 times before that.

### Emoji fonts take less memory

Fonts that store their emoji as pictures, such as Noto Color Emoji, keep each emoji at the size it is drawn instead of its full size. An emoji whose picture is damaged still draws its outline, in a PDF now in the color of the text.

### A nesting limit in WebAssembly, and `@supports not not`

In WebAssembly a tree nested more than 192 levels deep now returns an error.

`@supports not not (...)` is now invalid, as in browsers, so its rules no longer apply.

### `plus-darker` blends translucent colors more precisely

Translucent pixels drawn with `mix-blend-mode: plus-darker` or `background-blend-mode: plus-darker` can change by a few levels out of 255.

### Lossless WebP files take less time to write

Native builds now write a 1200 × 630 card as lossless WebP in about half the time that 2.24.2 took. The pixels stay the same and the bytes of the file change, so compare decoded pixels when you test across versions.

### GIF images load faster

Pages with GIFs spend less time decoding images, especially animations with large areas of solid color. The `gif` and `weezl` crates are no longer dependencies.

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

### Documents render faster and take less memory

Selector matching, counters, custom properties, grid placement, SVG filters and references, gradients, shape filling, outlines, PNG palettes, PDF output, blurs and image decoding now take less time or memory in many documents.

### Long wavy underlines render faster

A wavy underline that reaches far past the page now costs about what its visible part costs.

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

### Still parts of an animation use less memory

When a scene stands still, its frames now share one picture. Before, every frame held a copy of its own, and the encoder compared the copies pixel by pixel.

### JPEG files take about 30% less time than in 2.24.2

A photo takes 30% less time to render to JPEG at quality 75, with files 2% smaller. In Rust, an application built for size now keeps the encoders at full speed.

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

### Animations are limited to 1,048,576 frames

An animation of more than 1,048,576 frames now returns an error that names the count, and a long one starts to encode at once.

### Even dithering behind text

With `dithering: "ordered-bayer"`, the gradient behind an inline element now dithers on the same pixel grid as the rest of the picture, wherever the element sits. Without dithering, such a gradient can differ by one colour step at a few pixels.

### Offscreen elements with opacity or filters render faster

Rendering takes less time when elements with opacity, blend modes or filters fall entirely outside the image.

### Generated images sit in the line like any other image

An image from `content: url()` lays out and paints as an `<img>` in the same place would.
`takumi-core` no longer has `ReplacedInlineBox`, `VisualInlineBox`, `InlineBoxKind`, `MeasuredInlineBox` or `PaintedInline::inline_boxes`.

Measuring a render no longer lists an absolutely positioned box among text a second time, with no size.

### Wide dashed lines with round caps render faster

A dashed line much wider than the picture no longer draws the detail of round caps that lie outside it.

### Shadows and soft edges draw faster

Filling a shadow, a rounded corner or any other partly covered area with one color takes less time. The pixels do not change.

### The background of `<body>` covers the whole picture

The background of `<html>` now covers the whole image. If `<html>` has no background, Takumi uses the background of `<body>` unless either element has CSS containment. It used to stop at the element's box, so a `<body>` with a margin, rounded corners, or little content left the rest of the image transparent.

In a paged PDF it covers the area inside the margins of every page. A gradient or an image takes its size and position from the box of `<html>` and repeats from there.

Node trees and JSX without `<html>` or `<body>` render as before.

If you draw a scene with `takumi-core` yourself, handle the new `ChunkPart::Canvas`, which paints this background. `BoxPainter::of_canvas` prepares it.

### Less memory for line breaks and background images

Takumi makes fewer allocations when it wraps text and draws tiled backgrounds. The rendered pixels stay the same.

### A shared cache finds entries by 128-bit keys

A shared cache now finds images, stylesheets, fonts and glyphs by a longer key that each process makes for itself. For images and Tailwind classes it also compares the content it holds with the content you passed. Your output stays the same.

`FontResource::id()` now differs from one process to the next, so do not store it. When an optional font passed as bytes fails to load, the warning gives its size instead of an internal key.

## takumi-raster@0.11.2

### JPEG output is written up to ten times faster

A JPEG card of 1200×630 now encodes in 1 to 6 ms in the WASM build, where it took 9 to 11 ms, and in 1 to 3 ms in the native build, where it took 6 to 8 ms. The images look the same, and the files are as large as before.

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

### The WebAssembly module is about 130 KB smaller

`@takumi-rs/wasm` and `takumi-pdf` now read WebP images with a decoder of Takumi's own, and `@takumi-rs/wasm` writes lossless WebP files with its own encoder. The files it writes stay byte for byte the same.

### Backgrounds on very wide boxes render at once

A background that reaches past its box, such as `background-size: cover`, could take seconds and gigabytes of memory on a box millions of pixels wide, or fail to render. It now takes only what the picture shows of it.

### Inset shadows follow `corner-shape`

An inset `box-shadow` on a box with `corner-shape: bevel`, `scoop` or another shape was cut with round corners. Its inner edge now has the shape of the box.

A mask that uses `mask-composite` or `mask-clip` no longer prepares its layers twice.

### Repeated backgrounds and masks render faster

A repeating `background-image` or `mask-image` now draws only the tiles in view. The output is unchanged.

## takumi-raster@0.11.1

### Render a still stretch of an animation once

`write_animation` and `render_animation` now reuse a rendered frame until the scene can change. A scene with no animation renders once, and an animated image renders again when its next frame is due. The output is unchanged.

### Render `backdrop-filter` faster

The pixels behind an element that is not rotated or skewed are now copied before they are filtered, instead of sampled one by one. The output is unchanged.

### GIF frames keep their opaque pixels beside transparent ones

In an animated GIF, a frame with more than 256 colors and any transparent pixel now keeps one palette index for transparency. Before, some opaque pixels got the same index and showed as holes.

### Animated GIFs encode several times faster and lose fewer colors

Each frame now writes only the pixels that changed, and a new color reduction replaces the slower one. On one thread, 24 frames of 800×420 encode about 57 times faster when a progress bar moves, and about 5 times faster when a gradient changes everywhere. Frames with more than 256 colors stay closer to the source, and most files get smaller.

A shape that moves over a transparent background no longer leaves a trail.

## takumi-raster@0.11.0

### Draw blurs, shadows, and photos faster in WebAssembly

The compiler now vectorizes the pixel loops of the WebAssembly module, as it already did for native builds. Blurs take about a third of the time they did, box shadows a bit more than half, and a photo's PNG about three quarters. Pixels are unchanged, and the download grows by about 8 KB compressed.

### Draw images, blurs, and filters faster

Drawing an opaque image at its own size takes 85% less time in the native binding, and enlarging a background image takes 35% less. SVG blurs, drop shadows, and rotated images are faster too. Every pixel stays the same.

### Draw linear gradients at an angle faster

A linear gradient that is not horizontal took several times as long to draw in 2.23 as in 2.22. It now takes about a quarter of its 2.23 time in WebAssembly and at most half of it in native builds. In WebAssembly, radial and conic gradients also draw in about half the time. Pixels are unchanged.

### PNG encoding in WebAssembly is as fast as in 2.22 again

In `@takumi-rs/wasm` 2.23, encoding a photo-like image to PNG took about 1.5 times as long. The PNG bytes are the same as before.

### A GIF plays at the speed you set

A GIF at 30 fps now lasts as long as the same animation in WebP. GIF counts time in hundredths of a second, and each frame was rounded up on its own, so one second at 30 fps played for 1.2 seconds.

### The Rust crates need Rust 1.101

The minimum was 1.91. Run `rustup update stable` before you upgrade. If you cannot, stay on the Takumi version you use now. The npm packages and the prebuilt CLI binaries need no Rust.

### Preserve long WebP frame durations

WebP stores up to 16,777,215 ms in one frame. If a still image or a run of identical frames lasts longer, the encoder splits the delay across frames so the next image appears on time.

```rust
let frame = AnimationFrame::new(image, 18_000_000);

// Before, a five-hour hold lost about twenty minutes.
// The exported animation now shows the image for all five hours.
write_animated_webp(Cow::Owned(vec![frame]), &mut bytes, options)?;
```

### Gradient borders made with `mask-composite` render

`mask-composite`, `-webkit-mask-composite`, `mask-clip`, and `mask-origin` now work, also inside the `mask` shorthand. Before, a gradient border drawn with two masks and `exclude` came out as a solid block.

### Draw text and shadows faster in WebAssembly

Blending a translucent color now takes about half as long in WebAssembly. A page of text and a page of shadows each render in about half the time. Pixels and native builds are unchanged.

## takumi-raster@0.10.0

### Downscaled images and bitmap glyphs render closer to Chrome

These draws now scale down the way Chrome usually does.

- `<img>`, background and mask images, and SVG `<image>` drawn at about half their size or less on both axes come out with the detail and edge softness Chrome gives them. takumi used to average every source pixel under each output pixel, which looked slightly different.
- The same images drawn between about half and full size sample the original bilinearly, as in Chrome, so they are a little sharper than before.
- Emoji and other bitmap glyphs drawn smaller than their strike scale as Chrome scales them, so their edges can change.

Some draws still differ from Chrome.

- A JPEG scales from its full-size pixels, where Chrome can decode it at a smaller size.
- An image takumi already decoded at its box size scales from that smaller copy.
- A background image under a CSS transform scales in two steps, at the box size and then at the transform.
- A very large image drawn partly scales as a whole, where Chrome cuts out the visible part first.

`image-rendering: pixelated` still picks the nearest pixel.

### Gradients, transformed images, and color-matrix filters match Chromium's pixels on x86 without AVX2 and in WebAssembly

Pixels that came out a level off in Chromium's x86 and WebAssembly builds now match them, and every platform gives the same output. This covers:

- Linear, radial, and conic gradients, and images drawn scaled or rotated.
- Conic gradients with a start angle, such as `conic-gradient(from 45deg, red, blue)`.
- Gradients interpolated with a polar hue, such as `in oklch longer hue`.
- `feColorMatrix` and the CSS filters built on it, such as `sepia()` and `hue-rotate()`.

Chromium on ARM and on x86 with AVX2 fuses each multiply-add, so a few of these pixels can still differ by a level from those builds.

### Blend modes on translucent pixels shade closer to Chromium

`mix-blend-mode` and `background-blend-mode`, in HTML and in SVG, and `feBlend` now blend translucent pixels closer to Chromium. Their edges can shade a level or a few differently, and dark levels a translucent layer used to round away now stay.

```css
background-color: rgb(1 0 0);
background-image: linear-gradient(rgb(64 0 0 / 50%), rgb(64 0 0 / 50%));
background-blend-mode: multiply;
/* Before: rgb(0 0 0) */
/* After: rgb(1 0 0) */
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

### Evenly spaced and duplicate gradient stops interpolate as in Chromium

A gradient whose stops sit a step apart, to within 1/4096, interpolates as evenly spaced stops, as Skia's gradient shader does, so stops written as `33.34%` and `66.67%` no longer leave pixels a level off Chromium's. A run of stops at one position keeps only its first and last, and a padded gradient with evenly spaced stops clamps its position to the gradient.

### `feTile` repeats an input that reaches past the filter region

An SVG filter's `feTile` now tiles its input as Chromium does in two cases:

- An input whose subregion reaches past the filter region repeats at the width and height of its whole subregion, with the part past the region transparent, instead of at the size of the part inside.
- An input wholly outside the filter region tiles as transparent, and the rest of the filter still draws, instead of the element disappearing.

### Backgrounds continue across page breaks instead of restarting

A box that breaks across pages now paints its background image or gradient once down the whole box, so each page goes on where the page before stopped. Before, the background restarted at the top of every page and fitted only that page's part of the box.

Under `box-decoration-break: clone`, the background still starts again on each page, now sized to the whole box.

A `background-clip: text` background still restarts on each page.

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

### Nested clips round their edges as Chrome does

Where two clips overlap, such as `overflow: hidden` with rounded corners inside a `clip-path`, an anti-aliased edge pixel now takes the coverage Chrome gives it. It used to come out one step lighter in some pixels along the edge.

### SVG opacity layers fade before their clip

A clipped SVG group with `opacity` now scales by its opacity first and by the clip's coverage second, in the order Chrome draws it. The anti-aliased edge of such a group can change by one level per channel.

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

### CSS color filters on translucent pixels round as SVG filters do

`grayscale()`, `sepia()`, `saturate()`, `hue-rotate()`, `brightness()`, `contrast()`, `invert()`, and `opacity()` now run through the same color filters as `feColorMatrix` and `feComponentTransfer`. Translucent pixels, such as a blurred edge, no longer lose a level to 8-bit unpremultiplying, and these filters render faster on translucent content.

### Migration

`Filter::categorize`, `Filter::transfer_table`, `FilterCategory`, `TransferChannel`, and `paint::compose_transfer_table` are gone. `Filter::transfer_tables` returns the red, green, blue, and alpha tables of `brightness()`, `contrast()`, `invert()`, and `opacity()`.

```diff
-if let Some(TransferChannel::Rgb(table)) = filter.transfer_table() {
+if let Some([Some(table), _, _, _]) = filter.transfer_tables() {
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

### Translucent gradients blend before they round, as in Chromium

With the `dithering` option on, a translucent gradient now blends its colors with what lies beneath before rounding them, as Chromium does, where about half of its pixels used to come out one level off. The same holds without `dithering` for a gradient interpolated in a color space other than sRGB, and for an SVG gradient whose focal point or start circle sits off its center.

Without `dithering`, other gradients round as Skia rounds them without dithering. A stop color outside sRGB keeps its value past the alpha instead of clamping to it, and a translucent SVG gradient can shade a pixel a level differently.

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

### Bilinear image scaling rounds as Chrome does

An image drawn larger than its pixels, drawn under a transform at no more than twice its size, or drawn as a padded SVG `<image>`, now mixes neighbouring pixels with the rounding of Chrome's CPU rendering. Pixels between two source pixels can change by a level, and a point exactly halfway between black and white is now 128 where it was 127.

An image drawn at less than half its size still uses its box filter, and a repeated SVG `<image>` pattern its float sampler.

### Pixelated images pick Chromium's texel on pixel edges, and blend modes match it at antialiased edges

An image drawn with `image-rendering: pixelated` whose sample point falls exactly on the edge between two pixels now shows the pixel before the edge, as Chromium does. An image shifted by half a pixel at its own size now shows every source pixel once.

Shapes and layers drawn in a blend mode other than `normal` and `plus-lighter` now blend at full strength first and then fade by their edge coverage, so an antialiased edge can land a level closer to Chromium.

### `mix-blend-mode` and `background-blend-mode` round as Chromium does

Elements and images blended with `multiply`, `screen`, `overlay`, `darken`, `lighten`, `hard-light`, `difference`, or `exclusion` now round each channel as Chromium's 8-bit pipeline does, where many pixels used to come out a level off.

### Curves with far-off control points fill correctly

An anti-aliased curve whose control points reach more than 8191 pixels past the drawing used to fill with stray or missing coverage, and one whose control points reach near the float limit, around `3e38`, panicked in a debug build. Such control points are now clipped first, as Skia clips them.

### `graphemeImages` draws a grapheme as an image of your own

The new `graphemeImages` option maps a grapheme to the image drawn in its place, whatever the fonts draw. It takes the same shape as satori's option of that name, so satori code carries over. The `src` can be a URL, a `data:` URI, or SVG markup.

```tsx
await render(<div>Ship it 🚀</div>, {
  graphemeImages: { "🚀": "https://example.com/rocket.svg" },
});
```

The image draws one em tall and keeps its aspect ratio, with 0.1em of space before it, 0.05em after it, and its bottom 0.1em below the baseline. Shadows and `background-clip: text` take its alpha. In PDF, an SVG image casts no blurred `text-shadow`.

In Rust, the option builders take `grapheme_images`, a `GraphemeImages` collected from `(grapheme, src)` pairs.

### Text with glyphs larger than 256 pixels no longer disappears

A glyph whose em spans more than 256 device pixels, such as text at `font-size: 300px` or smaller text under a large `transform: scale()`, now draws only the part the image shows, as Skia draws such glyphs. Before, a glyph large enough could exceed the coverage limit and draw nothing, and a smaller one allocated coverage for the whole glyph. Its edges sit at its exact position rather than the nearest quarter pixel.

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

### Gradients under rounded corners blend as in Chromium

A gradient background on a box with `border-radius` now draws through the rounded corners as Chromium does, so a translucent gradient there, dithered or not, comes closer to Chromium's colors.

A `border-box` background under rounded corners also blends its color and images together before the corners clip them once, as Chromium does, when:

- the box has a border that paints, or
- the top image does not cover a color or another image beneath it.

A repeating background under a scale, a rotation, or a fractional translation no longer shows seams between its tiles. Each background layer also clips to the rounded corners on its own, as Chromium does.

### Image draws past the 16-bit range pick one sampling precision, as Skia does

A smoothly scaled image whose draw maps past ±32767 image pixels now samples every pixel in floating point, as Skia's `SkImageShader` does for the whole draw. Before, only the pixels sampled past that range took floating point and the rest stayed in fixed point, so they could differ from Chrome by one level.

### Transformed images and gradients sample as in Chromium

Transformed images, gradients, and SVG filter regions in raster output now sample as Chromium samples them:

- A few pixels of a transformed image or gradient can shade a level differently.
- An image or gradient scaled down so far that it used to disappear now draws, such as a gradient in an SVG whose `viewBox` is 100,000 units wide drawn at 20 px.
- An SVG filter region or primitive subregion with a fractional edge keeps the pixel that edge cuts.

### Large and rect-shaped fills cover their pixels as in Chromium

Fills in raster output now cover the same pixels Chromium covers in a few more cases, and their edges can shade a level differently:

- An aliased fill larger than 16383 pixels covers its whole size instead of leaving the rest empty.
- An anti-aliased fill larger than 8191 pixels keeps its anti-aliasing.
- A rect drawn with extra points along its sides or without a closing segment fills as a rect.
- A curve that crosses the canvas edge shades the pixels along that edge as Chromium does.
- A canvas stroke drawn under a scale outlines its round caps and joins in as many segments as Chromium does, so they stay smooth.
- A border side clipped without anti-aliasing keeps a pixel its edge crosses exactly at the centre, where a clip on half pixels used to drop the whole clip.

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

### Rotated and skewed boxes draw with antialiased edges

A rotated or skewed image, gradient, or color box now draws with antialiased edges, as in Chromium. Previously, some rotated or skewed boxes had jagged edges.

A `background-clip: text` background on a box at a fractional position now lines up with the device pixel grid, so the top row of its text no longer fades. A translucent `plus-lighter` layer now adds its colours as Chromium does, where it used to come out too dark.

### Transformed masks draw smoothly

A `mask-image` on a scaled or rotated element now draws the way its background images do, as in Chrome. The mask is sampled smoothly and its edges are anti-aliased, so gradients no longer step at each mask pixel and stripes and rounded corners no longer show jagged edges. Untransformed masks render exactly as before.

## takumi-raster@0.9.0

### `takumi image --selector` renders one element at its own size

`--selector` keeps only the first element it matches and crops the image to that element's box, so a card or a slide renders without the page around it.

```sh
takumi image page.html -o pricing.png --selector .pricing-card
```

- It takes a type, `#id`, and `.class` written together, such as `section.pricing-card`.
- It writes PNG, JPEG, or WebP. An SVG output with `--selector` exits with code `2`.
- No match fails with `no element matches`.
- In Rust, `Bitmap::crop` is now public, and returns `None` for an empty region or one that does not fit the bitmap.

```rust
let bitmap = Bitmap::from_raw(320, 256, vec![0; 320 * 256 * 4]).ok_or("invalid bitmap data")?;
let card = bitmap.crop(40, 120, 280, 136).ok_or("the card lies outside the image")?;
```

## takumi-raster@0.8.0

### An image moved by a fraction of a pixel blends its edges

An image that a `transform` such as `translate(0.5px)` moved by part of a pixel, drawn at its own size, snapped to the nearest whole pixel and lost the shift. It now blends across the pixel it falls between, as a browser draws it.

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

### Animated PNGs and GIFs are smaller and encode faster when frames repeat

Each frame of an animated PNG now stores only the pixels that changed since the frame before it, and a frame that changes nothing stores one pixel. An animated GIF stores an image held across several frames once, shown for their total delay, so it has fewer frames. Both decode to the same images at the same times as before. GIF frames of 10ms or less stay separate, since browsers stretch each one to 100ms.

### A box moved to the next page by `break-before: page` keeps its text

A paged PDF, or the pages `takumi-raster`'s `render_pages` streams, could lose the text of a box with `break-before: page` that came right after a flex container spanning several pages. The page that holds the box now matches the same document rendered in one pass.

### GIFs, APNGs, and animated WebPs draw at the device pixel ratio, and as backgrounds

With a `devicePixelRatio` above 1, an animated image drew at its CSS size in device pixels. It filled the top-left of its box, and its right column and bottom row streaked across the rest. A single-frame GIF drew the same way. An animated image used as a `background-image` drew nothing at all. Both now draw as a still PNG does.

`ImageSource::dimensions` gives an image's natural size in its own pixels.

### A cropped image decoded at its drawn size draws sharp

An image that `object-fit: cover` or `object-position` crops, decoded at the size it draws, could pass through the bilinear filter and come out slightly soft, as when a photo 4032 pixels wide draws 1200 wide. It now copies its pixels, and draws faster.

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

## takumi-raster@0.7.0

### Raster pages can take their sizes from `@page` rules

`render_pages` takes anything that converts into a `PageSizer`. A `Size` still gives every page the same area, and each page's image is now that page's own size. `PageRules::new(stylesheet, page_box, context)` converts into a `PageSizer` that gives each page the area the stylesheet's `@page` rules give it, including `:first`, `:left`, `:right`, and page names. `context` is the `PageContext` the root element gives, from `PageContext::from_root`. `PageRules::page_box` returns a page's size and margins, and `Viewport::print_page` is the viewport an `@page` rule resolves against.

### Positions take offsets from a side, and an offset image keeps its pixels

`object-position: bottom 1px right 2px` used to make its declaration invalid, so the image stayed centered. A position now takes the four-value form, where each side keyword takes an offset from that side, and `background-position` and `mask-position` also take the three-value form, as in Chromium.

An image drawn smaller than its file and reaching past its content box, such as one an offset moves, used to be squeezed into the part that shows. It now draws at its full size, and the box crops it.

## takumi-raster@0.6.0

### Read what a render needs after the cascade

`RenderNode::needs` and `takumi_raster::needs` report the images a node tree looks up by URL and the fonts its text would load, read from the styled tree. Stylesheet and Tailwind rules, `display: none`, generated content, list markers, `text-transform`, and the `text` elements of SVG images count as they will render.

Register a font that is still downloading with `Fonts::register_pending` and a `PendingFontFace`. Font matching treats it as a loading `@font-face`, and `needs` reports its id when the text reaches it before a loaded font with the glyph, as Blink starts loading a face.

## takumi-raster@0.5.11

### Correct filter and backdrop clipping

Ancestor overflow clips and an element's `clip-path` and `mask-image` now apply after filtering, preserving source pixels for blur and drop shadows. Rounded mask images follow the border box, and raster backdrop filters respect opacity, ancestor clips, and nested effect isolation. In `takumi-core`, the paint property tree exposes separate effect stages and filter clip boundaries through `EffectNode::kind` and `ClipNode::kind`, and `PropertySink::pop_clip` receives the clip being removed.

## takumi-raster@0.5.10

### Draw SVG images at the size they take up

An SVG in an `<img>`, a background, or an inline `<svg>` now lays out at the size it is drawn at, as in Chrome, instead of drawing at its own size and stretching. A `viewBox` keeps its `preserveAspectRatio` in a box of another shape, viewport units and percentages measure that box, and `object-fit: cover` crops the SVG instead of squeezing it. An SVG without a `viewBox` still stretches, as in Chrome.

### Free the layout data of a page once it is drawn

`render_pages` and `render` free the layout data a page held, such as its text lines and cached layouts, once the page is drawn and no later page paints from it. The source tree and the tree of boxes stay in memory for the whole render, so peak memory still grows with the size of the document. A document that lays out to its end before the first page is drawn frees nothing early. A page that would paint from a released page fails with `Error::PageReleased` instead.

### Write ICO files without the `image` crate

`OutputFormat::Ico` now wraps the image in an ICO container around the same PNG `write_image` produces, so the icon gets its palette and filter choices and `takumi-raster` no longer depends on `image`. The error for an icon over 256 pixels on a side reads differently.

### Hand each page to `render_pages` before the whole document is laid out

`render_pages` calls back with a page as soon as no page still to lay out can paint onto it, so a long document holds one page's scene at a time. Layout errors, including `TooManyPages`, can now arrive after the callback has received earlier pages.

### Rasterize SVG images from the same ops as PDF

takumi-core now rasterizes an SVG from the `SvgOp` list with tiny-skia, so resvg's renderer is gone and the raster, PDF, and SVG backends draw one flattened tree. `SvgOp` gains anti-aliasing, the radial focal radius, and a `miter-clip` join, which resvg drew and the ops had dropped. `BlendMode::to_tiny_skia` replaces takumi-raster's private conversion.

## takumi-raster@0.5.5

### Read layer alpha a pixel at a time

`background-clip: text` and image masks for text read a layer's alpha channel a whole pixel at a time, which makes clipped text about 6% faster.

### Keep clip masks to the pixels they cover

A clip such as `overflow: hidden` with rounded corners keeps a mask only over the pixels it covers instead of one the size of the whole image. Nested clips render about 13% faster with about 28% less peak memory, and images inside rounded clips render 5–7% faster.

## takumi-raster@0.5.2

### Share computed styles between boxes

Boxes share the parts of their computed style they leave unchanged, as Chrome's do. An 11,000-row table takes about a quarter less memory.

`ComputedStyle` fields now sit in groups named after Blink's, each behind an `Rc`. `RenderContext::style` is an `Rc<ComputedStyle>`, and `RenderContextBuilder::style` still takes a `Box<ComputedStyle>`.

```rust
let width = style.box_data.width;
let color = style.inherited_data.color;

Rc::make_mut(&mut style.box_data).width = Size::default();
```

## takumi-raster@0.5.1

### Crop `object-fit: cover` the way the other backends do

A length `object-position` under `cover` or `none` now shifts the image the same direction as the SVG and PDF output. Keyword and percentage positions are unchanged.

## takumi-raster@0.5.0

### Dither gradients under the dithering option

With `dithering` set, gradient fills add ordered Bayer noise before 8-bit
quantization, as Chrome does, so slow ramps stop banding. The old output pass
that reduced every pixel to 128 levels is gone; `floyd-steinberg` is now a
deprecated alias of `ordered-bayer`. The default output is unchanged.

## takumi-raster@0.4.21

### Place an inset `box-shadow` in the padding box

An inset `box-shadow` was placed against the border box instead of the padding box. On a box with a border the shadow fell at the border's position, where the opaque border covered it. The shadow is now placed against the padding box and appears just inside the border.

## takumi-raster@0.4.18

### Stop rebuilding the sampler for every background-image pixel

Sampling a bitmap background rebuilt the source dimensions, the sampling footprint and a length-checked `PixmapRef` for every pixel. That state is resolved once per tile now. A background drawn at the bitmap's own size is composited as the source pixmap instead of being resampled. Output is unchanged.

## takumi-raster@0.4.13

### Place inline content inside its container's transform

A rotated or scaled container drew its inline boxes, its inline images and its outline in the wrong place. Those offsets were applied in device space, after the transform, instead of in the container's own coordinates. A container with a plain translation was never affected.

### Stroke the span that asked for it

`-webkit-text-stroke` was read off the element holding the text, so a `span` setting it for itself came out unstroked, and a nested one turning it off still got the parent's outline. The stroke now travels with the text run, in every backend.

## takumi-raster@0.4.12

### Paint a `border-area` background under the border

A `background-clip: border-area` fill painted over the border, or replaced its colour, depending on the backend. It now paints under it.

### Paint an outline above the text it wraps

A box with a negative `outline-offset` drew its own text over the outline ring. The outline now paints after everything inside the box, matching the SVG and PDF backends.

### Place replaced content from one place

`object-fit` and `object-position` place replaced content from one place. An `object-position` past 100% now clips to the content box.

### Skip the ink an underline runs through, in every backend

`text-decoration-skip-ink` breaks an underline where the glyph outlines cross it, in every backend. A gap inside a letter stays a gap.

### Rotate hue from the same matrix everywhere

`takumi_core::filter::ColorMatrix` turns a colour-transforming `filter` function into the matrix Filter Effects defines for it. The raster backend had written the `hue-rotate` coefficients out a second time and rounded the angle to whole degrees first, so `hue-rotate(45.5deg)` rotated by 45.

### Stack text shadows the way a browser does

The raster backend painted `text-shadow` in list order, putting the last one on top. CSS puts the first one there, so a stack of glows came out inverted. `SizedFontStyle::painted_text_shadows` walks them back to front for every backend, and drops the ones nobody sees.

### Resolve a `clip-path` shape from one place

The raster backend resolved `inset()`, `ellipse()`, `polygon()` and `path()` itself. An `ellipse()` took its keyword radii across both axes, so a non-square box got the wrong ones, and a percentage corner radius in `inset()` measured against the width on both axes.

### Paint an outline above the box's children

A box with a negative `outline-offset` drew its outline under its own children, so a ring dragged inside the box disappeared behind them. The outline now paints after everything the box contains.

## takumi-raster@0.4.11

### Bound allocations and loops driven by untrusted input

Three denial-of-service paths are closed. SVG rasterization and canvas allocation now cap at 16M pixels and return an error past it, instead of aborting on a huge allocation. A `background-size` past `i32::MAX` no longer wraps a repeat step negative and loops forever.

## takumi-raster@0.4.5

### Fix debug-build panic when drop-shadow hits a fully transparent element

`drop-shadow()` on an element with no visible pixels panicked with an integer underflow in debug builds. The bounds check now short-circuits before computing the empty region's size.

## takumi-raster@0.4.3

### Stop parking retired subcanvas pixmaps for the rest of the render

A canvas held on to up to eight full-size pixmaps that isolated groups had finished with, so a page with several stacking contexts kept multiples of its own viewport alive until the render returned. They are plain allocations now, freed as each group composites, which is where the rest of the scratch buffers already went.

## takumi-raster@0.4.2

### Replace `ResolvedGlyphPlacement` with `geometry::Placement`

`Placement` moves into `takumi_core::geometry` and takes over from `ResolvedGlyphPlacement`, which described the same four fields. `BuiltInlineLayout::resolved_glyphs` is now keyed to `Arc<ResolvedGlyph>`, so a glyph cache hit stops copying the outline commands.

### Cache text-stroke and faux-bold glyph masks

Both rasterized through `render_mask` on every draw, so CJK bold, which triggers synthesis at weight 600 and up, paid a full stroke rasterization per glyph per render. They go through the shared glyph cache now, keyed on the stroke as well as the outline. Stroked masks land on the same quarter-pixel grid as the fill, which shifts antialiasing on stroked and synthesized text by a fraction of a pixel and stops the stroke drifting from the fill it outlines.

### Write per-frame delays into animated PNG output

Every APNG frame was written with the shortest frame's delay. The delay was set once on the encoder, before the header, so the header's `fcTL` covered the whole animation, on the premise that APNG has no per-frame duration. It does: each frame carries its own `fcTL`, and the `png` crate exposes it as `Writer::set_frame_delay`.

The header now takes the first frame's duration and every later frame gets its own. A 150 ms timeline that renders as frames of 33, 33, 34, 33 and 17 ms used to play back as five 17 ms frames, roughly 1.8× too fast. A short scene followed by a long hold was much worse. WebP and GIF already wrote per-frame delays and are unchanged.

### Couple the overflow axes and stop mixed overflow from blanking a node

`overflow-x` and `overflow-y` were read straight off the computed style, so `overflow-x: hidden` next to `overflow-y: visible` stayed mixed. CSS Overflow 3 says a `visible` axis paired with one that is neither `visible` nor `clip` computes to a scrolling value instead, which is why Chrome clips both axes there. `resolve_overflows` now applies that coupling, so the pair reaches layout, painting, and the SVG backend already resolved. `clip` next to `visible` is a legal combination and still passes through untouched.

That legal pair then hit a second bug. The mask builder marks an unclipped axis with `u32::MAX`, and the identity-transform fast path narrowed it with `as i32`, which truncates to `-1` rather than saturating. The clip rectangle came out empty, so the node rendered nothing at all. The comparison now clamps before narrowing, matching the rotated path, which had always compared in `u32`.

## takumi-raster@0.4.1

### Share the glyph caches across worker threads

The glyph mask and resolved-glyph caches were thread-local maps under one process-wide byte counter, but eviction only pruned the inserting thread. An idle worker kept its share forever, so real retention multiplied with the thread pool (the emoji-bitmap growth noted in #1023). Both caches are now process-global `quick_cache` instances splitting the same 8 MiB budget: a glyph resolved on one thread is a hit on every thread, and eviction is global. `GlyphCache` methods take `&self` and `get` returns a clone; `set_glyph_cache_max_bytes` now applies to caches not yet used, so call it before the first render.

### Stop the glyph mask cache from retaining more memory than its budget

Cached glyph masks were charged `mask.len()` bytes but stored buffers recycled from the canvas buffer pool, which hands out any larger bucket — so a KB-sized mask could pin a much larger allocation and the 8 MiB budget under-enforced by a pool-state-dependent factor (#1023). A/B benchmarks showed the pool itself has no measurable win over the allocator on the render suites, so scratch buffers are now plain allocations: cached masks own exactly-sized buffers charged by capacity, and the buffer pool is gone. A retention test renders unique text over gradient cards and asserts live heap bytes stay near the budget.

## takumi-raster@0.4.0

### Bound the thread-local glyph caches by bytes

The resolved-glyph and glyph-mask caches were thread-local maps capped at 4096 entries each: per-entry size was unbounded, the cap multiplied per worker thread, and overflowing flushed the whole map so hot glyphs paid the rebuild cost. Both caches now weigh entries in bytes against one process-wide 8 MiB budget, tunable through `takumi_core::resources::glyph_cache::set_glyph_cache_max_bytes`. Going over budget first drops entries no recent render touched, then only as many fresh ones as the overage requires; the map is never flushed whole. A retention test renders the same content 200 times and asserts live heap bytes stay flat, so budget regressions fail in CI.

### Unify decoded resources behind one budgeted cache

Decoded images had a byte budget, but each SVG kept up to 32 rasterized pixmaps outside it, and every render re-parsed its stylesheets from scratch. `ImageCache` is now `ResourceCache`: SVG sources, their rasterized pixmaps, and parsed stylesheets all weigh against the same budget as decoded images. The default budget drops from 64 MiB to 16 MiB and becomes configurable — `new Renderer({ cacheMaxBytes })` in the bindings, `ResourceCache::new(max_bytes)` in Rust, with `0` disabling caching. SVG rasters and parsed stylesheets now also survive across renders, so a server re-rendering the same template stops re-rasterizing and re-parsing per request. Rust callers: `RenderOptions.stylesheet` is now `Arc<StyleSheet>`; pass `sheet.into()`.

### Return an error for viewports too large to allocate

A viewport whose pixel buffer overflowed the backing allocation used to fall back to a 1x1 canvas, so the render produced a valid-looking but wrong tiny image with no error. The root canvas is now built through a fallible path that surfaces the allocation failure as an `InvalidViewport` error instead. Internal offscreen canvases keep their bounded sizes and are unaffected.

### Blend animated WebP frames by default on the native binding

`AnimatedWebpOptions::builder()` left `blend` and `dispose` unset, so they fell back to `false` while the type's `Default` and the wasm backend use `blend: true`. Native animated WebP now alpha-blends frames over prior content like wasm does, so animations with partially transparent later frames render the same on both backends. The builder defaults are pinned to the `Default` values.

## takumi-raster@0.3.1

### Raise the lossless WebP compression effort

Encode `WebPLossless` at effort 50 instead of 20, shrinking output by about 10% at 1.5x the encode time. Drop the `alpha_compression` assignment, which libwebp never read on either path.

### Encode lossless WebP without a YUV420 round trip

Set `use_argb` on the imported picture so `WebPLossless` and lossless animated WebP keep their source pixels instead of passing through chroma subsampling.

## takumi-raster@0.3.0

### Apply filter references without the base64 roundtrip

`apply_svg_filter` hands the layer to resvg through a custom href resolver as fast-compressed PNG bytes, dropping the base64 encode, data-URI decode, and multi-megabyte XML parse.

### Support SVG filter references in `filter`

`filter` and `backdrop-filter` accept `url(data:image/svg+xml,...)` with inline `<filter>` markup, mixing freely with filter functions. The raster backend executes the graph through resvg; the SVG backend emits the markup verbatim.

## takumi-raster@0.2.5

### Decode GIF frames lazily

Decode only the first GIF frame up front and the rest on first sample past it; static renders no longer decode the whole animation. `GifSource::frame_at_time` returns `Arc<ImageBuffer>` and `RenderedImage::Borrowed` becomes `Sampled`.

### Decode bitmaps at draw size

Bitmaps loaded through `ImageCache` stay encoded until draw time, decode scaled to the box they are drawn into, and cache per content and target size. Adds `ImageSource::Encoded`; `get_or_decode` returns it instead of `Bitmap` for PNG/JPEG/WebP. `cache: "none"` keeps returning an eagerly decoded `Bitmap`.

### Memoize GIF frames at draw size

Frames past the first decode scaled to the box the GIF is drawn into, so an animation's memoized timeline holds draw-sized frames instead of canvas-sized ones. Adds `GifSource::frame_at_time_covering`.

### Render animation frames in parallel chunks

`write_animation` renders one chunk of rayon threads' worth of frames in parallel between encoder drains, keeping at most one chunk of raw frames in memory.

## takumi-raster@0.2.3

### Fix `fontFamilies` order being ignored

`fontFamilies` only fed the fallback bucket, never the root style, so text
picked whichever registered font resolved first instead of the requested
order. `FontFamily`'s default is now empty instead of a generic `sans-serif`
token, so an empty root style falls through to the fallback bucket directly.

## takumi-raster@0.2.2

### Skip mask copies and per-pixel mask lookups in canvas fast paths

Borrow the combined constraint mask directly when it already matches the
canvas viewport instead of copying it per draw, and hoist mask lookups out of
the per-pixel blit loops. Output is unchanged.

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

## takumi-raster@0.2.0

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

## takumi-raster@0.1.0

### Clip backdrop-filter output by the node's mask and clip-path

The filtered backdrop painted across the whole border box even when the node
had a `mask` or `clip-path`, unlike browsers where the mask applies to the
filtered backdrop too. The backdrop composite is now attenuated by the node
mask, and a fully masked-out node skips the backdrop filter entirely.

### Stream animation frames straight into the encoder

Add `write_animation`, which renders a timeline and feeds each frame to the
encoder as it arrives, holding one raw frame at a time instead of the whole
sequence. Both the napi and WASM `renderAnimation` bindings use it, so a high
frame rate or a long duration no longer exhausts memory. On native the WebP
encoder still runs frames in parallel, now over bounded chunks. The WASM WebP
encoder now merges runs of identical frames like the native one, so a static or
slow animation encodes and stores far less. The eager `render_animation` +
`write_animated_*` path stays for callers that want every frame at once.

### Cap animation frame rate per format

Browsers clamp any animation frame of 10ms or less to 100ms, so a high frame
rate stalls instead of playing fast. `write_animation` now rejects a frame rate
above `AnimationFormat::max_fps` with the new `AnimationFrameRateTooHigh` error:
90 fps for WebP and APNG, 50 fps for GIF (centisecond delays). The napi and WASM
`renderAnimation` bindings surface the error.

### Rename the animated encoders to `write_animated_*`

`encode_animated_gif`, `encode_animated_png`, and `encode_animated_webp` are
now `write_animated_gif`, `write_animated_png`, and `write_animated_webp`,
matching `write_image`. Signatures are unchanged.

## takumi-raster@0.1.0-rc.5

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

## takumi-raster@0.1.0-rc.4

### Rename the animated encoders to `write_animated_*`

`encode_animated_gif`, `encode_animated_png`, and `encode_animated_webp` are
now `write_animated_gif`, `write_animated_png`, and `write_animated_webp`,
matching `write_image`. Signatures are unchanged.

## takumi-raster@0.1.0-rc.3

### Clip backdrop-filter output by the node's mask and clip-path

The filtered backdrop painted across the whole border box even when the node
had a `mask` or `clip-path`, unlike browsers where the mask applies to the
filtered backdrop too. The backdrop composite is now attenuated by the node
mask, and a fully masked-out node skips the backdrop filter entirely.

## takumi-raster@0.1.0-beta.5

### Fix `path()` ignoring device-pixel-ratio

`offset-path: path()` and `clip-path: path()` used the authored SVG coordinates verbatim while every other basic shape crossed the dpr boundary through `to_px`. At `devicePixelRatio != 1` the path was mis-scaled by `1/dpr`. The coordinates are now scaled into device space like the other shapes.

## takumi-raster@0.1.0-beta.3

### Apply `fontFamilies` as the default font

Text without an explicit `font-family` ignored the render's `fontFamilies` (and
any fonts passed through it), always using the embedded fallback. The
`fontFamilies` stack is now the root default, so passed fonts render without a
per-node `font-family`.

## takumi-raster@0.1.0-beta.2

### Render text language-aware with the `lang` attribute

The `lang` attribute sets a node's language and inherits to its descendants; a
nested `lang` overrides, and an empty or invalid value clears it. The language
reaches the shaper as the locale, so the same code point draws its
language-specific glyph (Han unification across `ja` / `zh` / `ko`) and lines
break per language. Pass `lang` in the render options to set a default for the
whole tree.

## takumi-raster@0.1.0-beta.1

### Match browser fake-bold for synthesized weights

Synthesize bold only at the CSS bold threshold (weight >= 600), so a medium weight keeps its regular face instead of being faux-bolded. Scale the synthetic stroke with text size — `1/24` easing to `1/32` per Skia — instead of a constant fraction, so large text is no longer over-emboldened.

## takumi-raster@0.1.0-beta.0

### Rename render entry points and return a `Bitmap`

`measure_layout` becomes `measure`, `render_sequence_animation` becomes `render_animation`, and `ImageOutputFormat` becomes `OutputFormat`. `render` returns a `Bitmap` newtype instead of `image::RgbaImage`, and `write_image` takes `&Bitmap`.

### Split `takumi` into `takumi-core`, `takumi-raster`, and `takumi-svg` behind a re-export facade

### Minimize the public API

`takumi::prelude` exposes the stable data structures, entry-point functions sit at the crate root, the full backend crates move behind an `unstable` feature, and backend internals drop to `pub(crate)`.

### Rename the `raster` feature to `raster-backend`

This mirrors `svg-backend`, and `rayon` no longer enables it implicitly.

### Model image output quality per format

`ImageOutputFormat::Jpeg`/`WebP` carry a `Quality`, a new `WebPLossless` variant replaces lossless WebP (a `lossless` flag in the napi/wasm bindings), and `write_image` drops its quality argument.
