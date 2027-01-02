## takumi-svg@0.11.0

### Render paged documents as one image per page

- Render paginated documents as one PNG, JPEG, WebP, or SVG per page with a `%d` (or zero-padded `%03d`) placeholder in `-o`, matching the PDF layout (`@page` rules, margin boxes, `--page`, `--margin`, `--pages`, `--header`, `--footer`, `--background`, `--dpr`, and `--quality`).

  ```sh
  takumi report.html -o page-%02d.png --dpr 2
  # writes page-01.png, page-02.png, ...
  ```

### PNG images encode almost three times as fast

On eight 1200x630 cards, encoding PNG takes 26 ms instead of 70 ms on one native core, and 24 ms instead of 41 ms in WebAssembly. Pixels stay the same and files are about 1% smaller. Animated PNGs that mix flat and detailed frames get up to 15% smaller. The bytes of PNG files change, also inside SVG output, and a GIF can list its colors in another order.

### Large pages render up to twice as fast from the CLI

`takumi` keeps the styles it computed while finding fonts and images, and lays out a page once for a PNG, JPEG, WebP, SVG, or `takumi paint`. A large page takes 0.9 s instead of 2.1 s. The output does not change.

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

## takumi-svg@0.10.0

### `text-box` trims the space above and below text

```jsx
<div style={{ padding: 16, textBox: "trim-both cap alphabetic" }}>Buy now</div>
```

With `textBox` on a button or a title, its text is measured from the cap height of the first line to the baseline of the last. Equal padding then looks equal above and below the label. `text-box-trim` and `text-box-edge` work on their own too.

## takumi-svg@0.9.0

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

## takumi-svg@0.8.0

### Detailed color fonts keep their colors

A PDF or SVG may now draw 67,108,864 path commands of color glyphs, four times as many as before. A PDF that used many different letters of a detailed color font, such as Bitcount Grid Single Ink, drew the later ones in the text color. Text that goes past a color glyph limit now reports a warning.

In the `takumi-core` crate, `ColorGlyph::record` takes the `Warnings` it reports to.

### Migration

```diff
-ColorGlyph::record(&font, location, glyph, &budget)
+let warnings = Warnings::empty();
+ColorGlyph::record(&font, location, glyph, &budget, &warnings)
```

## takumi-svg@0.7.0

### Animated text strokes stop at zero width

When an easing curve overshoots, Takumi now clamps negative `-webkit-text-stroke-width` values to `0px`.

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

### Emoji fonts take less memory

Fonts that store their emoji as pictures, such as Noto Color Emoji, keep each emoji at the size it is drawn instead of its full size. An emoji whose picture is damaged still draws its outline, in a PDF now in the color of the text.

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

### White space in SVG filter attributes survives

`renderSvg` wrote a tab or a line break in an attribute of a referenced filter as it is, and an XML reader turned it into a space. The output now writes them as character references, so the names of filter results stay the same.

### Generated images sit in the line like any other image

An image from `content: url()` lays out and paints as an `<img>` in the same place would.
`takumi-core` no longer has `ReplacedInlineBox`, `VisualInlineBox`, `InlineBoxKind`, `MeasuredInlineBox` or `PaintedInline::inline_boxes`.

Measuring a render no longer lists an absolutely positioned box among text a second time, with no size.

### The background of `<body>` covers the whole picture

The background of `<html>` now covers the whole image. If `<html>` has no background, Takumi uses the background of `<body>` unless either element has CSS containment. It used to stop at the element's box, so a `<body>` with a margin, rounded corners, or little content left the rest of the image transparent.

In a paged PDF it covers the area inside the margins of every page. A gradient or an image takes its size and position from the box of `<html>` and repeats from there.

Node trees and JSX without `<html>` or `<body>` render as before.

If you draw a scene with `takumi-core` yourself, handle the new `ChunkPart::Canvas`, which paints this background. `BoxPainter::of_canvas` prepares it.

### SVG output keeps only the filter attributes that draw something

For a `filter: url(data:image/svg+xml,…)`, `renderSvg` now writes the attributes that the filter reads. An `xlink:href` on `<feImage>` becomes `href`, which an XML reader accepts.

### A shared cache finds entries by 128-bit keys

A shared cache now finds images, stylesheets, fonts and glyphs by a longer key that each process makes for itself. For images and Tailwind classes it also compares the content it holds with the content you passed. Your output stays the same.

