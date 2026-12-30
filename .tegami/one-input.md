---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
  takumi: minor
---

# Describe a document once for every output

`RenderOptions` now lives in `takumi-core`, and PNG, SVG, PDF and the paint tree all take it. Build it once and pass a clone to each output. Calls to `takumi::render`, `render_svg` and `measure` with a builder compile as before.

#### Migration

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