`FontResource::id()` now differs from one process to the next, so do not store it. When an optional font passed as bytes fails to load, the warning gives its size instead of an internal key.

## takumi-svg@0.6.2

### Every package ships its license

Each npm package now has a `LICENSE` file with the MIT and Apache 2.0 terms. The packages with a native binary or WebAssembly also list the crates inside, the Geist font and the code ported from other projects, each with its notice. The CLI downloads on GitHub hold the same list, and the crates on crates.io carry both license texts.

### Inset shadows follow `corner-shape`

An inset `box-shadow` on a box with `corner-shape: bevel`, `scoop` or another shape was cut with round corners. Its inner edge now has the shape of the box.

A mask that uses `mask-composite` or `mask-clip` no longer prepares its layers twice.

## takumi-svg@0.6.1

### Inline SVG with a filter now shows in SVG output

When SVG output embeds an inline `<svg>` as a `data:` image, the markup now declares its namespaces and is valid XML. Before, it had no `xmlns`, so browsers drew nothing.

## takumi-svg@0.6.0

### The Rust crates need Rust 1.101

The minimum was 1.91. Run `rustup update stable` before you upgrade. If you cannot, stay on the Takumi version you use now. The npm packages and the prebuilt CLI binaries need no Rust.

### Gradient borders made with `mask-composite` render

`mask-composite`, `-webkit-mask-composite`, `mask-clip`, and `mask-origin` now work, also inside the `mask` shorthand. Before, a gradient border drawn with two masks and `exclude` came out as a solid block.

## takumi-svg@0.5.0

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

### `graphemeImages` draws a grapheme as an image of your own

The new `graphemeImages` option maps a grapheme to the image drawn in its place, whatever the fonts draw. It takes the same shape as satori's option of that name, so satori code carries over. The `src` can be a URL, a `data:` URI, or SVG markup.

```tsx
await render(<div>Ship it 🚀</div>, {
  graphemeImages: { "🚀": "https://example.com/rocket.svg" },
});
```

The image draws one em tall and keeps its aspect ratio, with 0.1em of space before it, 0.05em after it, and its bottom 0.1em below the baseline. Shadows and `background-clip: text` take its alpha. In PDF, an SVG image casts no blurred `text-shadow`.

In Rust, the option builders take `grapheme_images`, a `GraphemeImages` collected from `(grapheme, src)` pairs.

## takumi-svg@0.4.0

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

### An `svg` element embedded in SVG output takes the host's color whenever it draws with it

In SVG output, an embedded `svg` element that draws with `currentColor` now carries the host's `color` on its root, so a viewer draws it as takumi does. Before, it got the color only when its markup spelled out `currentColor`.

### Migration

`SvgSource::source_with_current_color` is removed.

```diff
- let markup = source.source_with_current_color(color);
+ let markup = source.embedded_source(&host, viewport);
```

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

## takumi-svg@0.3.33

### Correct filter and backdrop clipping

Ancestor overflow clips and an element's `clip-path` and `mask-image` now apply after filtering, preserving source pixels for blur and drop shadows. Rounded mask images follow the border box, and raster backdrop filters respect opacity, ancestor clips, and nested effect isolation. In `takumi-core`, the paint property tree exposes separate effect stages and filter clip boundaries through `EffectNode::kind` and `ClipNode::kind`, and `PropertySink::pop_clip` receives the clip being removed.

## takumi-svg@0.3.32

### Draw SVG images in SVG output with the render's fonts

An `<img>` of an SVG is now written into SVG output as paths, so its `<text>` uses the fonts the render registered and matches the PNG output. It used to embed the original markup, which the viewer drew in its own fallback font. An SVG with a filter or an embedded bitmap is still embedded as before.

### Draw SVG backgrounds and masks in SVG output with the render's fonts

A `background-image` or `mask-image` of an SVG `url(...)` is now written into SVG output as paths, like an `<img>` of an SVG. Its `<text>` uses the fonts the render registered and matches the PNG output. A tile too large to rasterize is skipped, as in PNG output.

### Draw SVG images at the size they take up

An SVG in an `<img>`, a background, or an inline `<svg>` now lays out at the size it is drawn at, as in Chrome, instead of drawing at its own size and stretching. A `viewBox` keeps its `preserveAspectRatio` in a box of another shape, viewport units and percentages measure that box, and `object-fit: cover` crops the SVG instead of squeezing it. An SVG without a `viewBox` still stretches, as in Chrome.

### Isolate an SVG group with `isolation: isolate`

A `<g style="isolation: isolate">` inside an SVG image or inline `<svg>` now composites its content as one group, as in Chrome, so a descendant's `mix-blend-mode` blends only with what the group paints instead of with the page behind it.

### Draw an SVG's bitmaps and filtered groups in a PDF without rasterizing

takumi-pdf embeds the PNG, JPEG, and WebP images inside an SVG as PDF images, and draws an SVG group without its filter. A CSS color `filter` on an SVG `<img>` or `background-image` recolors the SVG instead of rasterizing it, and takumi-svg writes an SVG's bitmaps as `<image>` elements. `SvgOp::Image` and `SvgOp::PushFilter` replace `SvgOp::Raster`, `SvgSource::vector_ops` no longer takes a raster scale, and resvg's renderer moves behind the `svg-raster` feature, on by default.

## takumi-svg@0.3.27

### Stop clipping blurred shadows in SVG output

Blurred `box-shadow` and `text-shadow` no longer end in a hard-edged square. Each blur filter now covers the image plus the `3σ` the blur reaches, as Chrome does.

## takumi-svg@0.3.23

### Share computed styles between boxes

Boxes share the parts of their computed style they leave unchanged, as Chrome's do. An 11,000-row table takes about a quarter less memory.

`ComputedStyle` fields now sit in groups named after Blink's, each behind an `Rc`. `RenderContext::style` is an `Rc<ComputedStyle>`, and `RenderContextBuilder::style` still takes a `Box<ComputedStyle>`.

```rust
let width = style.box_data.width;
let color = style.inherited_data.color;

Rc::make_mut(&mut style.box_data).width = Size::default();
```

## takumi-svg@0.3.19

### Place an inset `box-shadow` in the padding box

An inset `box-shadow` was placed against the border box instead of the padding box. On a box with a border the shadow fell at the border's position, where the opaque border covered it. The shadow is now placed against the padding box and appears just inside the border.

## takumi-svg@0.3.12

### Stroke the span that asked for it

`-webkit-text-stroke` was read off the element holding the text, so a `span` setting it for itself came out unstroked, and a nested one turning it off still got the parent's outline. The stroke now travels with the text run, in every backend.

## takumi-svg@0.3.11

### Paint a background colour from one place

`PaintDevice` and `FillShape` let shared painting code drive a rasterizer, an SVG writer or a PDF writer.

### Paint a `border-area` background under the border

A `background-clip: border-area` fill painted over the border, or replaced its colour, depending on the backend. It now paints under it.

### Draw every border ring from the shared painter

The SVG backend draws its borders through the shared painter. A `double` border fills two rings instead of stroking two centerlines.

### Place replaced content from one place

`object-fit` and `object-position` place replaced content from one place. An `object-position` past 100% now clips to the content box.

### Emit a text decoration as one rect

A text decoration emits as one positioned `<rect>` instead of a `<rect>` inside a `<g transform>`.

### Skip the ink an underline runs through, in every backend

`text-decoration-skip-ink` breaks an underline where the glyph outlines cross it, in every backend. A gap inside a letter stays a gap.

### Shade a 3D border in every backend

`inset`, `outset`, `groove` and `ridge` borders now shade their sides in the SVG and PDF backends, as the raster backend already did.

### Paint the outline above the content

An `outline` painted under the box's own text and images, so a negative `outline-offset` disappeared behind them. CSS 2.1 Appendix E paints the outline last, and every backend now does.

### Paint an outline above the box's children

A box with a negative `outline-offset` drew its outline under its own children, so a ring dragged inside the box disappeared behind them. The outline now paints after everything the box contains.

## takumi-svg@0.3.6

### Fill side border corners in vector backends

With per-side border colors and rounded corners, the SVG and PDF backends left the corner arcs unpainted: side fills used straight-edged polygons that stop short of the curve. Sides now fill with the same contour-following polygons the raster backend uses.

## takumi-svg@0.3.2

### Replace `ResolvedGlyphPlacement` with `geometry::Placement`

`Placement` moves into `takumi_core::geometry` and takes over from `ResolvedGlyphPlacement`, which described the same four fields. `BuiltInlineLayout::resolved_glyphs` is now keyed to `Arc<ResolvedGlyph>`, so a glyph cache hit stops copying the outline commands.

## takumi-svg@0.3.0

### Unify decoded resources behind one budgeted cache

Decoded images had a byte budget, but each SVG kept up to 32 rasterized pixmaps outside it, and every render re-parsed its stylesheets from scratch. `ImageCache` is now `ResourceCache`: SVG sources, their rasterized pixmaps, and parsed stylesheets all weigh against the same budget as decoded images. The default budget drops from 64 MiB to 16 MiB and becomes configurable — `new Renderer({ cacheMaxBytes })` in the bindings, `ResourceCache::new(max_bytes)` in Rust, with `0` disabling caching. SVG rasters and parsed stylesheets now also survive across renders, so a server re-rendering the same template stops re-rasterizing and re-parsing per request. Rust callers: `RenderOptions.stylesheet` is now `Arc<StyleSheet>`; pass `sheet.into()`.

## takumi-svg@0.2.0

### Anchor element filter regions to the border box

An invisible rect keeps a filtered element's region from collapsing when nothing inside it paints, matching the raster backend for filter-driven overlays like `feTurbulence` grain.

### Support SVG filter references in `filter`

`filter` and `backdrop-filter` accept `url(data:image/svg+xml,...)` with inline `<filter>` markup, mixing freely with filter functions. The raster backend executes the graph through resvg; the SVG backend emits the markup verbatim.

### Deduplicate glyph outlines in SVG output

Glyph outlines land in `<defs>` once and repeat as `<use>` references, shrinking text-heavy documents by 30–75%.

## takumi-svg@0.1.6

### Decode bitmaps at draw size

Bitmaps loaded through `ImageCache` stay encoded until draw time, decode scaled to the box they are drawn into, and cache per content and target size. Adds `ImageSource::Encoded`; `get_or_decode` returns it instead of `Bitmap` for PNG/JPEG/WebP. `cache: "none"` keeps returning an eagerly decoded `Bitmap`.

## takumi-svg@0.1.4

### Fix `fontFamilies` order being ignored

`fontFamilies` only fed the fallback bucket, never the root style, so text
picked whichever registered font resolved first instead of the requested
order. `FontFamily`'s default is now empty instead of a generic `sans-serif`
token, so an empty root style falls through to the fallback bucket directly.

## takumi-svg@0.1.0

### Render backdrop-filter in the SVG backend

SVG has no native backdrop source, so the backdrop is the scene replayed up to
the element, run through an SVG `<filter>` chain, then clipped to the border
box and attenuated by the element's mask and clip-path. Adds
`ComputedStyle::has_shape_mask` and `Filter::is_drop_shadow`.

## takumi-svg@0.1.0-rc.3

### Render backdrop-filter in the SVG backend

SVG has no native backdrop source, so the backdrop is the scene replayed up to
the element, run through an SVG `<filter>` chain, then clipped to the border
box and attenuated by the element's mask and clip-path. Adds
`ComputedStyle::has_shape_mask` and `Filter::is_drop_shadow`.

## takumi-svg@0.1.0-beta.5

### Fix `path()` ignoring device-pixel-ratio

`offset-path: path()` and `clip-path: path()` used the authored SVG coordinates verbatim while every other basic shape crossed the dpr boundary through `to_px`. At `devicePixelRatio != 1` the path was mis-scaled by `1/dpr`. The coordinates are now scaled into device space like the other shapes.

## takumi-svg@0.1.0-beta.2

### Render text language-aware with the `lang` attribute

The `lang` attribute sets a node's language and inherits to its descendants; a
nested `lang` overrides, and an empty or invalid value clears it. The language
reaches the shaper as the locale, so the same code point draws its
language-specific glyph (Han unification across `ja` / `zh` / `ko`) and lines
break per language. Pass `lang` in the render options to set a default for the
whole tree.

## takumi-svg@0.1.0-beta.1

### Match browser fake-bold for synthesized weights

Synthesize bold only at the CSS bold threshold (weight >= 600), so a medium weight keeps its regular face instead of being faux-bolded. Scale the synthetic stroke with text size — `1/24` easing to `1/32` per Skia — instead of a constant fraction, so large text is no longer over-emboldened.

## takumi-svg@0.1.0-beta.0

### Stop resolving `currentColor` in SVG images against the host color
