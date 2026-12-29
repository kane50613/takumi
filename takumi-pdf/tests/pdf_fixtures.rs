//! PDF byte-golden fixtures.
//!
//! Every case renders twice (guarding against nondeterministic output) and
//! writes the result to `tests/fixtures-generated/<name>.pdf`. The goldens are
//! committed; CI's dirty-tree check catches drift, so a changed .pdf in `git
//! diff` is a real rendering change to review.

mod window_scenes;

use std::{
  collections::{HashMap, HashSet},
  fs, iter,
  path::Path,
  sync::Arc,
};
use takumi_core::diagnostics::Warnings;

use fdeflate::decompress_to_vec;
use takumi_core::{
  Fonts,
  html::{FromHtmlOptions, from_html},
  layout::{
    inline::GraphemeImages,
    node::{ImageData, ImageSourceInput, Node, NodeKind, RgbaImage},
  },
  resources::{
    cache::CacheOptions,
    font::{FontOverride, FontResource},
    image::{ImageCacheMode, ImageSource, to_data_url},
    image_buffer::ImageBuffer,
    unicode_range::{UnicodeRange, UnicodeRangeSet},
  },
  style::{
    BreakBetween, Color, ColorInput, Display, FlexDirection, FontSize, Length::*, LineHeight,
    ListStyleType, ObjectFit, Style, StyleDeclaration, StyleSheet,
  },
  viewport::Viewport,
};
use takumi_pdf::{
  Attachment, AttachmentRelationship, Band, MeasureOptions, PageBand, PageMargin, PageMargins,
  PageOptions, PageOverride, PageRange, PageRules, PdfDate, PdfError, PdfMetadata, PdfOptions,
  PdfStandard, Tagging, UncoveredText, XmpProperty, XmpSchema, measure, render,
};

fn latin_font() -> Fonts {
  let mut fonts = Fonts::default();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf"),
  )
  .expect("read latin font");

  fonts
    .register(FontResource::new(data))
    .expect("load latin font");
  fonts
}

fn fonts() -> Fonts {
  fonts_and_families().0
}

/// Archivo and Noto Sans TC, with the family each registers.
fn fonts_and_families() -> (Fonts, [String; 2]) {
  let mut fonts = Fonts::default();
  let families = [
    "../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf",
    "../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2",
  ]
  .map(|path| {
    let data = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).expect("read test font");
    let registered = fonts
      .register(FontResource::new(data))
      .expect("load test font");

    registered.first().expect("registered family").name.clone()
  });

  (fonts, families)
}

/// A4 with 36px margins, the bottom one as tall as the invoice footer needs.
fn invoice_page() -> PageOptions {
  PageOptions {
    margin: PageMargins {
      bottom: PageMargin::Auto,
      ..PageMargins::uniform(36.0)
    },
    ..PageOptions::A4
  }
}

fn html_fixture(name: &str) -> Node {
  let path = Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("fixtures")
    .join(name);
  let source = fs::read_to_string(path).expect("read html fixture");

  from_html(&source, FromHtmlOptions::default()).expect("parse html fixture")
}

/// Renders the case twice, asserts determinism, writes the golden, and
/// returns the bytes.
fn run_pdf_fixture(name: &str, build: impl Fn(&Fonts) -> PdfOptions<'_>) -> Vec<u8> {
  run_pdf_fixture_with(name, &fonts(), build)
}

/// Keeps the goldens off the crate version the real producer carries.
const FIXTURE_PRODUCER: &str = "takumi-pdf fixture";

fn pin_producer(options: &mut PdfOptions<'_>) {
  options
    .producer
    .get_or_insert_with(|| FIXTURE_PRODUCER.to_string());
}

/// Renders options the way [`run_pdf_fixture`] does, for the tests that compare
/// a golden against a second document.
fn render_pinned(mut options: PdfOptions<'_>) -> Vec<u8> {
  pin_producer(&mut options);
  render(options, &Warnings::empty()).expect("render pdf")
}

fn run_pdf_fixture_with(
  name: &str,
  fonts: &Fonts,
  build: impl Fn(&Fonts) -> PdfOptions<'_>,
) -> Vec<u8> {
  let mut once = build(fonts);
  let mut twice = build(fonts);

  pin_producer(&mut once);
  pin_producer(&mut twice);

  let first = render(once, &Warnings::empty()).expect("render pdf fixture");
  let second = render(twice, &Warnings::empty()).expect("render pdf fixture again");

  assert_eq!(first, second, "nondeterministic pdf output for {name}");
  assert!(first.starts_with(b"%PDF-"), "not a pdf: {name}");

  let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures-generated");

  fs::create_dir_all(&dir).expect("create golden directory");
  fs::write(dir.join(format!("{name}.pdf")), &first).expect("write pdf golden");
  first
}

fn text(content: &str, size: f32) -> Node {
  Node::text(content.to_string()).with_style(
    Style::default()
      .with(StyleDeclaration::color(ColorInput::from(Color([
        20, 20, 20, 255,
      ]))))
      .with(StyleDeclaration::font_size(FontSize::Length(Px(size)))),
  )
}

fn column(children: Vec<Node>) -> Node {
  Node::container(children).with_style(
    Style::default()
      .with(StyleDeclaration::display(Display::Flex))
      .with(StyleDeclaration::flex_direction(FlexDirection::Column))
      .with(StyleDeclaration::width(Percentage(100.0))),
  )
}

#[test]
fn text_basic() {
  run_pdf_fixture("text-basic", |fonts| {
    PdfOptions::builder()
      .node(
        Node::container([text("Hello PDF from Takumi", 32.0)]).with_style(
          Style::default()
            .with(StyleDeclaration::display(Display::Flex))
            .with(StyleDeclaration::width(Percentage(100.0)))
            .with(StyleDeclaration::height(Percentage(100.0)))
            .with(StyleDeclaration::background_color(ColorInput::from(Color(
              [235, 244, 255, 255],
            )))),
        ),
      )
      .viewport(Viewport::new((600, 300)))
      .fonts(fonts)
      .build()
  });
}

#[test]
fn media_print_applies_to_pdf_output() {
  const PRINTED: &str = ".card { background-color: rgb(20, 120, 60); }";

  let sheet = |css: &str| Arc::new(StyleSheet::parse(css).expect("parse stylesheet"));
  let card = || {
    Node::container([text("Hello print", 32.0)])
      .with_class_name("card")
      .with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::Flex))
          .with(StyleDeclaration::width(Percentage(100.0)))
          .with(StyleDeclaration::height(Percentage(100.0))),
      )
  };
  fn options(fonts: &Fonts, node: Node, sheet: Arc<StyleSheet>) -> PdfOptions<'_> {
    PdfOptions::builder()
      .node(node)
      .stylesheet(sheet)
      .viewport(Viewport::new((600, 300)))
      .fonts(fonts)
      .build()
  }

  let fonts = fonts();
  let printed = run_pdf_fixture_with("media-print", &fonts, |fonts| {
    options(
      fonts,
      card(),
      sheet(&format!("@media print {{ {PRINTED} }}")),
    )
  });

  assert_eq!(
    printed,
    render_pinned(options(&fonts, card(), sheet(PRINTED))),
    "`@media print` must apply to PDF output"
  );
  assert_ne!(
    printed,
    render_pinned(options(
      &fonts,
      card(),
      sheet(&format!("@media screen {{ {PRINTED} }}"))
    )),
    "`@media screen` must not apply to PDF output"
  );
}

#[test]
fn text_fallback_after_uncovered() {
  let mut fonts = Fonts::default();

  for path in [
    "../assets/fonts/geist/Geist[wght].woff2",
    "../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2",
    "../assets/fonts/noto-sans/noto-sans-devanagari-v30-devanagari-regular.woff2",
  ] {
    let data = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).expect("read test font");

    fonts
      .register(FontResource::new(data))
      .expect("load test font");
  }

  run_pdf_fixture_with("text-fallback-after-uncovered", &fonts, |fonts| {
    PdfOptions::builder()
      .node(column(vec![
        text("\u{20C1}\u{203B} first", 24.0),
        text("\u{203B}\u{20C1} last", 24.0),
        text("\u{915}\u{20C1}\u{4E2D} between scripts", 24.0),
        text(
          "\u{20C1}\u{20C2}\u{0378}\u{203B}\u{20C1}\u{3012} several",
          24.0,
        ),
      ]))
      .viewport(Viewport::new((420, 160)))
      .fonts(fonts)
      .uncovered_text(UncoveredText::Placeholder)
      .build()
  });
}

#[test]
fn text_ligatures() {
  run_pdf_fixture("text-ligatures", |fonts| {
    PdfOptions::builder()
      .node(
        Node::container([text("Difficult office traffic affix", 24.0)]).with_style(
          Style::default()
            .with(StyleDeclaration::display(Display::Flex))
            .with(StyleDeclaration::width(Percentage(100.0)))
            .with(StyleDeclaration::height(Percentage(100.0))),
        ),
      )
      .viewport(Viewport::new((600, 100)))
      .fonts(fonts)
      .build()
  });
}

/// Devanagari draws U+093F before the consonant it follows, so the glyphs of such a cluster
/// read its characters in their own order, under further CIDs where a glyph has two readings.
#[test]
fn text_reordered_clusters() {
  let mut fonts = latin_font();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../assets/fonts/noto-sans/noto-sans-devanagari-v30-devanagari-regular.woff2"),
  )
  .expect("read devanagari font");

  fonts
    .register(FontResource::new(data))
    .expect("load devanagari font");

  fn build(fonts: &Fonts) -> PdfOptions<'_> {
    PdfOptions::builder()
      .node(column(vec![
        text("हि कि", 24.0),
        text("हिन्दी किराया र्कि", 24.0),
      ]))
      .viewport(Viewport::new((600, 100)))
      .fonts(fonts)
      .build()
  }

  let pdf = run_pdf_fixture_with("text-reordered-clusters", &fonts, build);
  let haystack = inflated_text(&pdf);

  // The first glyphs shown are the sign and then the consonant, which read `ह` and `ि`.
  assert!(haystack.contains("<0001> <0939>\n<0002> <093F>"));

  // PDF/A-2u refuses a glyph without a Unicode mapping, so no CID is left without one.
  let mut unicode = build(&fonts);
  unicode.standard = PdfStandard::A2u;
  render_pinned(unicode);
}

/// The background of `<body>` covers the page area of every page, a gradient running on from page to
/// page.
#[test]
fn canvas_background_pages() {
  run_pdf_fixture("canvas-background-pages", |fonts| {
    let source = r##"<html><body style="margin: 20px; background: linear-gradient(#fde68a, #f472b6)">
      <div style="height: 160px; background: #ffffff">One</div>
      <div style="height: 160px; margin-top: 20px; background: #ffffff">Two</div>
      <div style="height: 60px; margin-top: 20px; background: #ffffff">Three</div>
    </body></html>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse canvas fixture"))
      .page(PageOptions {
        width: 300.0,
        height: 260.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// The background of `<body>` covers a single page past the box it belongs to.
#[test]
fn canvas_background_viewport() {
  run_pdf_fixture("canvas-background-viewport", |fonts| {
    let source = r##"<html><body style="margin: 20px; border-radius: 16px; background: #fdba74"><div style="height: 40px; background: #ffffff">One</div></body></html>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse canvas fixture"))
      .viewport(Viewport::new((300, 200)))
      .fonts(fonts)
      .build()
  });
}

/// An inline `<span>` with a background paints a rounded fragment under its
/// text, padding included.
#[test]
fn inline_span_background() {
  let pdf = run_pdf_fixture("inline-span-background", |fonts| {
    let source = r##"<div style="display: flex; flex-direction: column; row-gap: 10px; width: 100%; height: 100%; padding: 12px; background-color: #ffffff; font-size: 18px; color: #141414">
      <p style="margin: 0">Due <span style="background-color: #fee2e2; color: #991b1b; padding: 2px 8px; border-radius: 9999px">August 31</span> at noon.</p>
      <p style="margin: 0; width: 190px">Wraps: <span style="background-color: #dcfce7; padding: 2px 6px; border-radius: 6px">green badge text long enough to wrap</span> done.</p>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse badge fixture"))
      .viewport(Viewport::new((420, 200)))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert!(
    haystack.contains("0.9961 0.8863 0.8863 rg"),
    "the pill's background color is missing from the content stream"
  );
}

/// An inline `<span>`'s gradient lays over the strip its fragments make across lines, and a span
/// with `background-clip: text` shows its gradient through its glyphs.
#[test]
fn inline_span_background_image() {
  let pdf = run_pdf_fixture("inline-span-background-image", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 12px; background-color: #ffffff; font-size: 18px; line-height: 1.6; color: #141414">
      <div style="width: 220px">Ship <span style="padding: 0 6px; background-image: linear-gradient(90deg, #facc15, #ec4899)">a sliced gradient across lines</span> today</div>
      <div style="font-size: 32px; font-weight: 700">Make it <span style="background-image: linear-gradient(90deg, #6366f1, #ec4899); background-clip: text; color: transparent">shine</span></div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse gradient fixture"))
      .viewport(Viewport::new((420, 200)))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert!(
    haystack.matches(" scn").count() >= 2,
    "the span gradients are missing from the content stream"
  );

  let fonts = fonts();
  let clipped = render_pinned(
    PdfOptions::builder()
      .node(
        from_html(
          r##"<div style="font-size: 32px">Make it <span style="background-image: linear-gradient(90deg, #6366f1, #ec4899); background-clip: text; color: transparent">shine</span></div>"##,
          FromHtmlOptions::default(),
        )
        .expect("parse clip-text fixture"),
      )
      .viewport(Viewport::new((420, 100)))
      .fonts(&fonts)
      .build(),
  );

  assert!(
    inflated_text(&clipped).contains(" scn"),
    "the clip-text span's gradient does not fill its glyphs"
  );
}

/// Nested `background-clip: text` spans each show their background through their glyphs, outer
/// first, under an inner span's own background.
#[test]
fn inline_span_background_clip_text_nested() {
  run_pdf_fixture("inline-span-background-clip-text-nested", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 12px; background-color: #ffffff; font-size: 32px; font-weight: 700; color: #141414">
      <div><span style="background-image: linear-gradient(90deg, #2563eb, #db2777); background-clip: text; color: transparent">Base <span style="background-image: linear-gradient(180deg, transparent 50%, #facc15 50%); background-clip: text">over</span> <span style="background-clip: text">bare</span></span></div>
      <div><span style="background-image: linear-gradient(90deg, #16a34a, #0891b2); background-clip: text; color: transparent">Clip <span style="background-color: #fee2e2">boxed</span></span></div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse nested clip-text fixture"))
      .viewport(Viewport::new((420, 140)))
      .fonts(fonts)
      .build()
  });
}

/// A `background-clip: text` span shows its background through its decorations and its
/// `-webkit-text-stroke` too, whatever their colour.
#[test]
fn inline_span_background_clip_text_decoration() {
  run_pdf_fixture("inline-span-background-clip-text-decoration", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 12px; background-color: #ffffff; font-size: 32px; font-weight: 700; line-height: 1.5">
      <div><span style="background-image: linear-gradient(90deg, #2563eb, #db2777); background-clip: text; color: transparent; text-decoration: underline 4px">Underlined</span></div>
      <div><span style="background-image: linear-gradient(90deg, #16a34a, #0891b2); background-clip: text; color: transparent; text-decoration: line-through wavy 3px">Wavy strike</span></div>
      <div><span style="background-image: linear-gradient(90deg, #ea580c, #9333ea); background-clip: text; color: transparent; -webkit-text-stroke: 4px transparent">Stroked</span></div>
    </div>"##;

    PdfOptions::builder()
      .node(
        from_html(source, FromHtmlOptions::default()).expect("parse clip-text decoration fixture"),
      )
      .viewport(Viewport::new((420, 200)))
      .fonts(fonts)
      .build()
  });
}

/// A block with `background-clip: text` shows its background through the text of every box inside
/// it, under a child's own background, and before its text shadows.
#[test]
fn background_clip_text_descendants() {
  run_pdf_fixture("background-clip-text-descendants", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 12px; background-color: #ffffff; font-size: 28px; font-weight: 700; line-height: 1.4">
      <div style="background-image: linear-gradient(90deg, #2563eb, #db2777); background-clip: text; color: transparent; text-shadow: 2px 2px 0 rgba(15, 23, 42, 0.35)">
        <div>Nested block</div>
        <div><span style="display: inline-block; padding: 0 6px">Inline block</span> <span style="text-decoration: underline 3px">line</span></div>
        <div style="background-color: #fee2e2">Own background</div>
      </div>
    </div>"##;

    PdfOptions::builder()
      .node(
        from_html(source, FromHtmlOptions::default()).expect("parse clip-text descendants fixture"),
      )
      .viewport(Viewport::new((420, 200)))
      .fonts(fonts)
      .build()
  });
}

/// A `background-clip: text` block broken over pages shows its background through the text of every
/// page, also when its last fragment is shorter than the others.
#[test]
fn background_clip_text_over_pages() {
  run_pdf_fixture("background-clip-text-over-pages", |fonts| {
    let source = r##"<div style="font-size: 24px; font-weight: 700; line-height: 1.5; background-image: linear-gradient(#2563eb, #db2777); background-clip: text; color: transparent">
      <div>One</div><div>Two</div><div>Three</div><div>Four</div><div>Five</div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse clip-text pages fixture"))
      .page(PageOptions {
        width: 200.0,
        height: 130.0,
        margin: PageMargins::uniform(12.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// A `background-clip: text` block shows its background through the text of a box at zero opacity
/// or under a non-invertible transform, but not through a float in a layer of its own or an
/// out-of-flow box whose containing block is outside it.
#[test]
fn background_clip_text_reach() {
  run_pdf_fixture("background-clip-text-reach", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 12px; background-color: #ffffff; font-size: 28px; font-weight: 700; line-height: 1.4">
      <div style="background-image: linear-gradient(90deg, #2563eb, #db2777); background-clip: text; color: transparent">
        <div style="float: right">Float</div>
        <div style="float: right; opacity: 0.5">Layered</div>
        <div style="opacity: 0">Zero opacity</div>
        <div style="transform: scale(0)">Scale zero</div>
        <div style="position: absolute; left: 240px; top: 60px">Outside</div>
      </div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse clip-text reach fixture"))
      .viewport(Viewport::new((420, 200)))
      .fonts(fonts)
      .build()
  });
}

/// A `box-decoration-break: clone` span repeats its border and padding on every line it wraps
/// onto, and each line makes room for the repeated start edge.
#[test]
fn inline_span_box_decoration_break_clone() {
  run_pdf_fixture("inline-span-box-decoration-break-clone", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 12px; background-color: #ffffff; font-size: 18px; line-height: 2; color: #141414">
      <div style="width: 220px">Ship <span style="padding: 2px 10px; border: 3px solid #2563eb; border-radius: 8px; background-color: #dbeafe; box-decoration-break: clone">a cloned badge that wraps across lines</span> today</div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse clone fixture"))
      .viewport(Viewport::new((320, 160)))
      .fonts(fonts)
      .build()
  });
}

/// An inline `<span>` with a border strokes it on every line, without the sides the line wraps at.
#[test]
fn inline_span_border() {
  let pdf = run_pdf_fixture("inline-span-border", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 12px; background-color: #ffffff; font-size: 18px; line-height: 2; color: #141414">
      Due <span style="border: 2px solid #16a34a">August 31</span> at noon, <span style="border: 2px dashed #e11d48; padding: 0 4px; background-color: #fee2e2">a dashed border long enough to wrap</span> done.
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse border fixture"))
      .viewport(Viewport::new((320, 140)))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert!(
    haystack.contains("0.0863 0.6392 0.2902 rg") || haystack.contains("0.0863 0.6392 0.2902 RG"),
    "the solid border's color is missing from the content stream"
  );
}

#[test]
fn paged_lines() {
  run_pdf_fixture("paged-lines", |fonts| {
    let lines = (1..=40)
      .map(|i| text(&format!("Line {i} of the paginated report body"), 16.0))
      .collect();

    PdfOptions::builder()
      .node(column(lines))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(fonts)
      .build()
  });
}

#[test]
fn paged_footer_counters() {
  run_pdf_fixture("paged-footer", |fonts| {
    let rows = (1..=40).map(|i| text(&format!("Row {i}"), 16.0)).collect();

    PdfOptions::builder()
      .node(column(rows))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .footer(
        from_html(
          r#"<div style="display: flex; column-gap: 3px; font-size: 12px; color: #141414;">
            Page <span class="pageNumber"></span> of <span class="totalPages"></span>,
            page <span class="pageNumber muted trad-chinese-informal"></span> in Chinese,
            <span class="pageNumber lower-roman"></span> in roman
          </div>"#,
          FromHtmlOptions::default(),
        )
        .expect("parse footer fixture"),
      )
      .fonts(fonts)
      .build()
  });
}

/// `page_ranges` keeps pages 1 and 3 of a three-page report. The footer
/// counters keep their full-output numbers, so the two pages read
/// "Page 1 of 3" and "Page 3 of 3".
#[test]
fn paged_page_ranges() {
  fn document<'f>(fonts: &'f Fonts, ranges: Option<Vec<PageRange>>) -> PdfOptions<'f> {
    let rows = (1..=40).map(|i| text(&format!("Row {i}"), 16.0)).collect();
    let mut options = PdfOptions::builder()
      .node(column(rows))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .footer(
        from_html(
          r#"<div style="display: flex; column-gap: 3px; font-size: 12px; color: #141414;">Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
          FromHtmlOptions::default(),
        )
        .expect("parse footer fixture"),
      )
      .fonts(fonts)
      .build();

    options.page_ranges = ranges;
    options
  }
  let ranged = run_pdf_fixture("paged-page-ranges", |fonts| {
    document(
      fonts,
      Some(vec![
        PageRange::single(1),
        PageRange {
          from: Some(3),
          to: Some(3),
        },
      ]),
    )
  });
  let full = render_pinned(document(&fonts(), None));

  assert_eq!(
    page_count(&full),
    3,
    "the full report paginates to three pages"
  );
  assert_eq!(page_count(&ranged), 2, "the ranges keep two of them");
  assert_ne!(ranged, full);
}

/// An internal link whose target page is dropped loses its annotation, and an
/// outline entry on a dropped page loses its node.
#[test]
fn page_ranges_drop_destinations_to_dropped_pages() {
  let fonts = fonts();
  let source = r##"<div style="display: flex; flex-direction: column; width: 100%; font-size: 14px; color: #141414;">
    <a href="#alpha" style="display: flex;">see alpha</a>
    <h1 style="font-size: 18px; margin: 0;">First</h1>
    <div id="alpha" style="display: flex; break-before: page;"><h1 style="font-size: 18px; margin: 0;">Alpha</h1></div>
  </div>"##;
  let document = |ranges: Option<Vec<PageRange>>| {
    let mut options = PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse the doc"))
      .page(PageOptions {
        width: 320.0,
        height: 240.0,
        margin: PageMargins::uniform(24.0),
      })
      .outline(true)
      .tagged(Tagging::Off)
      .fonts(&fonts)
      .build();

    options.page_ranges = ranges;
    render(options, &Warnings::empty()).expect("render the doc")
  };
  let full = document(None);
  let first_only = document(Some(vec![PageRange::single(1)]));
  let links = |pdf: &[u8]| {
    String::from_utf8_lossy(pdf)
      .matches("/Subtype/Link")
      .count()
  };
  let titles = |pdf: &[u8]| String::from_utf8_lossy(pdf).matches("/Title").count();

  assert_eq!(links(&full), 1, "the full render annotates the link");
  assert_eq!(
    links(&first_only),
    0,
    "a link to a dropped page loses its annotation"
  );
  assert_eq!(titles(&full), 2, "the full outline lists both headings");
  assert_eq!(
    titles(&first_only),
    1,
    "the outline keeps only the heading on a kept page"
  );
}

#[test]
fn page_ranges_selecting_no_page_reject_the_render() {
  let fonts = fonts();
  let mut options = PdfOptions::builder()
    .node(column(vec![text("short", 16.0)]))
    .page(PageOptions::A4)
    .fonts(&fonts)
    .build();

  options.page_ranges = Some(vec![PageRange {
    from: Some(99),
    to: None,
  }]);
  assert!(matches!(
    render(options, &Warnings::empty()),
    Err(PdfError::PageRangesOutOfBounds(1))
  ));
}

/// A `<table>` from markup: element presets, group reordering, a declared
/// column width, and rows split across pages.
#[test]
fn paged_table() {
  run_pdf_fixture("paged-table", |fonts| {
    let rows: String = (1..=30)
      .map(|i| {
        format!(
          "<tr><td>Item {i}</td><td>Description of item {i}</td><td>{}</td></tr>",
          i * 3
        )
      })
      .collect();
    let html = format!(
      r#"<table style="width: 100%; font-size: 12px; color: #141414">
        <tfoot><tr><td colspan="2">Total</td><td>1395</td></tr></tfoot>
        <tbody>{rows}</tbody>
        <thead><tr style="background: #e2e8f0"><th>Name</th><th>Description</th><th style="width: 48px">Qty</th></tr></thead>
      </table>"#
    );

    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse table fixture"))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-break-3 §7: the legacy `page-break-*` names drive the same pagination
/// as `break-*`.
#[test]
fn legacy_page_break_properties_split_the_page() {
  run_pdf_fixture("legacy-page-break", |fonts| {
    let filler: String = (1..=8)
      .map(|i| format!("<p style=\"margin: 0\">line {i}</p>"))
      .collect();
    let html = format!(
      r#"<div style="font-size: 12px; color: #141414">
        <div style="page-break-after: always">first page</div>
        <div>{filler}</div>
        <div style="page-break-inside: avoid; background: #e2e8f0; padding: 8px">
          <p style="margin: 0">kept together</p>
          <p style="margin: 0">across the break</p>
          <p style="margin: 0">by page-break-inside</p>
        </div>
      </div>"#
    );

    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse legacy page breaks"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(20.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-break-3 §3.1: a sided break such as `recto` forces a page break, and
/// `avoid-page` keeps a box on one page as `avoid` does.
#[test]
fn sided_and_page_avoiding_breaks_split_the_page() {
  run_pdf_fixture("sided-avoid-page-breaks", |fonts| {
    let filler: String = (1..=8)
      .map(|i| format!("<p style=\"margin: 0\">line {i}</p>"))
      .collect();
    let html = format!(
      r#"<div style="font-size: 12px; color: #141414">
        <div>first page</div>
        <div style="break-before: recto">{filler}</div>
        <div style="break-inside: avoid-page; background: #e2e8f0; padding: 8px">
          <p style="margin: 0">kept together</p>
          <p style="margin: 0">across the break</p>
          <p style="margin: 0">by avoid-page</p>
        </div>
      </div>"#
    );

    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse sided page breaks"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(20.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-break-3 §4.1: an absolute box that starts past the page leaves its
/// `break-inside: avoid` containing block where it fits, and goes on alone.
#[test]
fn an_absolute_box_past_the_page_leaves_an_avoiding_box_in_place() {
  run_pdf_fixture("avoid-break-out-of-flow-overflow", |fonts| {
    let filler: String = (1..=5)
      .map(|i| format!("<p style=\"margin: 0\">line {i}</p>"))
      .collect();
    let html = format!(
      r#"<div style="font-size: 12px; color: #141414">
        {filler}
        <div style="position: relative; break-inside: avoid; background: #e2e8f0; padding: 8px">
          kept on the first page
          <div style="position: absolute; left: 0; bottom: -40px; color: #b91c1c">badge</div>
        </div>
      </div>"#
    );

    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse avoiding box"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(20.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// HTML §15.4.3: an `<img>` that represents nothing is still a replaced element, so a tall one
/// that does not fit moves to the next page whole, as Chromium prints it.
#[test]
fn an_img_without_a_source_moves_to_the_next_page_whole() {
  run_pdf_fixture("img-without-source-past-page", |fonts| {
    let html = r#"<div style="font-size: 12px; color: #141414">
      <div style="height: 60px">before the image</div>
      <img width="120" height="110" style="display: block; background: #93c5fd">
      <div>after the image</div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse image"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(10.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-break-3 §4.4: a flex row whose item margin runs past the page reaches that far, so the
/// container moves to the next page whole, as Chromium prints it.
#[test]
fn a_flex_row_whose_item_margin_runs_past_the_page_moves_to_the_next() {
  run_pdf_fixture("flex-item-margin-past-page", |fonts| {
    let html = r#"<div style="font-size: 12px; color: #141414">
      <div style="height: 40px">before the row</div>
      <div style="display: flex; gap: 8px; background: #e2e8f0">
        <div style="height: 80px; margin-bottom: 30px; background: #93c5fd">item</div>
        <div style="height: 50px; background: #fca5a5">short item</div>
      </div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse flex row"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(10.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-break-3 §3.1: a forced break after the last child of a flex item propagates out through
/// the item and its row, so the content after the container starts a new page, as Chromium prints.
#[test]
fn a_forced_break_after_a_flex_items_last_child_breaks_after_the_container() {
  run_pdf_fixture("flex-item-child-break-after", |fonts| {
    let html = r#"<div style="font-size: 12px; color: #141414">
      <div style="display: flex; gap: 8px">
        <div style="background: #e2e8f0">
          <div>first item</div>
          <div style="break-after: page">ends with a forced break</div>
        </div>
        <div style="background: #fde68a">second item</div>
      </div>
      <div>after the row, on the next page</div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse flex row"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(10.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-break-3 §3.1: a forced break after a table row inside a flex item propagates out through
/// the table and the item, so the content after the container starts a new page, as Chromium
/// prints it.
#[test]
fn a_forced_break_after_a_table_row_in_a_flex_item_breaks_after_the_container() {
  run_pdf_fixture("flex-item-table-row-break-after", |fonts| {
    let html = r#"<div style="font-size: 12px; color: #141414">
      <div style="display: flex">
        <table style="border-collapse: collapse">
          <tr><td style="background: #e2e8f0">first row</td></tr>
          <tr style="break-after: page"><td style="background: #fde68a">last row</td></tr>
        </table>
      </div>
      <div>after the table, on the next page</div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse table"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(10.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-flexbox-1 §4: `float` does not apply to a flex item, so a floated item lays out and breaks
/// as any other item, and its `break-after: page` starts a new page, as Chromium prints it.
#[test]
fn a_floated_flex_item_breaks_after_as_any_other_item() {
  run_pdf_fixture("floated-flex-item-break-after", |fonts| {
    let html = r#"<div style="font-size: 12px; color: #141414">
      <div style="display: flex; flex-direction: column; background: #e2e8f0">
        <div style="float: left; width: 120px; background: #93c5fd; break-after: page">floated item</div>
        <div style="background: #fde68a">next item, on the next page</div>
      </div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse flex column"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(10.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-break-3 §3.1: a forced break after a box applies once, where its content ends, even when an
/// absolute box inside it runs on past the page, so the float after it starts the next page, as
/// Chromium prints it.
#[test]
fn a_forced_break_after_a_box_whose_absolute_child_runs_on_applies_once() {
  run_pdf_fixture("break-after-with-running-absolute", |fonts| {
    let html = r#"<div style="font-size: 12px; color: #141414">
      <div style="height: 80px">before the box</div>
      <div style="position: relative; break-after: page; background: #e2e8f0">
        the box
        <div style="position: absolute; top: 110px; background: #fca5a5">absolute, next page</div>
      </div>
      <div style="float: left; background: #93c5fd">float after the box, next page</div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse box"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(10.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// A box at the top of a page that overflows it moves the content after it below the overflow on
/// the next page. No spec defines this: Blink's `BlockLayoutAlgorithm::ComputeChildData` offsets
/// the outermost box whose break token records monolithic overflow.
#[test]
fn content_after_a_box_overflowing_the_first_page_starts_below_the_overflow() {
  run_pdf_fixture("root-monolithic-overflow", |fonts| {
    let html = r#"<div style="font-size: 12px; color: #141414">
      <div style="display: flex; background: #e2e8f0">
        <div style="margin: 20px 0 30px; background: #93c5fd; width: 140px; height: 110px">
          item whose margin runs past the page
        </div>
      </div>
      <div style="background: #fde68a">after the overflow</div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse flex row"))
      .page(PageOptions {
        width: 300.0,
        height: 160.0,
        margin: PageMargins::uniform(10.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// CSS 2.2 §17.6.2: a collapsing table paints one border per shared line, the
/// wider one takes the intersection, and `hidden` clears the line. Each
/// segment of a line resolves on its own, so the 4px border under one column
/// stops where the column ends, above the cell spanning both.
#[test]
fn a_collapsing_table_paints_one_border_per_line() {
  run_pdf_fixture("collapsed-table", |fonts| {
    let cell = "border: 1px solid #94a3b8; padding: 4px 8px";
    let html = format!(
      r#"<div style="font-size: 12px; color: #141414; display: flex; flex-direction: column; gap: 16px">
        <table style="border-collapse: collapse">
          <thead><tr><th style="{cell}; border-bottom-width: 3px; background: #e2e8f0">Name</th><th style="{cell}; border-bottom-width: 3px; background: #e2e8f0">Qty</th></tr></thead>
          <tbody>
            <tr><td style="{cell}">alpha</td><td style="{cell}">1</td></tr>
            <tr style="border-top: 2px solid #dc2626"><td style="{cell}">beta</td><td style="{cell}">2</td></tr>
          </tbody>
        </table>
        <table style="border-collapse: collapse; border: 4px solid #2563eb">
          <tr><td style="{cell}" colspan="2">spans both columns</td><td style="{cell}" rowspan="2">tall</td></tr>
          <tr><td style="{cell}">left</td><td style="{cell}; border-right-style: hidden">right</td></tr>
        </table>
        <table style="border-collapse: collapse">
          <tr><td style="{cell}; border-bottom: 4px solid #dc2626">thick</td><td style="{cell}">thin</td></tr>
          <tr><td style="{cell}" colspan="2">one winner spans both segments</td></tr>
        </table>
      </div>"#
    );

    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse collapsed table"))
      .page(PageOptions {
        width: 300.0,
        height: 320.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-backgrounds-3 §border-style: each side paints its own style, so a
/// dashed or dotted side keeps its pattern beside sides of other styles.
#[test]
fn mixed_border_sides_keep_their_styles() {
  run_pdf_fixture("border-mixed-sides", |fonts| {
    let html = r#"<div style="display: flex; gap: 24px">
      <div style="width: 140px; height: 90px; border-width: 8px; border-style: dashed dotted solid double; border-color: #dc2626 #2563eb #16a34a #9333ea"></div>
      <div style="width: 140px; height: 90px; border-width: 10px; border-style: dotted solid dashed groove; border-color: #0f172a #f59e0b #0f172a #64748b; border-radius: 24px"></div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse mixed borders"))
      .page(PageOptions {
        width: 420.0,
        height: 170.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// css-tables-3 §repeated-headers: every page that starts inside the table's
/// body paints the header rows again.
#[test]
fn a_table_header_repeats_on_every_page() {
  let fonts = fonts();
  let table = |thead_style: &str| {
    let rows: String = (1..=30)
      .map(|i| format!("<tr><td>Item {i}</td><td>{}</td></tr>", i * 3))
      .collect();
    let html = format!(
      r#"<table style="width: 100%; font-size: 12px; color: #141414">
        <thead{thead_style}><tr><th>Name</th><th>Qty</th></tr></thead>
        <tbody>{rows}</tbody>
      </table>"#
    );

    render(
      PdfOptions::builder()
        .node(from_html(&html, FromHtmlOptions::default()).expect("parse table"))
        .page(PageOptions {
          width: 400.0,
          height: 300.0,
          margin: PageMargins::uniform(24.0),
        })
        .tagged(Tagging::Off)
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    )
    .expect("render table")
  };
  let repeating = table("");
  // A `table-row-group` header is not a header group, so nothing repeats.
  let plain = table(r#" style="display: table-row-group""#);
  let pages = page_count(&repeating);

  assert!(pages > 1, "the table did not paginate");
  assert_eq!(
    text_show_operators(&repeating),
    text_show_operators(&plain) + 2 * (pages - 1),
    "each continuation page repeats the two header cells"
  );
}

/// The replay clips to the table, so content beside it in the header's band
/// of the page stays on the page it belongs to.
#[test]
fn content_beside_a_table_does_not_replay_with_its_header() {
  let fonts = fonts();
  let table = |beside: &str| {
    let rows: String = (1..=30)
      .map(|i| format!("<tr><td>Item {i}</td><td>{}</td></tr>", i * 3))
      .collect();
    let html = format!(
      r#"<div style="display: flex; font-size: 12px; color: #141414">
        <table style="width: 280px">
          <thead><tr><th>Name</th><th>Qty</th></tr></thead>
          <tbody>{rows}</tbody>
        </table>
        {beside}
      </div>"#
    );

    render(
      PdfOptions::builder()
        .node(from_html(&html, FromHtmlOptions::default()).expect("parse table"))
        .page(PageOptions {
          width: 400.0,
          height: 300.0,
          margin: PageMargins::uniform(24.0),
        })
        .tagged(Tagging::Off)
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    )
    .expect("render table")
  };
  let with_sidebar = table("<div>Beside</div>");
  let plain = table("");

  assert_eq!(
    text_show_operators(&with_sidebar),
    text_show_operators(&plain) + 1,
    "the sidebar replayed with the table header"
  );
}

/// A cell's tagged `RowSpan` stops where its row group ends, as its layout
/// does, so `rowspan="0"` in a one-row header spans no further.
#[test]
fn a_tagged_rowspan_stays_in_its_row_group() {
  let fonts = fonts();
  let html = r#"<table>
    <thead><tr><th rowspan="0">Name</th><th>Qty</th></tr></thead>
    <tbody><tr><td>Item</td><td>3</td></tr><tr><td rowspan="5">Last</td><td>4</td></tr></tbody>
  </table>"#;
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse table"))
      .page(PageOptions::A4)
      .tagged(Tagging::On)
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render table");

  assert!(
    !inflated_text(&pdf).contains("/RowSpan"),
    "a row span reached past its row group"
  );
}

/// A header cell's rowspan ends with its row group, as HTML's table model
/// clips it, so the header still repeats.
#[test]
fn a_header_rowspan_stays_in_its_row_group() {
  let fonts = fonts();
  let table = |rowspan: &str| {
    let rows: String = (1..=30)
      .map(|i| format!("<tr><td>Item {i}</td><td>{}</td></tr>", i * 3))
      .collect();
    let html = format!(
      r#"<table style="width: 100%; font-size: 12px; color: #141414">
        <thead><tr><th{rowspan}>Name</th><th>Qty</th></tr></thead>
        <tbody>{rows}</tbody>
      </table>"#
    );

    render(
      PdfOptions::builder()
        .node(from_html(&html, FromHtmlOptions::default()).expect("parse table"))
        .page(PageOptions {
          width: 400.0,
          height: 300.0,
          margin: PageMargins::uniform(24.0),
        })
        .tagged(Tagging::Off)
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    )
    .expect("render table")
  };

  assert_eq!(
    text_show_operators(&table(r#" rowspan="2""#)),
    text_show_operators(&table("")),
    "a header rowspan reached into the body"
  );
}

/// A top caption sits between the table edge and the header rows; only the
/// header rows repeat.
#[test]
fn a_top_caption_does_not_repeat_with_the_header() {
  let fonts = fonts();
  let table = |caption: &str| {
    let rows: String = (1..=30)
      .map(|i| format!("<tr><td>Item {i}</td><td>{}</td></tr>", i * 3))
      .collect();
    let html = format!(
      r#"<table style="width: 100%; font-size: 12px; color: #141414">
        {caption}
        <thead><tr><th>Name</th><th>Qty</th></tr></thead>
        <tbody>{rows}</tbody>
      </table>"#
    );

    render(
      PdfOptions::builder()
        .node(from_html(&html, FromHtmlOptions::default()).expect("parse table"))
        .page(PageOptions {
          width: 400.0,
          height: 300.0,
          margin: PageMargins::uniform(24.0),
        })
        .tagged(Tagging::Off)
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    )
    .expect("render table")
  };
  let with_caption = table("<caption>Inventory</caption>");
  let plain = table("");

  assert_eq!(
    text_show_operators(&with_caption),
    text_show_operators(&plain) + 1,
    "the caption repeated with the header"
  );
}

/// A replayed header is an artifact: the occurrence where the table begins
/// carries the tags, and a second marked occurrence would double the reading
/// order.
#[test]
fn a_repeated_table_header_replays_as_an_artifact() {
  let rows: String = (1..=30)
    .map(|i| format!("<tr><td>Item {i}</td><td>{}</td></tr>", i * 3))
    .collect();
  let html = format!(
    r#"<table style="width: 100%; font-size: 12px; color: #141414">
      <thead><tr><th>Name</th><th>Qty</th></tr></thead>
      <tbody>{rows}</tbody>
    </table>"#
  );
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse table"))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .tagged(Tagging::On)
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("render tagged table");

  let haystack = inflated_text(&pdf);

  assert!(
    haystack.contains("/Artifact"),
    "the replayed header is not marked as an artifact"
  );
  // ISO 14289-2:2024 §8.2.2: a table spanning pages is one Table element.
  assert_eq!(
    haystack.matches("/S/Table").count(),
    1,
    "the page-spanning table split into multiple Table elements"
  );
}

/// An image on a repeated header's line stays inside the artifact: only the page where the table
/// begins marks it as the header's `Figure`.
#[test]
fn an_image_in_a_repeated_table_header_is_tagged_once() {
  let rows: String = (1..=30)
    .map(|i| format!("<tr><td>Item {i}</td><td>{}</td></tr>", i * 3))
    .collect();
  let html = format!(
    r#"<table style="width: 100%; font-size: 12px; color: #141414">
      <thead><tr><th>Name <img src="pixel" alt="logo" style="width: 8px; height: 8px" /></th><th>Qty</th></tr></thead>
      <tbody>{rows}</tbody>
    </table>"#
  );
  let buffer = ImageBuffer::from_rgba_bytes(vec![128; 4 * 4 * 4], 4, 4).expect("image buffer");
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse table"))
      .images(HashMap::from([(
        "pixel".into(),
        ImageSource::Bitmap(Arc::new(buffer)),
      )]))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .tagged(Tagging::On)
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("render tagged table");

  // An image drawn after a `BDC` sits in tagged content, after a `BMC` in the artifact.
  let (tagged_images, _) = content_lines(&pdf).fold((0, false), |(count, in_tagged), line| {
    let in_tagged = if find(&line, b"BDC").is_some() {
      true
    } else {
      in_tagged && find(&line, b"BMC").is_none()
    };

    (
      count + usize::from(in_tagged && line.ends_with(b" Do")),
      in_tagged,
    )
  });

  assert!(page_count(&pdf) > 1, "the table did not paginate");
  assert_eq!(tagged_images, 1, "a repeated header tagged its image again");
}

/// A footer narrow enough that three-digit counters wrap it to a second line.
/// The band re-measures with the real page count, so the `auto` margin
/// reserves one line, not a wrapped stand-in's two.
#[test]
fn band_measures_with_the_real_page_count() {
  run_pdf_fixture("paged-band-remeasure", |fonts| {
    let rows = (1..=12).map(|i| text(&format!("Row {i}"), 16.0)).collect();

    PdfOptions::builder()
      .node(column(rows))
      .page(PageOptions {
        width: 320.0,
        height: 240.0,
        margin: PageMargins::default(),
      })
      .footer(
        from_html(
          r#"<div style="width: 90px; font-size: 14px;">Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
          FromHtmlOptions::default(),
        )
        .expect("parse footer fixture"),
      )
      .fonts(fonts)
      .build()
  });
}

/// Guards `widows` / `orphans`: the default 2/2 minimums must move a line
/// across the page cut that minimums of 1/1 leave in place.
#[test]
fn paged_widow_orphan_control() {
  use takumi_core::style::MinLines;

  let fonts = fonts();
  let document = |relaxed: bool| {
    let rows: Vec<Node> = (1..=12).map(|i| text(&format!("Row {i}"), 16.0)).collect();
    let paragraph = Node::text(
      "The closing paragraph runs long enough to wrap into several lines \
       and straddle the page boundary, which is exactly where the widow \
       and orphan minimums earn their keep in a paginated report."
        .to_string(),
    )
    .with_style(
      Style::default()
        .with(StyleDeclaration::color(ColorInput::from(Color([
          20, 20, 20, 255,
        ]))))
        .with(StyleDeclaration::font_size(FontSize::Length(Px(16.0))))
        .with(StyleDeclaration::line_height(LineHeight::Unitless(1.8))),
    );
    let mut children = rows;

    children.push(paragraph);
    let root = column(children);

    if relaxed {
      // Inherited minimums of one restore the unconstrained cut.
      root.with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::Flex))
          .with(StyleDeclaration::flex_direction(FlexDirection::Column))
          .with(StyleDeclaration::width(Percentage(100.0)))
          .with(StyleDeclaration::widows(MinLines::from(1)))
          .with(StyleDeclaration::orphans(MinLines::from(1))),
      )
    } else {
      root
    }
  };
  fn page() -> PageOptions {
    PageOptions {
      width: 400.0,
      height: 300.0,
      margin: PageMargins::uniform(20.0),
    }
  }
  let strict = run_pdf_fixture_with("paged-widows-orphans", &fonts, |fonts| {
    PdfOptions::builder()
      .node(document(false))
      .page(page())
      .fonts(fonts)
      .build()
  });
  let relaxed = render(
    PdfOptions::builder()
      .node(document(true))
      .page(page())
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render relaxed variant");

  assert_ne!(
    strict, relaxed,
    "default widow/orphan minimums did not move any line across the cut"
  );
}

/// A page writes only the clips and groups of the boxes it shows, not empty
/// ones for every box on the other pages.
#[test]
fn a_page_skips_the_clips_of_other_pages() {
  const BOXES: usize = 12;

  let boxes = r#"<div style="overflow:hidden;height:40px;margin-bottom:10px;break-inside:avoid;border:1px solid #888"><div style="opacity:0.5">clipped</div></div>"#
    .repeat(BOXES);
  let pdf = run_pdf_fixture("paged-offpage-clips", |fonts| {
    PdfOptions::builder()
      .node(from_html(&boxes, FromHtmlOptions::default()).expect("parse boxes"))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(20.0),
      })
      .fonts(fonts)
      .build()
  });
  let clips = content_lines(&pdf)
    .filter(|line| line == b"W" || line == b"W*")
    .count();

  assert!(page_count(&pdf) > 1);
  // One clip per page window, and a box's two clips on its own page only.
  assert_eq!(clips, page_count(&pdf) + 2 * BOXES);
}

/// A paragraph taller than a page starts on the first page below its margin:
/// its line boxes meet edge to edge, so a cut between two of them moves
/// neither.
#[test]
fn a_long_paragraph_starts_on_the_first_page() {
  let doc = format!("<p>{}</p>", "Lorem ipsum dolor sit amet. ".repeat(200));
  let pdf = render_pinned(
    PdfOptions::builder()
      .node(from_html(&doc, FromHtmlOptions::default()).expect("parse paragraph"))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(20.0),
      })
      .fonts(&fonts())
      .build(),
  );

  // Page content is ASCII, unlike the embedded font that can spell `]TJ` too.
  let pages_with_text = content_streams(&pdf)
    .iter()
    .filter(|stream| stream.is_ascii() && find(stream, b"]TJ").is_some())
    .count();

  assert!(page_count(&pdf) > 1);
  assert_eq!(pages_with_text, page_count(&pdf), "a page is blank");
}

#[test]
fn paged_breaks() {
  run_pdf_fixture("paged-breaks", |fonts| {
    let section = |title: &str| {
      column(
        (1..=3)
          .map(|i| text(&format!("{title} row {i}"), 14.0))
          .collect(),
      )
      .with_style(
        Style::default()
          .with(StyleDeclaration::display(Display::Flex))
          .with(StyleDeclaration::flex_direction(FlexDirection::Column))
          .with(StyleDeclaration::break_before(BreakBetween::Page)),
      )
    };

    PdfOptions::builder()
      .node(column(vec![section("Alpha"), section("Beta")]))
      .page(PageOptions {
        width: 400.0,
        height: 400.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// The anonymous box a text child lays out in used to copy `break-after` from
/// its parent, cutting a second time at the parent's content edge and leaving
/// the padding below it on a page of its own.
#[test]
fn break_after_a_padded_box_cuts_once() {
  let fonts = fonts();
  let source = r#"<div style="display: flex; flex-direction: column;">
    <div style="display: flex; padding-bottom: 64px; break-after: page;">One</div>
    <div style="display: flex;">Two</div>
  </div>"#;
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse the doc"))
      .page(PageOptions::A4)
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the doc");

  assert_eq!(
    String::from_utf8_lossy(&pdf).matches("/Count 2").count(),
    1,
    "expected the break to cut once"
  );
}

fn page_count(pdf: &[u8]) -> usize {
  let text = String::from_utf8_lossy(pdf);
  let start = text.find("/Type/Pages/Count ").expect("a page tree") + "/Type/Pages/Count ".len();
  let digits: String = text[start..]
    .chars()
    .take_while(char::is_ascii_digit)
    .collect();

  digits.parse().expect("a page count")
}

/// The second keep already opens page 2 with the list's spacing consumed at
/// the boundary, so a forced break on it must not open a page between the two.
#[test]
fn a_forced_break_on_a_node_that_opens_a_page_adds_no_empty_page() {
  let fonts = fonts();
  let page = || PageOptions {
    width: 400.0,
    height: 300.0,
    margin: PageMargins::uniform(20.0),
  };
  let document = |spacer: u32, list: &str, first: &str, second: &str| {
    format!(
      r#"<div style="display: flex; flex-direction: column;">
        <div style="height: {spacer}px; width: 100px;"><span style="font-size: 10px;">A</span></div>
        <div style="display: flex; flex-direction: column; {list}">
          <div style="display: flex; flex-direction: column; break-inside: avoid; {first}"><span style="font-size: 10px; line-height: 1.4;">B1</span></div>
          <div style="display: flex; flex-direction: column; break-inside: avoid; {second}"><span style="font-size: 10px; line-height: 1.4;">B2</span></div>
        </div>
      </div>"#
    )
  };
  let render_with = |source: &str| {
    render(
      PdfOptions::builder()
        .node(from_html(source, FromHtmlOptions::default()).expect("parse the doc"))
        .page(page())
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    )
    .expect("render the doc")
  };
  let plain = render_with(&document(235, "gap: 16px;", "", ""));

  assert_eq!(
    page_count(&plain),
    2,
    "the second keep opens page 2 on its own"
  );

  for (list, second) in [
    ("gap: 16px;", "break-before: page;"),
    ("", "margin-top: 16px; break-before: page;"),
  ] {
    let forced = render_with(&document(235, list, "", second));

    assert_eq!(
      page_count(&forced),
      2,
      "a forced break at the top of page 2 opened an empty page ({list} {second})"
    );
  }
  // Blink's column flex counts the list's padding as separation from its first item, so the
  // forced break before that item leaves the padding alone on page 2.
  assert_eq!(
    page_count(&render_with(&document(
      245,
      "padding-top: 16px;",
      "break-before: page;",
      ""
    ))),
    3,
    "a forced break after the list's padding did not break"
  );
}

/// A forced break before the first item of a nested flex row reaches the row of the flex
/// container around it, so the whole nested container moves to the next page, as in Blink.
#[test]
fn a_forced_break_in_a_nested_flex_row_moves_the_row() {
  let fonts = fonts();
  let pdf = run_pdf_fixture_with("paged-nested-flex-forced-break", &fonts, |fonts| {
    a4_options(
      r#"<div style="display: flex; flex-wrap: wrap; font-size: 18px;">
        <div style="display: flex; flex-wrap: wrap; width: 100%;">
          <div style="width: 50%;">One</div><div style="width: 50%;">Two</div>
        </div>
        <div style="display: flex; flex-wrap: wrap; width: 100%;">
          <div style="width: 50%; break-before: page;">Three</div><div style="width: 50%;">Four</div>
        </div>
      </div>"#,
      fonts,
    )
  });
  // Page content is ASCII, unlike the embedded font that can spell `TJ` too.
  let text_runs: Vec<usize> = content_streams(&pdf)
    .iter()
    .filter(|stream| stream.is_ascii())
    .map(|stream| {
      stream
        .split(|&byte| byte == b'\n')
        .filter(|line| line.ends_with(b"TJ") || line.ends_with(b"Tj"))
        .count()
    })
    .filter(|&runs| runs > 0)
    .collect();

  assert_eq!(page_count(&pdf), 2);
  assert_eq!(
    text_runs,
    [2, 2],
    "the second nested row did not move to page 2"
  );
}

/// A flex gap that meets a page break is left out, so the item after it starts the next page, as
/// in Chromium's print.
#[test]
fn a_flex_gap_at_a_page_break_is_left_out() {
  const CSS: &str = "
    @page { size: A4; margin: 0 }
    main { display: flex; flex-direction: column; gap: 40px; font-size: 16px }
    section { height: 100px; background: #ddd }
    .break { break-before: page }
  ";
  let html = r#"<html><body style="margin: 0"><main>
    <section>A</section><section class="break">B</section><section>C</section>
  </main></body></html>"#;
  let pdf = run_pdf_fixture("paged-flex-gap-at-break", |fonts| {
    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse the document"))
      .stylesheet(Arc::new(
        StyleSheet::parse(CSS).expect("parse the stylesheet"),
      ))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });

  assert_eq!(page_count(&pdf), 2);
}

#[test]
fn forced_breaks_beside_spacing_break_as_blink_separates_them() {
  let fonts = fonts();
  let render_with =
    |source: &str| render(a4_options(source, &fonts), &Warnings::empty()).expect("render the doc");
  let leading = render_with(
    r#"<div style="display: flex; flex-direction: column;">
      <div style="display: flex; margin-top: 16px; break-before: page;">One</div>
    </div>"#,
  );
  let trailing = render_with(
    r#"<div style="display: flex; flex-direction: column; padding-bottom: 16px;">
      <div style="display: flex; break-after: page;">One</div>
    </div>"#,
  );
  let doubled = render_with(
    r#"<div style="display: flex; flex-direction: column;">
      <div style="display: flex; break-after: page;">One</div>
      <div style="display: flex; margin-top: 16px; break-before: page;">Two</div>
    </div>"#,
  );

  // The item's margin separates it from the start of its column flex container, so Blink honors
  // the break and leaves the margin alone on page 1.
  assert_eq!(
    page_count(&leading),
    2,
    "a break after the item's margin did not break"
  );
  assert_eq!(
    page_count(&trailing),
    1,
    "a trailing break opened an empty page"
  );
  assert_eq!(
    page_count(&doubled),
    2,
    "adjacent breaks opened an empty page"
  );
}

/// The block-end padding is unbreakable, so padding that does not fit the page goes to the next,
/// as Blink's `FinishFragmentation` breaks before it.
#[test]
fn trailing_padding_past_the_page_end_goes_to_the_next_page() {
  let fonts = fonts();
  let page = PageOptions {
    width: 400.0,
    height: 300.0,
    margin: PageMargins::uniform(20.0),
  };
  let pdf = render(
    PdfOptions::builder()
      .node(
        from_html(
          r#"<div style="display: flex; flex-direction: column; padding-bottom: 40px;">
            <div style="height: 240px;"><span style="font-size: 10px;">A</span></div>
          </div>"#,
          FromHtmlOptions::default(),
        )
        .expect("parse the doc"),
      )
      .page(page)
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the doc");

  assert_eq!(page_count(&pdf), 2, "the trailing padding stayed on page 1");
}

/// A table of contents whose entries carry `targetPageNumber` hooks. Each
/// section is forced onto its own page, so the entries have to read 2, 3 and 4.
fn toc_document(cells: [&str; 3]) -> String {
  let entry = |id: &str, title: &str, cell: &str| {
    format!(
      r##"<a href="#{id}" style="display: flex; column-gap: 4px;"><span>{title}</span>{cell}</a>"##
    )
  };
  let section = |id: &str, title: &str| {
    format!(
      r##"<div id="{id}" style="display: flex; flex-direction: column; break-before: page; font-size: 18px;">{title}</div>"##
    )
  };

  format!(
    r##"<div style="display: flex; flex-direction: column; width: 100%; font-size: 14px; color: #141414;">
      <div style="display: flex; flex-direction: column;">{}{}{}</div>
      {}{}{}
    </div>"##,
    entry("alpha", "Alpha", cells[0]),
    entry("beta", "Beta", cells[1]),
    entry("gamma", "Gamma", cells[2]),
    section("alpha", "Alpha"),
    section("beta", "Beta"),
    section("gamma", "Gamma"),
  )
}

fn toc_options<'f>(source: &str, fonts: &'f Fonts) -> PdfOptions<'f> {
  PdfOptions::builder()
    .node(from_html(source, FromHtmlOptions::default()).expect("parse toc fixture"))
    .page(PageOptions {
      width: 320.0,
      height: 240.0,
      margin: PageMargins::uniform(24.0),
    })
    .fonts(fonts)
    .build()
}

#[test]
fn paged_target_counters() {
  let hooked = toc_document([
    r#"<span class="targetPageNumber"></span>"#,
    r#"<span class="targetPageNumber"></span>"#,
    r#"<span class="targetPageNumber upper-roman"></span>"#,
  ]);
  let pdf = run_pdf_fixture("paged-target-counters", |fonts| toc_options(&hooked, fonts));
  // Numbering the entries by hand has to render the same document, which pins
  // the resolved pages to 2, 3 and 4 without decoding a subset font.
  let numbered = toc_document(["<span>2</span>", "<span>3</span>", "<span>IV</span>"]);
  let expected = render_pinned(toc_options(&numbered, &fonts()));

  assert_eq!(
    pdf, expected,
    "target counters did not resolve to 2, 3 and 4"
  );
}

/// Entries whose title all but fills the row, so a number wraps each of them
/// onto a second line. Filling the counters therefore doubles the contents
/// page, which pushes every section one page further along and renumbers the
/// counters that caused it.
fn wrapping_toc_document(cells: [&str; 8]) -> String {
  let entry = |index: usize, cell: &str| {
    format!(
      r##"<a href="#s{index}" style="display: flex; flex-wrap: wrap; width: 100%;"><span style="width: 268px;">Section {index}</span>{cell}</a>"##
    )
  };
  let section = |index: usize| {
    format!(
      r##"<div id="s{index}" style="display: flex; break-before: page; font-size: 18px;">Section {index}</div>"##
    )
  };
  let entries: String = cells
    .iter()
    .enumerate()
    .map(|(index, cell)| entry(index + 1, cell))
    .collect();
  let sections: String = (1..=cells.len()).map(section).collect();

  format!(
    r##"<div style="display: flex; flex-direction: column; width: 100%; font-size: 14px; color: #141414;">{entries}{sections}</div>"##
  )
}

#[test]
fn target_counters_settle_after_they_move_their_own_page() {
  let hooked = wrapping_toc_document([r#"<span class="targetPageNumber"></span>"#; 8]);
  let pdf =
    render(toc_options(&hooked, &fonts()), &Warnings::empty()).expect("render wrapping toc");
  // The first pass numbers a contents page one line per entry, which puts the
  // sections on pages 2 to 9. Those numbers wrap the entries, and the second
  // pass has to renumber them from the taller contents page.
  let numbered = wrapping_toc_document([
    "<span>3</span>",
    "<span>4</span>",
    "<span>5</span>",
    "<span>6</span>",
    "<span>7</span>",
    "<span>8</span>",
    "<span>9</span>",
    "<span>10</span>",
  ]);
  let expected = render(toc_options(&numbered, &fonts()), &Warnings::empty())
    .expect("render numbered wrapping toc");

  assert_eq!(pdf, expected, "target counters did not settle after rewrap");
}

fn a4_options<'f>(source: &str, fonts: &'f Fonts) -> PdfOptions<'f> {
  PdfOptions::builder()
    .node(from_html(source, FromHtmlOptions::default()).expect("parse the doc"))
    .page(PageOptions::A4)
    .fonts(fonts)
    .build()
}

/// Text wraps at paint against the width layout measured it at, so a column
/// with a fractional width paints exactly the lines the layout reserved.
#[test]
fn a_fractional_column_paints_the_lines_layout_reserved() {
  let fonts = fonts();
  let source = r#"<div style="display: flex; flex-direction: column; width: 217.25px;"><span style="font-size: 11px; line-height: 1.5;">Ihre Begleitung für diesen Tag ist Zahraa, die Ihnen ihre Heimatstadt aus ihrer ganz persönlichen Perspektive zeigen wird. Freuen Sie sich auf ein authentisches Oman-Erlebnis jenseits der typischen Reiseführer.</span></div>"#;
  let node = from_html(source, FromHtmlOptions::default()).expect("parse the doc");
  let size = measure(
    MeasureOptions::builder()
      .node(node.clone())
      .viewport(Viewport::new((800, None)))
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("measure the doc");
  let reserved = (size.height / 16.5).round() as usize;
  let pdf = render(
    PdfOptions::builder()
      .node(node)
      .page(PageOptions::A4)
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the doc");
  let mut baselines: Vec<String> = content_lines(&pdf)
    .map(|line| String::from_utf8_lossy(&line).into_owned())
    .filter(|line| line.starts_with("BT"))
    .filter_map(|line| {
      let tokens: Vec<&str> = line.split_whitespace().collect();
      let matrix_end = tokens.iter().position(|token| token.starts_with("Tm"))?;

      tokens
        .get(matrix_end.checked_sub(1)?)
        .map(|&y| y.to_owned())
    })
    .collect();

  baselines.sort();
  baselines.dedup();
  assert_eq!(reserved, 5, "the layout reserves five lines");
  assert_eq!(
    baselines.len(),
    reserved,
    "the page painted a different number of lines than the layout reserved"
  );
}

/// An inline hook has no box of its own. Directly under a tall block it would
/// take that block's first page, so it takes the page the flow reached instead.
#[test]
fn an_inline_page_counter_follows_the_flow_that_precedes_it() {
  let document = |page: &str| {
    format!(
      r#"<main>
        <div style="height: 1100px;"></div>
        <span style="font-size: 12px;">{page}</span>
      </main>"#
    )
  };
  // A box that paints elsewhere still leaves its flow behind, so a transform on
  // the block above the hook must not move the page the hook names.
  let transformed = |page: &str| {
    format!(
      r#"<main>
        <div style="height: 1100px; transform: translateY(-1100px);"></div>
        <span style="font-size: 12px;">{page}</span>
      </main>"#
    )
  };
  let hooked = document(r#"<span class="pageNumber"></span>"#);
  let pdf =
    render(a4_options(&hooked, &fonts()), &Warnings::empty()).expect("render the hooked document");
  let numbered = document("2");
  let expected = render(a4_options(&numbered, &fonts()), &Warnings::empty())
    .expect("render the numbered document");

  assert_eq!(
    pdf, expected,
    "an inline counter under a tall block did not name the page its line sits on"
  );

  let hooked = transformed(r#"<span class="pageNumber"></span>"#);
  let pdf = render(a4_options(&hooked, &fonts()), &Warnings::empty())
    .expect("render the transformed document");
  let expected = render(a4_options(&transformed("2"), &fonts()), &Warnings::empty())
    .expect("render the numbered transformed document");

  assert_eq!(
    pdf, expected,
    "a transformed block moved the page the counter after it names"
  );
}

/// A header that repeats down a table leaves the flow where its first occurrence ends, so a
/// counter in the first row names the table's first page.
#[test]
fn a_repeated_table_header_does_not_move_the_counters_after_it() {
  let document = |page: &str| {
    let rows: String = (2..=60)
      .map(|i| format!("<tr><td>Item {i}</td></tr>"))
      .collect();

    format!(
      r#"<table style="width: 100%; font-size: 12px; color: #141414">
        <thead><tr><th>Name</th></tr></thead>
        <tbody><tr><td>Page <span>{page}</span></td></tr>{rows}</tbody>
      </table>"#
    )
  };
  let pdf = render(
    a4_options(&document(r#"<span class="pageNumber"></span>"#), &fonts()),
    &Warnings::empty(),
  )
  .expect("render the hooked table");
  let expected = render(a4_options(&document("1"), &fonts()), &Warnings::empty())
    .expect("render the numbered table");

  assert!(page_count(&pdf) > 1, "the table did not paginate");
  assert_eq!(
    pdf, expected,
    "the counter took the page the header last repeats on"
  );
}

/// A page counter that wraps its own line pushes the target one page along, so
/// the target counter has to be numbered from the layout the page counter left
/// behind, not the one before it.
#[test]
fn a_page_counter_renumbers_the_target_it_moves() {
  let document = |page: &str, target: &str| {
    format!(
      r##"<div style="display: flex; flex-direction: column; width: 100%; font-size: 14px; color: #141414;">
        <a href="#target" style="display: flex; column-gap: 4px;">see{target}</a>
        <div style="display: flex; flex-wrap: wrap; width: 100%;"><span style="width: 268px;">Body</span>{page}</div>
        <div style="height: 136px;"></div>
        <div id="target" style="display: flex;">Target</div>
      </div>"##
    )
  };
  let hooked = document(
    r#"<span class="pageNumber"></span>"#,
    r#"<span class="targetPageNumber"></span>"#,
  );
  let pdf =
    render(toc_options(&hooked, &fonts()), &Warnings::empty()).expect("render the hooked document");
  let numbered = document("<span>1</span>", "<span>2</span>");
  let expected = render(toc_options(&numbered, &fonts()), &Warnings::empty())
    .expect("render the numbered document");

  assert_eq!(
    pdf, expected,
    "the target counter did not follow the page the page counter moved it to"
  );
}

#[test]
fn target_counter_in_a_band_drops_its_placeholder() {
  let band = |cell: &str| {
    format!(
      r##"<div style="display: flex; column-gap: 3px; font-size: 12px; color: #141414;">Page <span class="pageNumber"></span>, section {cell}</div>"##
    )
  };
  let body = toc_document(["", "", ""]);
  let banded = |footer: String, fonts: &Fonts| {
    render(
      PdfOptions::builder()
        .node(from_html(&body, FromHtmlOptions::default()).expect("parse toc"))
        .page(PageOptions {
          width: 320.0,
          height: 240.0,
          margin: PageMargins::uniform(24.0),
        })
        .footer(from_html(&footer, FromHtmlOptions::default()).expect("parse band"))
        .fonts(fonts)
        .build(),
      &Warnings::empty(),
    )
  };
  let fonts = fonts();
  let hooked = banded(
    band(r##"<a href="#alpha"><span class="targetPageNumber">99</span></a>"##),
    &fonts,
  )
  .expect("render band with a target hook");
  let empty = banded(band(r##"<a href="#alpha"><span></span></a>"##), &fonts)
    .expect("render band without one");

  assert_eq!(hooked, empty, "a band hook kept its placeholder");
}

#[test]
fn target_counter_without_a_target_renders_empty() {
  let dangling = toc_document([r#"<span class="targetPageNumber"></span>"#; 3])
    .replace("#alpha", "#missing")
    .replace("#beta", "#missing-too");
  let pdf =
    render(toc_options(&dangling, &fonts()), &Warnings::empty()).expect("render dangling toc");
  let blank = toc_document(["<span></span>", "<span></span>", "<span>4</span>"])
    .replace("#alpha", "#missing")
    .replace("#beta", "#missing-too");
  let expected =
    render(toc_options(&blank, &fonts()), &Warnings::empty()).expect("render blank toc");

  assert_eq!(
    pdf, expected,
    "a fragment naming no element must render empty"
  );
}

fn checker_pixels() -> Vec<u8> {
  let mut pixels = Vec::with_capacity(8 * 8 * 4);

  for row in 0..8u32 {
    for col in 0..8u32 {
      let on = (row / 2 + col / 2) % 2 == 0;

      pixels.extend_from_slice(if on {
        &[220, 60, 60, 255]
      } else {
        &[60, 60, 220, 255]
      });
    }
  }
  pixels
}

/// One image per `object-fit` value in a non-square box, so every sizing
/// branch (stretch, letterbox, crop, shrink cap, intrinsic) is on the page.
#[test]
fn image_object_fit() {
  run_pdf_fixture("image-object-fit", |fonts| {
    let fits = [
      ObjectFit::Fill,
      ObjectFit::Contain,
      ObjectFit::Cover,
      ObjectFit::ScaleDown,
      ObjectFit::None,
    ];
    let images: Vec<Node> = fits
      .iter()
      .map(|fit| {
        Node::image(ImageData {
          src: ImageSourceInput::Rgba(
            RgbaImage::new(checker_pixels(), 8, 8, false).expect("rgba image"),
          ),
          width: Some(72.0),
          height: Some(48.0),
        })
        .with_style(
          Style::default()
            .with(StyleDeclaration::object_fit(*fit))
            .with(StyleDeclaration::margin_left(Px(12.0))),
        )
      })
      .collect();

    PdfOptions::builder()
      .node(
        Node::container(images).with_style(
          Style::default()
            .with(StyleDeclaration::display(Display::Flex))
            .with(StyleDeclaration::width(Percentage(100.0)))
            .with(StyleDeclaration::height(Percentage(100.0)))
            .with(StyleDeclaration::padding_top(Px(16.0))),
        ),
      )
      .viewport(Viewport::new((460, 90)))
      .fonts(fonts)
      .build()
  });
}

/// JPEG, PNG and WebP bytes embed as stored and draw upright, each stored for another EXIF
/// orientation.
#[cfg(feature = "images")]
#[test]
fn image_orientation_from_exif() {
  const PICTURES: [&[u8]; 10] = [
    include_bytes!("../../assets/images/orientation/1.jpg"),
    include_bytes!("../../assets/images/orientation/2.jpg"),
    include_bytes!("../../assets/images/orientation/3.jpg"),
    include_bytes!("../../assets/images/orientation/4.jpg"),
    include_bytes!("../../assets/images/orientation/5.jpg"),
    include_bytes!("../../assets/images/orientation/6.jpg"),
    include_bytes!("../../assets/images/orientation/7.jpg"),
    include_bytes!("../../assets/images/orientation/8.jpg"),
    include_bytes!("../../assets/images/orientation/6.png"),
    include_bytes!("../../assets/images/orientation/6.webp"),
  ];

  run_pdf_fixture("image-orientation-from-exif", |fonts| {
    let images: Vec<Node> = PICTURES
      .iter()
      .map(|bytes| {
        Node::image(ImageData {
          src: ImageSourceInput::Buffer((*bytes).into()),
          width: None,
          height: None,
        })
        .with_style(Style::default().with(StyleDeclaration::margin_left(Px(12.0))))
      })
      .collect();

    PdfOptions::builder()
      .node(
        Node::container(images).with_style(
          Style::default()
            .with(StyleDeclaration::display(Display::Flex))
            .with(StyleDeclaration::align_items(
              takumi_core::style::AlignItems::FlexStart,
            ))
            .with(StyleDeclaration::width(Percentage(100.0)))
            .with(StyleDeclaration::height(Percentage(100.0)))
            .with(StyleDeclaration::padding_top(Px(16.0))),
        ),
      )
      .viewport(Viewport::new((1100, 180)))
      .fonts(fonts)
      .build()
  });
}

/// A zero-length line with round caps draws a dot, as in Chromium.
#[cfg(feature = "svg")]
#[test]
fn svg_zero_length_round_line() {
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24">
  <line x1="12" y1="12" x2="12" y2="12" stroke="#000" stroke-width="8" stroke-linecap="round"/>
</svg>"##;
  let pdf = run_pdf_fixture("svg-zero-length-round-line", |fonts| {
    PdfOptions::builder()
      .node(Node::image(ImageData {
        src: ImageSourceInput::Buffer(svg.as_bytes().to_vec()),
        width: Some(24.0),
        height: Some(24.0),
      }))
      .viewport(Viewport::new((24, 24)))
      .fonts(fonts)
      .build()
  });

  let lines: Vec<_> = content_lines(&pdf).collect();

  // A degenerate subpath paints a dot only with a segment to the same point and round caps.
  assert!(
    lines
      .windows(2)
      .any(|pair| pair[0].ends_with(b"1 J 12 12 m 12 12 l") && pair[1] == b"S"),
    "the dot was not stroked as a round-capped zero-length segment: {:?}",
    lines
      .iter()
      .map(|line| String::from_utf8_lossy(line))
      .collect::<Vec<_>>()
  );
}

/// An SVG logo (gradient circle + stroked check) embeds as vector paths and
/// shading patterns, never as a rasterized image XObject.
#[cfg(all(feature = "svg", feature = "images"))]
#[test]
fn svg_vector_image() {
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24">
  <defs><linearGradient id="g" x1="0" y1="0" x2="24" y2="24" gradientUnits="userSpaceOnUse">
    <stop offset="0" stop-color="#ff0044"/><stop offset="1" stop-color="#0044ff"/>
  </linearGradient></defs>
  <circle cx="12" cy="12" r="10" fill="url(#g)"/>
  <path d="M6 12 L11 17 L18 7" stroke="#fff" stroke-width="2.5" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;
  let pdf = run_pdf_fixture("svg-vector-image", |fonts| {
    let logo = Node::image(ImageData {
      src: ImageSourceInput::Buffer(svg.as_bytes().to_vec()),
      width: Some(22.0),
      height: Some(22.0),
    });

    PdfOptions::builder()
      .node(
        Node::container(vec![logo]).with_style(
          Style::default()
            .with(StyleDeclaration::display(Display::Flex))
            .with(StyleDeclaration::padding_top(Px(8.0))),
        ),
      )
      .viewport(Viewport::new((120, 60)))
      .fonts(fonts)
      .build()
  });
  let text = String::from_utf8_lossy(&pdf);

  assert!(
    !text.contains("/Subtype/Image"),
    "svg image fell back to raster"
  );
  assert!(text.contains("/Shading"), "gradient lost its shading");
}

/// Repeat-spread gradients with singular `gradientTransform`s (zero and
/// rank-1) render instead of panicking on the non-invertible transform.
#[test]
fn svg_singular_gradient_transform() {
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24">
  <defs><linearGradient id="g" x1="0" y1="0" x2="8" y2="0" gradientUnits="userSpaceOnUse" gradientTransform="scale(0)" spreadMethod="repeat">
    <stop offset="0" stop-color="#ff0044"/><stop offset="1" stop-color="#0044ff"/>
  </linearGradient>
  <linearGradient id="h" x1="0" y1="0" x2="8" y2="0" gradientUnits="userSpaceOnUse" gradientTransform="matrix(1 1 0 0 0 0)" spreadMethod="repeat">
    <stop offset="0" stop-color="#ff0044"/><stop offset="1" stop-color="#0044ff"/>
  </linearGradient></defs>
  <rect width="24" height="12" fill="url(#g)"/>
  <rect y="12" width="24" height="12" fill="url(#h)"/>
</svg>"##;
  run_pdf_fixture("svg-singular-gradient-transform", |fonts| {
    let image = Node::image(ImageData {
      src: ImageSourceInput::Buffer(svg.as_bytes().to_vec()),
      width: Some(22.0),
      height: Some(22.0),
    });

    PdfOptions::builder()
      .node(Node::container(vec![image]))
      .viewport(Viewport::new((60, 60)))
      .fonts(fonts)
      .build()
  });
}

/// SVG filters drop out, luminance masks become soft masks, and patterns become tiling patterns.
#[cfg(all(feature = "svg", feature = "images"))]
#[test]
fn svg_filters_masks_and_patterns() {
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 24" width="48" height="24">
  <defs>
    <filter id="b"><feGaussianBlur stdDeviation="1"/></filter>
    <mask id="m" maskUnits="userSpaceOnUse" x="16" y="0" width="16" height="24">
      <rect x="16" y="0" width="16" height="24" fill="#888"/>
    </mask>
    <pattern id="p" width="4" height="4" patternUnits="userSpaceOnUse">
      <rect width="2" height="2" fill="#e33"/>
    </pattern>
  </defs>
  <circle cx="8" cy="12" r="6" fill="#3a3" filter="url(#b)"/>
  <rect x="18" y="4" width="12" height="16" fill="#33a" mask="url(#m)"/>
  <rect x="34" y="4" width="12" height="16" fill="url(#p)"/>
</svg>"##;
  let pdf = run_pdf_fixture("svg-filters-masks-and-patterns", |fonts| {
    let image = Node::image(ImageData {
      src: ImageSourceInput::Buffer(svg.as_bytes().to_vec()),
      width: Some(48.0),
      height: Some(24.0),
    });

    PdfOptions::builder()
      .node(
        Node::container(vec![image]).with_style(
          Style::default()
            .with(StyleDeclaration::display(Display::Flex))
            .with(StyleDeclaration::padding_top(Px(8.0))),
        ),
      )
      .viewport(Viewport::new((120, 60)))
      .fonts(fonts)
      .build()
  });
  let text = String::from_utf8_lossy(&pdf);

  assert!(
    !text.contains("/Subtype/Image"),
    "filtered subtree should not rasterize"
  );
  assert!(text.contains("/SMask"), "mask lost its soft mask");
  assert!(
    text.contains("/PatternType 1"),
    "pattern fill lost its tiling pattern"
  );
}

#[cfg(all(feature = "svg", feature = "images"))]
fn svg_image_node(svg: &str, width: f32, height: f32) -> Node {
  Node::image(ImageData {
    src: ImageSourceInput::Buffer(svg.as_bytes().to_vec()),
    width: Some(width),
    height: Some(height),
  })
}

#[cfg(all(feature = "svg", feature = "images"))]
fn read_asset(name: &str) -> Vec<u8> {
  fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../assets/images")
      .join(name),
  )
  .expect("read asset image")
}

/// A PNG inside an SVG embeds as an image XObject, not a rasterized group.
#[cfg(all(feature = "svg", feature = "images"))]
#[test]
fn svg_embedded_png() {
  let svg = format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 48 24" width="48" height="24">
  <defs><clipPath id="c"><circle cx="12" cy="12" r="10"/></clipPath></defs>
  <image x="2" y="2" width="20" height="20" clip-path="url(#c)" xlink:href="{}"/>
  <image x="26" y="2" width="20" height="20" transform="rotate(8 36 12)" opacity="0.6" xlink:href="{}"/>
</svg>"##,
    to_data_url("image/png", &read_asset("yeecord.png")),
    to_data_url("image/png", &read_asset("yeecord.png")),
  );
  let pdf = run_pdf_fixture("svg-embedded-png", |fonts| {
    PdfOptions::builder()
      .node(Node::container(vec![svg_image_node(&svg, 96.0, 48.0)]))
      .viewport(Viewport::new((120, 60)))
      .fonts(fonts)
      .build()
  });
  let text = String::from_utf8_lossy(&pdf);

  assert!(
    text.contains("/Subtype/Image"),
    "embedded bitmap was dropped"
  );
  assert!(
    text.contains("/Filter/FlateDecode"),
    "bitmap lost its stream"
  );
}

/// A JPEG inside an SVG passes through to the PDF undecoded.
#[cfg(all(feature = "svg", feature = "images"))]
#[test]
fn svg_embedded_jpeg_passes_through() {
  let svg = format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 24" width="48" height="24">
  <image x="0" y="0" width="48" height="24" href="{}"/>
</svg>"##,
    to_data_url(
      "image/jpeg",
      &read_asset("luma-cover-0dfbf65d-0f58-4941-947c-d84a5b131dc0.jpeg")
    ),
  );
  let pdf = render_pinned(
    PdfOptions::builder()
      .node(Node::container(vec![svg_image_node(&svg, 96.0, 48.0)]))
      .viewport(Viewport::new((120, 60)))
      .fonts(&fonts())
      .build(),
  );
  let text = String::from_utf8_lossy(&pdf);

  assert!(text.contains("DCTDecode"), "jpeg was re-encoded");
}

/// A color-matrix `filter` on an SVG image recolors its paints and bitmaps without rasterizing.
#[cfg(all(feature = "svg", feature = "images"))]
#[test]
fn svg_with_color_filter() {
  let svg = format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 24" width="48" height="24">
  <defs><linearGradient id="g" x1="0" y1="0" x2="24" y2="0" gradientUnits="userSpaceOnUse">
    <stop offset="0" stop-color="#ff0044"/><stop offset="1" stop-color="#0044ff"/>
  </linearGradient></defs>
  <rect width="24" height="24" fill="url(#g)"/>
  <rect x="26" width="10" height="10" fill="#e11d48"/>
  <image x="38" y="0" width="10" height="10" href="{}"/>
</svg>"##,
    to_data_url("image/png", &read_asset("yeecord.png")),
  );
  let html = format!(
    r##"<div style="padding: 8px;"><img src="{}" style="width: 96px; height: 48px; filter: grayscale(1);"></div>"##,
    to_data_url("image/svg+xml", svg.as_bytes()),
  );
  let pdf = run_pdf_fixture("svg-with-color-filter", |fonts| {
    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse svg filter fixture"))
      .viewport(Viewport::new((120, 70)))
      .fonts(fonts)
      .build()
  });
  let text = inflated_text(&pdf);

  assert!(text.contains("/Shading"), "gradient lost its shading");
  assert!(
    !text.contains("0.8824 0.1137 0.2824 rg"),
    "the filtered fill kept its original color"
  );
}

/// A CSS `filter` on an SVG image leaves the SVG's mask content as drawn.
#[cfg(all(feature = "svg", feature = "images"))]
#[test]
fn svg_color_filter_leaves_masks_alone() {
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24">
  <defs><mask id="m"><rect width="24" height="24" fill="#ffffff"/></mask></defs>
  <rect width="24" height="24" fill="#e11d48" mask="url(#m)"/>
</svg>"##;
  let html = format!(
    r##"<img src="{}" style="width: 48px; height: 48px; filter: invert(1);">"##,
    to_data_url("image/svg+xml", svg.as_bytes()),
  );
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse svg mask fixture"))
      .viewport(Viewport::new((64, 64)))
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("render svg mask fixture");

  assert!(
    inflated_text(&pdf).contains("1 1 1 rg"),
    "the filter inverted the mask"
  );
}

/// An SVG `background-image` draws as ops like an `<img>` does.
#[test]
fn svg_background_image() {
  let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24">
  <circle cx="12" cy="12" r="10" fill="#16a34a"/>
</svg>"##;
  let pdf = run_pdf_fixture("svg-background-image", |fonts| {
    let html = format!(
      r##"<div style="width: 80px; height: 40px; background-image: url('{url}'); background-size: 100% 100%;"></div>
      <div style="font-size: 28px; background-image: url('{url}'); background-clip: text; color: transparent;">Clip</div>"##,
      url = to_data_url("image/svg+xml", svg.as_bytes()),
    );

    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse svg background fixture"))
      .viewport(Viewport::new((100, 100)))
      .fonts(fonts)
      .build()
  });
  let text = String::from_utf8_lossy(&pdf);

  assert!(
    !text.contains("/Subtype/Image"),
    "svg background should not rasterize"
  );
}

#[test]
fn box_chrome() {
  run_pdf_fixture("box-chrome", |fonts| {
    let source = r##"<div style="display: flex; width: 100%; height: 100%; padding: 24px; background-color: #ebf0fa;">
      <div style="display: flex; width: 300px; height: 120px; padding: 16px; background-color: #ffffff; border: 3px solid #b42828; border-radius: 16px; opacity: 0.8; font-size: 20px; color: #14143c;">Chrome card</div>
    </div>"##;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse chrome fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((400, 200)))
      .fonts(fonts)
      .build()
  });
}

#[test]
fn gradients() {
  run_pdf_fixture("gradients", |fonts| {
    let source = r##"<div style="display: flex; width: 100%; height: 100%; padding: 20px; column-gap: 20px; background-color: #ffffff;">
      <div style="width: 110px; height: 110px; background-image: linear-gradient(135deg, #ff5f6d, #3a1c71);"></div>
      <div style="width: 110px; height: 110px; background-image: radial-gradient(circle, #fddb92, #4481eb);"></div>
      <div style="width: 110px; height: 110px; background-image: conic-gradient(from 0deg, red, yellow, lime, cyan, blue, magenta, red);"></div>
    </div>"##;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse gradients fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((440, 160)))
      .fonts(fonts)
      .build()
  });
}

/// A color hint curves its transition through the nine stops Blink puts in its place, and a hint on
/// a stop makes a hard edge.
#[test]
fn gradient_color_hints() {
  let pdf = run_pdf_fixture("gradient-color-hints", |fonts| {
    let source = r##"<div style="display: flex; flex-direction: column; width: 100%; height: 100%; padding: 20px; row-gap: 20px; background-color: #ffffff;">
      <div style="flex: 1; background-image: linear-gradient(to right, black, 25%, white);"></div>
      <div style="flex: 1; background-image: linear-gradient(to right, red, blue 50%, 50%, lime);"></div>
    </div>"##;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse color hint fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((440, 160)))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);
  let bound_counts: Vec<usize> = haystack
    .split("/Bounds[")
    .skip(1)
    .map(|rest| rest[..rest.find(']').unwrap()].split_whitespace().count())
    .collect();

  assert_eq!(bound_counts, [9, 2]);
}

/// `mask-image` fades an element out through a soft mask rather than a
/// rasterized copy of it.
#[test]
fn mask_image() {
  let pdf = run_pdf_fixture("mask-image", |fonts| {
    let source = r##"<div style="display: flex; width: 100%; height: 100%; padding: 12px; column-gap: 12px; background-color: #ffffff;">
      <div style="width: 120px; height: 80px; background-color: #1d4ed8; mask-image: linear-gradient(to right, rgba(0,0,0,1), rgba(0,0,0,0));"></div>
      <div style="width: 120px; height: 80px; background-image: linear-gradient(135deg, #ff5f6d, #3a1c71); mask-image: radial-gradient(circle, rgba(0,0,0,1), rgba(0,0,0,0));"></div>
      <div style="width: 120px; height: 80px; background-color: #047857; mask-image: radial-gradient(circle, rgba(0,0,0,1), rgba(0,0,0,0)); mask-size: 30px 20px; mask-repeat: repeat;"></div>
      <div style="width: 120px; height: 80px; background-color: #b91c1c; filter: opacity(0.5); mask-image: linear-gradient(to bottom, rgba(0,0,0,1), rgba(0,0,0,0));"></div>
    </div>"##;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse mask fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((550, 110)))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert!(
    haystack.contains("/SMask"),
    "expected a soft mask in the graphics state"
  );
  assert_eq!(
    haystack.matches("/S/Alpha").count(),
    4,
    "expected one alpha mask per element"
  );
  // The filtered cell's opacity lands once: on its content, not also on the
  // mask that covers it, which would compound to a quarter.
  assert_eq!(
    haystack.matches("/ca 0.5").count(),
    1,
    "expected the element filter to set half opacity exactly once"
  );
  // The tiled mask resolves through the same placement as a background layer.
  assert!(
    haystack.contains("/XStep 30/YStep 20"),
    "expected the mask layer to tile at its mask-size"
  );
}

/// The color half of `filter`: each cell paints the same red, transformed by a
/// different filter, so the fills carry different colors.
#[test]
fn color_filters() {
  let pdf = run_pdf_fixture("color-filters", |fonts| {
    let cell = |filter: &str| {
      format!(
        r##"<div style="width: 70px; height: 70px; background-color: #e11d48; filter: {filter};"></div>"##
      )
    };
    let source = format!(
      r##"<div style="display: flex; width: 100%; height: 100%; padding: 10px; column-gap: 10px; background-color: #ffffff;">
        {}{}{}{}{}{}{}
      </div>"##,
      cell("none"),
      cell("grayscale(1)"),
      cell("sepia(1)"),
      cell("invert(1)"),
      cell("hue-rotate(180deg)"),
      cell("hue-rotate(90deg)"),
      // A filter covers the whole rendered element, shadows included.
      r##"<div style="width: 70px; height: 70px; background-color: #ffffff; box-shadow: 4px 4px 0 0 #e11d48; filter: grayscale(1);"></div>"##,
    );
    let node = from_html(&source, FromHtmlOptions::default()).expect("parse filter fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((520, 100)))
      .fonts(fonts)
      .build()
  });
  let fills = fill_colors(&pdf);
  // A fill line ends with the three color components before the `rg` operator.
  let rounded = |color: &str| {
    let components: Vec<&str> = color.split_whitespace().rev().take(3).collect();

    components
      .into_iter()
      .rev()
      .map(|part| (part.parse::<f32>().unwrap_or_default() * 255.0).round() as u8)
      .collect::<Vec<_>>()
  };
  let colors: Vec<Vec<u8>> = fills.iter().map(|color| rounded(color)).collect();

  // The page background, then one fill per cell.
  assert_eq!(
    colors.len(),
    9,
    "expected one fill per cell, got {colors:?}"
  );
  assert_eq!(colors[1], vec![225, 29, 72], "unfiltered #e11d48");
  // Rec. 709 luma of the source color.
  assert_eq!(colors[2], vec![74, 74, 74], "grayscale(1)");
  assert_eq!(
    colors[4],
    vec![30, 226, 183],
    "invert(1) is 255 minus source"
  );
  assert_ne!(
    colors[6], colors[5],
    "hue-rotate(90deg) differs from 180deg"
  );
  assert_ne!(colors[6], colors[1], "hue-rotate(90deg) changes the color");
  // The shadow of the last cell is grayscaled like the rest of the element.
  assert_eq!(colors[7], vec![74, 74, 74], "shadow follows the filter");
}

/// Collects the `rg` fill colors from the deflated page content streams.
fn fill_colors(pdf: &[u8]) -> Vec<String> {
  content_streams(pdf)
    .iter()
    .flat_map(|stream| {
      String::from_utf8_lossy(stream)
        .lines()
        .filter_map(|line| line.split_once(" rg").map(|(color, _)| color.to_string()))
        .collect::<Vec<_>>()
    })
    .collect()
}

/// A gradient is built in pixels, and the shading pattern that carries it is
/// placed against the page, so its matrix has to convert the two.
#[test]
fn a_gradient_axis_is_measured_in_page_units() {
  let doc = r##"<div style="width: 300px; height: 120px; background-image: linear-gradient(to right, #ff5f6d, #3a1c71);"></div>"##;
  let pdf = render_pinned(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse gradient doc"))
      .viewport(Viewport::new((300, 120)))
      .fonts(&fonts())
      .build(),
  );

  let (shading, matrix) = shading_pattern(&pdf).expect("a shading pattern");
  let coords = shading_coords(&pdf, shading).expect("shading coords");
  let [x1, y1, x2, y2] = coords[..4] else {
    panic!("expected four coords, got {coords:?}");
  };
  let (dx, dy) = (x2 - x1, y2 - y1);
  let axis = (matrix[0] * dx + matrix[2] * dy).hypot(matrix[1] * dx + matrix[3] * dy);

  // The box is 300 css px wide, which is 225 pt.
  assert!(
    (axis - 225.0).abs() < 0.5,
    "gradient axis is {axis} pt, expected 225"
  );
}

/// A radial gradient's circle keeps the centre and the reach its box gives it
/// once the pattern matrix has taken both into page units.
#[test]
fn a_radial_gradient_is_centred_in_page_units() {
  let doc = r##"<div style="width: 120px; height: 120px; background-image: radial-gradient(circle, #fddb92, #4481eb);"></div>"##;
  let pdf = render_pinned(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse gradient doc"))
      .viewport(Viewport::new((120, 120)))
      .fonts(&fonts())
      .build(),
  );

  let (shading, matrix) = shading_pattern(&pdf).expect("a shading pattern");
  let coords = shading_coords(&pdf, shading).expect("shading coords");
  // A radial shading carries two circles: `[x0 y0 r0 x1 y1 r1]`.
  let [_, _, _, cx, cy, radius] = coords[..6] else {
    panic!("expected six coords, got {coords:?}");
  };
  let centre_x = matrix[0] * cx + matrix[2] * cy + matrix[4];
  let centre_y = matrix[1] * cx + matrix[3] * cy + matrix[5];
  let reach = radius * matrix[0].hypot(matrix[1]);

  // The box fills a 120 css px square, which is 90 pt, so its centre is 45 pt
  // in on both axes and the farthest corner is 60 css px away diagonally.
  assert!(
    (centre_x - 45.0).abs() < 0.5 && (centre_y - 45.0).abs() < 0.5,
    "gradient centre is ({centre_x}, {centre_y}) pt, expected (45, 45)"
  );
  let farthest_corner = 45.0 * 2.0_f32.sqrt();
  assert!(
    (reach - farthest_corner).abs() < 0.5,
    "gradient reaches {reach} pt, expected {farthest_corner}"
  );
}

/// A conic gradient has no coords to read, so its matrix carries the whole
/// placement and has to be in page units like the others.
#[test]
fn a_conic_gradient_is_placed_in_page_units() {
  let doc = r##"<div style="width: 120px; height: 120px; background-image: conic-gradient(from 0deg, red, lime, blue, red);"></div>"##;
  let pdf = render_pinned(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse gradient doc"))
      .viewport(Viewport::new((120, 120)))
      .fonts(&fonts())
      .build(),
  );

  let (_, matrix) = shading_pattern(&pdf).expect("a shading pattern");
  // The matrix rotates, so the scale is the length of a basis vector.
  let scale = matrix[0].hypot(matrix[1]);

  assert!(
    (scale - 0.75).abs() < 0.01,
    "conic pattern scales by {scale}, expected 0.75 pt per css px"
  );
}

/// Two gradients in one box that only their centers tell apart, the second over the right half.
#[test]
fn conic_gradients_in_one_box_keep_their_own_centers() {
  run_pdf_fixture("conic-gradient-centers", |fonts| {
    let layer = |center: &str, clip: &str| {
      format!(
        r##"<div style="position: absolute; inset: 0; clip-path: inset({clip}); background-image: conic-gradient(from 90deg at {center}, red, lime, blue, red);"></div>"##
      )
    };
    let source = layer("25% 50%", "0 50% 0 0") + &layer("75% 50%", "0 0 0 50%");

    PdfOptions::builder()
      .node(from_html(&source, FromHtmlOptions::default()).expect("parse conic centers fixture"))
      .viewport(Viewport::new((240, 120)))
      .fonts(fonts)
      .build()
  });
}

/// `box-shadow`: a sharp shadow is one exact ring, a blurred one is a stack of
/// bands, and an inset shadow fills the box minus the hole it casts.
#[test]
fn box_shadows() {
  let pdf = run_pdf_fixture("box-shadows", |fonts| {
    let cell = |shadow: &str| {
      format!(
        r##"<div style="width: 90px; height: 90px; margin: 20px; border-radius: 12px; background-color: #ffffff; box-shadow: {shadow};"></div>"##
      )
    };
    let source = format!(
      r##"<div style="display: flex; width: 100%; height: 100%; padding: 8px; background-color: #f4f4f5;">
        {}{}{}{}
      </div>"##,
      cell("6px 6px 0 0 #111827"),
      cell("0 8px 16px rgba(17, 24, 39, 0.45)"),
      cell("inset 0 0 0 8px #111827"),
      // A transparent border must not carry inset shadow paint: CSS draws inset
      // shadows inside the padding box.
      cell("inset 0 0 0 6px rgba(17, 24, 39, 0.4); border: 10px solid transparent"),
    );
    let node = from_html(&source, FromHtmlOptions::default()).expect("parse box shadow fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((450, 150)))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  // The blurred cell needs partial opacity, and so does the translucent inset
  // one: a band's opacity multiplies the color's alpha rather than replacing it.
  assert!(
    haystack.contains("/ca "),
    "expected a shadow to set fill opacity"
  );
}

/// `clip-path` basic shapes clip the element and its decorations: an inset with
/// a radius, an ellipse, a polygon, and a `path()`.
#[test]
fn clip_path_shapes() {
  let pdf = run_pdf_fixture("clip-path-shapes", |fonts| {
    let cell = |clip: &str| {
      format!(
        r##"<div style="width: 110px; height: 110px; background-image: linear-gradient(135deg, #ff5f6d, #3a1c71); border: 4px solid #111827; clip-path: {clip};"></div>"##
      )
    };
    let source = format!(
      r##"<div style="display: flex; width: 100%; height: 100%; padding: 16px; column-gap: 16px; background-color: #ffffff;">
        {}{}{}{}{}{}
      </div>"##,
      cell("inset(10px 12px round 16px)"),
      cell("ellipse(45px 30px at 55px 55px)"),
      cell("polygon(50% 0%, 100% 100%, 0% 100%)"),
      cell("path('M 10 10 H 100 V 100 H 10 Z')"),
      // A shape with no area hides the element instead of leaving it visible.
      cell("inset(50% 0)"),
      // An even-odd rule leaves the inner ring of a self-overlapping polygon
      // unpainted, and the shape's own rule wins over `clip-rule`.
      cell(
        "polygon(evenodd, 55px 5px, 105px 105px, 5px 105px, 105px 40px, 5px 40px); clip-rule: nonzero",
      ),
    );
    let node = from_html(&source, FromHtmlOptions::default()).expect("parse clip path fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((800, 150)))
      .fonts(fonts)
      .build()
  });

  // Five non-zero shape clips (the sixth is even-odd), plus the rounded-box
  // clip each gradient layer pushes.
  assert_eq!(
    clip_operators(&pdf),
    11,
    "expected one clip per shape, before its decorations"
  );
  assert_eq!(
    even_odd_clip_operators(&pdf),
    1,
    "expected the even-odd shape to clip with W*"
  );
}

/// Counts even-odd clip operators, which end their line with `W*`.
fn even_odd_clip_operators(pdf: &[u8]) -> usize {
  content_lines(pdf)
    .filter(|line| line.ends_with(b"W*"))
    .count()
}

/// Counts non-zero clip operators across the page content streams.
fn clip_operators(pdf: &[u8]) -> usize {
  content_lines(pdf)
    .filter(|line| line.ends_with(b"W"))
    .count()
}

/// Counts text-show operators across the page content streams.
fn text_show_operators(pdf: &[u8]) -> usize {
  content_lines(pdf)
    .filter(|line| line.ends_with(b"TJ") || line.ends_with(b"Tj"))
    .count()
}

/// Tagging a long table costs what its cells need, not what their object numbers spell out.
#[test]
fn tagging_a_long_table_stays_small() {
  let rows: String = (0..500)
    .map(|row| {
      format!(
        "<tr><td>{row}</td><td>Item {row}</td><td>{}</td></tr>",
        row * 7
      )
    })
    .collect();
  let html = format!("<table>{rows}</table>");
  let size = |tagging| {
    render(
      PdfOptions::builder()
        .node(from_html(&html, FromHtmlOptions::default()).expect("parse the table"))
        .page(PageOptions::A4)
        .fonts(&fonts())
        .tagged(tagging)
        .build(),
      &Warnings::empty(),
    )
    .expect("render the table")
    .len()
  };
  let bytes_per_cell = (size(Tagging::On) - size(Tagging::Off)) / 1500;

  assert!(bytes_per_cell < 22, "{bytes_per_cell} bytes for each cell");
}

/// Page dictionaries follow page order. An image or font can precede the page that uses it.
fn page_streams(pdf: &[u8]) -> Vec<Vec<u8>> {
  pdf
    .split(|b| *b == b'\n')
    .filter(|dict| dict.starts_with(b"<</Type/Page/"))
    .map(|dict| {
      let at = find(dict, b"/Contents ").expect("page contents") + b"/Contents ".len();
      let id = dict[at..].split(|b| *b == b' ').next().unwrap();
      let marker = format!("\n{} 0 obj\n", str::from_utf8(id).unwrap());
      let start = find(pdf, marker.as_bytes()).expect("contents object");
      let stream = &pdf[start..];
      let data = &stream[find(stream, b"stream\n").unwrap() + 7..];
      decompress_to_vec(&data[..find(data, b"endstream").unwrap()]).unwrap()
    })
    .collect()
}

/// Every deflated stream in the document that draws, in file order.
fn content_streams(pdf: &[u8]) -> Vec<Vec<u8>> {
  inflated_streams(pdf, |dict| {
    find(dict, b"/ObjStm").is_none() && find(dict, b"/XRef").is_none()
  })
}

/// The deflated streams whose dictionary `keep` accepts, in file order.
fn inflated_streams(pdf: &[u8], keep: impl Fn(&[u8]) -> bool) -> Vec<Vec<u8>> {
  let mut streams = Vec::new();
  let mut rest = pdf;

  while let Some(start) = find(rest, b"stream\n") {
    let body = &rest[start + 7..];
    let Some(end) = find(body, b"endstream") else {
      break;
    };

    if keep(&rest[..start])
      && let Ok(decoded) = decompress_to_vec(&body[..end])
    {
      streams.push(decoded);
    }
    rest = &body[end + "endstream".len()..];
  }
  streams
}

/// The lines of every deflated content stream in the document.
fn content_lines(pdf: &[u8]) -> impl Iterator<Item = Vec<u8>> {
  content_streams(pdf).into_iter().flat_map(|stream| {
    stream
      .split(|byte| *byte == b'\n')
      .map(<[u8]>::to_vec)
      .collect::<Vec<_>>()
  })
}

/// The document's text with every deflated stream inflated, so a structure
/// element reads the same whether or not it sits in an object stream.
fn inflated_text(pdf: &[u8]) -> String {
  let mut text = String::from_utf8_lossy(pdf).into_owned();

  for stream in inflated_streams(pdf, |_| true) {
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&stream));
  }

  text
}

/// Page-content lines ending in the Bezier-curve operator `c`.
fn curve_operator_lines(pdf: &[u8]) -> usize {
  content_lines(pdf)
    .filter(|line| line.ends_with(b" c"))
    .count()
}

/// Every `/DW` value in the document, as it was written.
fn default_widths(pdf: &[u8]) -> Vec<String> {
  let mut widths = Vec::new();
  let mut rest = pdf;

  while let Some(at) = find(rest, b"/DW ") {
    rest = &rest[at + b"/DW ".len()..];
    let end = rest
      .iter()
      .position(|byte| !byte.is_ascii_digit() && *byte != b'.' && *byte != b'-')
      .unwrap_or(rest.len());
    widths.push(String::from_utf8_lossy(&rest[..end]).into_owned());
    rest = &rest[end..];
  }

  widths
}

/// Every glyph width written inside a `/W` array.
fn exception_widths(pdf: &[u8]) -> Vec<f32> {
  let mut widths = Vec::new();
  let mut rest = pdf;

  while let Some(at) = find(rest, b"/W[") {
    rest = &rest[at + b"/W[".len()..];
    let Some(end) = rest.iter().position(|byte| *byte == b']') else {
      break;
    };

    // The writer emits plain `first last width` triples, so every third token is a width.
    widths.extend(
      String::from_utf8_lossy(&rest[..end])
        .split_ascii_whitespace()
        .skip(2)
        .step_by(3)
        .filter_map(|token| token.parse::<f32>().ok()),
    );
    rest = &rest[end..];
  }

  widths
}

/// The first shading pattern in the document: the shading it points at, and its matrix.
fn shading_pattern(pdf: &[u8]) -> Option<(usize, [f32; 6])> {
  let at = find(pdf, b"/PatternType 2/Shading ")?;
  let rest = &pdf[at + b"/PatternType 2/Shading ".len()..];
  let shading = read_numbers(rest, 1)?[0] as usize;
  let matrix_at = find(rest, b"/Matrix[")?;
  let matrix = read_numbers(&rest[matrix_at + b"/Matrix[".len()..], 6)?;

  Some((shading, matrix.try_into().ok()?))
}

/// The `/Coords` of one shading object.
fn shading_coords(pdf: &[u8], shading: usize) -> Option<Vec<f32>> {
  let at = find(pdf, format!("\n{shading} 0 obj").as_bytes())?;
  let coords_at = find(&pdf[at..], b"/Coords[")?;

  read_numbers(&pdf[at + coords_at + b"/Coords[".len()..], 6)
}

fn read_numbers(bytes: &[u8], count: usize) -> Option<Vec<f32>> {
  let text = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]);
  let numbers: Vec<f32> = text
    .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
    .filter(|token| !token.is_empty())
    .filter_map(|token| token.parse().ok())
    .take(count)
    .collect();

  (numbers.len() == count).then_some(numbers)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
  haystack
    .windows(needle.len())
    .position(|window| window == needle)
}

/// CSS `outline`: a ring outside the border box, offset outward, following the
/// border radius, with no effect on layout.
#[test]
fn outlines() {
  let pdf = run_pdf_fixture("outlines", |fonts| {
    let cell = |style: &str| {
      format!(
        r##"<div style="width: 90px; height: 90px; margin: 24px; background-color: #e0e7ff; border-radius: 10px; {style}"></div>"##
      )
    };
    let source = format!(
      r##"<div style="display: flex; width: 100%; height: 100%; padding: 8px; background-color: #ffffff;">
        {}{}{}
      </div>"##,
      cell("outline: 4px solid #4338ca;"),
      cell("outline: 4px solid #4338ca; outline-offset: 6px;"),
      // A negative offset pulls the ring inside the border box.
      cell("outline: 3px dashed #b91c1c; outline-offset: -12px;"),
    );
    let node = from_html(&source, FromHtmlOptions::default()).expect("parse outline fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((420, 150)))
      .fonts(fonts)
      .build()
  });
  // A solid ring fills; a dashed one strokes its centerline so the dashes
  // survive. Both carry their outline color into the deflated content streams.
  let content: Vec<Vec<u8>> = content_lines(&pdf).collect();

  for needle in [
    &b"0.2627 0.2196 0.7922 rg"[..],
    &b"0.7255 0.1098 0.1098 RG"[..],
  ] {
    assert!(
      content.iter().any(|line| find(line, needle).is_some()),
      "expected an outline color"
    );
  }
}

/// An inline box's `outline` follows its text across line breaks as one
/// contour, at the box's opacity.
#[test]
fn inline_outlines() {
  let pdf = run_pdf_fixture("inline-outlines", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 24px; background-color: #ffffff; font-size: 20px; line-height: 1.6; color: #111827;">
      Plain words, then <span style="outline: 2px solid #0e7490; outline-offset: 2px;">an outlined phrase that wraps onto the next line</span> and <span style="outline: 3px dashed #be123c; opacity: 0.5;">a faded one</span>.
    </div>"##;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse inline outline fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((360, 200)))
      .fonts(fonts)
      .build()
  });
  let content: Vec<Vec<u8>> = content_lines(&pdf).collect();

  assert!(
    content
      .iter()
      .any(|line| find(line, b"0.0549 0.4549 0.5647 rg").is_some()),
    "expected the inline outline's color"
  );
}

/// Spans that set their own size paint inside a block whose `font-size` is 0, and so does text
/// that overflows a box or an inline block with no height.
#[test]
fn inline_zero_sized_parents() {
  let pdf = run_pdf_fixture("inline-zero-sized-parents", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 24px; background-color: #ffffff; color: #111827;">
      <div style="font-size: 0;"><span style="font-size: 24px;">Sized</span> <span style="font-size: 24px; color: #be123c;">spans</span></div>
      <div style="height: 0; font-size: 20px;">Overflowing text</div>
      <div style="font-size: 20px; margin-top: 32px;">Before <span style="display: inline-block; height: 0;">inside</span> after</div>
    </div>"##;
    let node =
      from_html(source, FromHtmlOptions::default()).expect("parse zero-sized parent fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((360, 160)))
      .fonts(fonts)
      .build()
  });
  let shown = content_lines(&pdf)
    .filter(|line| find(line, b"TJ").is_some() || find(line, b"Tj").is_some())
    .count();

  assert!(
    shown >= 5,
    "expected both spans, the overflowing text, and the inline block, got {shown} text runs"
  );
}

/// Each `text-decoration-style` draws its own line, and `skip-ink` keeps a pattern's phase.
#[test]
fn text_decoration_styles() {
  let pdf = run_pdf_fixture("text-decoration-styles", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 24px; background-color: #ffffff; font-size: 24px; color: #0f172a; display: flex; flex-direction: column; gap: 12px;">
      <div style="text-decoration: underline double;">double</div>
      <div style="text-decoration: underline dotted;">dotted</div>
      <div style="text-decoration: underline dashed #16a34a 2px;">dashed</div>
      <div style="text-decoration: underline wavy #e11d48;">Typing wavy</div>
    </div>"##;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse decoration fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((360, 240)))
      .fonts(fonts)
      .build()
  });
  let content: Vec<Vec<u8>> = content_lines(&pdf).collect();

  assert!(
    content.iter().any(|line| find(line, b" d").is_some()),
    "expected a dash pattern for the dotted and dashed lines"
  );
}

/// `background-origin` moves the positioning area, `background-clip` shrinks
/// the painted region, `border-area` paints over the borders, and
/// `background-blend-mode` blends a layer into the one below.
#[test]
fn background_boxes() {
  let pdf = run_pdf_fixture("background-boxes", |fonts| {
    let cell = |style: &str| {
      format!(
        r##"<div style="width: 100px; height: 100px; padding: 14px; border: 8px solid rgba(17, 24, 39, 0.35); background-color: #fef3c7; background-image: linear-gradient(135deg, #ff5f6d, #3a1c71); background-size: 40px 40px; background-repeat: no-repeat; {style}"></div>"##
      )
    };
    let source = format!(
      r##"<div style="display: flex; width: 100%; height: 100%; padding: 10px; column-gap: 10px; background-color: #ffffff;">
        {}{}{}{}{}
      </div>"##,
      cell("background-origin: border-box;"),
      cell("background-origin: content-box;"),
      cell("background-clip: content-box;"),
      cell("background-clip: border-area;"),
      cell("background-blend-mode: multiply;"),
    );
    let node = from_html(&source, FromHtmlOptions::default()).expect("parse background boxes");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((600, 130)))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert!(
    haystack.contains("/Multiply"),
    "expected the blended layer to set its blend mode"
  );
}

/// A text shadow belongs to the page of the line it shadows. Shifted past the
/// page cut, it used to be claimed by the next page and drawn off its top.
#[test]
fn text_shadow_stays_on_its_line_page() {
  let doc = r#"<div style="font-size:16px;line-height:20px;">
    <div style="height:225px"></div>
    <div style="color:#00f;text-shadow:0 20px 0 #0f0;">shadowed</div>
    <div style="color:#f00;">next page</div>
  </div>"#;
  let pdf = run_pdf_fixture("text-shadow-page-cut", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse shadow doc"))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(fonts)
      .build()
  });
  let streams = page_streams(&pdf);
  let page_of = |fill: &[u8]| {
    streams
      .iter()
      .position(|stream| find(stream, fill).is_some())
      .unwrap_or_else(|| panic!("expected a {} fill", String::from_utf8_lossy(fill)))
  };

  assert_ne!(
    page_of(b"0 0 1 rg"),
    page_of(b"1 0 0 rg"),
    "the fixture needs the red line on the next page"
  );
  assert_eq!(
    page_of(b"0 1 0 rg"),
    page_of(b"0 0 1 rg"),
    "the shadow left the page of the line it shadows"
  );
}

/// A blurred `text-shadow` fades the underline's shadow through the same bands as the glyphs'.
#[test]
fn text_decoration_shadow() {
  run_pdf_fixture("text-decoration-shadow", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 16px; background-color: #ffffff; font-size: 32px; color: #111827; text-decoration: underline 3px; text-shadow: 4px 4px 6px rgba(37, 99, 235, 0.8);">Underlined</div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse decoration shadow"))
      .viewport(Viewport::new((260, 90)))
      .fonts(fonts)
      .build()
  });
}

/// `background-clip: border-area` keeps the background where a dashed, dotted or double border
/// paints.
#[test]
fn background_clip_border_area_gaps() {
  run_pdf_fixture("background-clip-border-area-gaps", |fonts| {
    let source = r##"<div style="display: flex; gap: 24px; width: 100%; height: 100%; padding: 24px; background-color: #ffffff;">
      <div style="width: 80px; height: 80px; border: 10px dashed transparent; background-clip: border-area; background-image: linear-gradient(135deg, #2563eb, #dc2626);"></div>
      <div style="width: 80px; height: 80px; border: 10px dotted transparent; border-radius: 16px; background-clip: border-area; background-color: #16a34a;"></div>
      <div style="width: 80px; height: 80px; border: 10px double transparent; background-clip: border-area; background-color: #ea580c;"></div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse border-area fixture"))
      .viewport(Viewport::new((400, 160)))
      .fonts(fonts)
      .build()
  });
}

/// A colour glyph's `text-shadow` is its silhouette in the shadow colour.
#[test]
fn color_glyph_text_shadow() {
  let mut fonts = fonts();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/fonts/twemoji/TwemojiMozilla-colr.woff2"),
  )
  .expect("read emoji font");

  fonts
    .register(FontResource::new(data))
    .expect("load emoji font");
  run_pdf_fixture_with("color-glyph-text-shadow", &fonts, |fonts| {
    let source = r##"<div style="display: flex; flex-direction: column; row-gap: 12px; width: 100%; height: 100%; padding: 16px; background-color: #ffffff; font-size: 40px; color: #111827;">
      <div style="text-shadow: 6px 6px 0 #2563eb;">Party 🎉🚀</div>
      <div style="text-shadow: 6px 6px 4px rgba(220, 38, 38, 0.8);">Blur 🎉🚀</div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse colour glyph shadow"))
      .viewport(Viewport::new((320, 150)))
      .fonts(fonts)
      .build()
  });
}

/// A bitmap glyph's `text-shadow`, sharp and blurred, is its alpha in the shadow colour.
#[test]
fn bitmap_glyph_text_shadow() {
  let mut fonts = Fonts::default();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/fonts/noto-sans/NotoColorEmoji.ttf"),
  )
  .expect("read bitmap emoji font");

  fonts
    .register(FontResource::new(data))
    .expect("load bitmap emoji font");
  run_pdf_fixture_with("bitmap-glyph-text-shadow", &fonts, |fonts| {
    let source = r##"<div style="display: flex; column-gap: 24px; width: 100%; height: 100%; padding: 16px; background-color: #ffffff; font-size: 48px; line-height: 1;">
      <div style="text-shadow: 8px 8px 0 rgba(37, 99, 235, 0.6);">😀</div>
      <div style="text-shadow: 8px 8px 8px rgba(220, 38, 38, 0.8);">😀</div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse bitmap glyph shadow"))
      .viewport(Viewport::new((180, 100)))
      .fonts(fonts)
      .build()
  });
}

/// `paint-order: stroke` paints the whole run's stroke under its fill, where `normal` strokes over
/// it, set on the text or inherited from its parent. A colour glyph paints once, unstroked.
#[test]
fn text_stroke_paint_order() {
  let mut fonts = fonts();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/fonts/twemoji/TwemojiMozilla-colr.woff2"),
  )
  .expect("read emoji font");

  fonts
    .register(FontResource::new(data))
    .expect("load emoji font");
  run_pdf_fixture_with("text-stroke-paint-order", &fonts, |fonts| {
    let source = r##"<div style="padding: 16px; background-color: #3070c0; color: white; font-size: 64px; font-weight: 700; letter-spacing: -0.05em; -webkit-text-stroke: 8px black;">
      <div>Stroke 🎉</div>
      <div style="paint-order: stroke fill;">Stroke 🎉</div>
      <div style="paint-order: stroke;"><span>Stroke 🎉</span></div>
    </div>"##;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse paint order fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((420, 280)))
      .fonts(fonts)
      .build()
  });
}

/// `text-shadow` draws shifted glyph passes under the text, and
/// `-webkit-text-stroke` strokes the glyph outlines around the fill.
#[test]
fn text_shadow_and_stroke() {
  let pdf = run_pdf_fixture("text-shadow-stroke", |fonts| {
    let source = r##"<div style="display: flex; flex-direction: column; row-gap: 8px; width: 100%; height: 100%; padding: 16px; background-color: #ffffff; font-size: 28px; color: #111827;">
      <div style="text-shadow: 3px 3px 0 #f59e0b;">Sharp shadow</div>
      <div style="text-shadow: 2px 2px 4px rgba(17, 24, 39, 0.5);">Blurred shadow</div>
      <div style="-webkit-text-stroke: 1px #b91c1c; color: #fef3c7;">Stroked text</div>
      <div style="-webkit-text-stroke: 2px rgba(185, 28, 28, 0.25); color: #fef3c7;">Faded stroke</div>
      <div>Plain <span style="-webkit-text-stroke: 1px #2563eb;">span stroke</span></div>
      <div style="-webkit-text-stroke: 3px #b91c1c;">Same words</div>
      <div style="-webkit-text-stroke: 9px #b91c1c;">Same words</div>
      <div style="background-image: linear-gradient(90deg, #ff5f6d, #3a1c71); background-clip: text; color: transparent;">Gradient text</div>
      <div style="background-image: linear-gradient(90deg, #ff5f6d, #3a1c71); background-clip: text; color: transparent; -webkit-text-stroke: 6px transparent;">Ringed text</div>
      <div style="background-image: url('data:image/svg+xml,%3Csvg xmlns=%22http://www.w3.org/2000/svg%22 width=%228%22 height=%228%22%3E%3Crect width=%228%22 height=%228%22 fill=%22%2316a34a%22/%3E%3C/svg%3E'); background-clip: text; color: transparent;">Image text</div>
    </div>"##;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse text shadow fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((360, 200)))
      .fonts(fonts)
      .build()
  });
  let content: Vec<Vec<u8>> = content_lines(&pdf).collect();
  let contains = |needle: &[u8]| content.iter().any(|line| find(line, needle).is_some());

  // The amber shadow pass fills before the text color does.
  assert!(
    contains(b"0.9608 0.6196 0.0431 rg"),
    "expected the shadow color fill"
  );
  // The stroke sets a red stroke color (RG) next to the cream fill.
  assert!(
    contains(b"0.7255 0.1098 0.1098 RG"),
    "expected the text stroke color"
  );
  // A span sets the stroke for itself, so the blue outline reaches the file
  // even though the line it sits on carries none.
  assert!(
    contains(b"0.1451 0.3882 0.9216 RG"),
    "expected the inline span stroke color"
  );
  // Two lines of the same words differ only in stroke width, so the shaping
  // cache has to key on it.
  assert!(
    contains(b"3 w") && contains(b"9 w"),
    "one stroke width served both lines"
  );
  // A transparent `-webkit-text-stroke` reveals a background-coloured ring, so
  // the background pass widens the glyph coverage by the stroke width.
  assert!(contains(b"6 w"), "expected the widened clip-text coverage");
  // The clip-text lines fill their glyphs with the shading and the image, both
  // of which reach the glyphs as a pattern rather than a colour.
  assert!(
    contains(b"/Pattern cs"),
    "expected a gradient fill on the clip-text glyphs"
  );
  // The SVG tile reaches the file as a fill under the glyph clip, not as an image.
  assert!(
    contains(b"0.0863 0.6392 0.2902 rg"),
    "the image layer left the clip-text glyphs with nothing to fill them"
  );
  assert!(
    find(&pdf, b"/Subtype/Image").is_none() && find(&pdf, b"/Subtype /Image").is_none(),
    "the SVG layer rasterized"
  );
  // A stroke colour keeps its alpha: the quarter-opaque outline reaches the
  // file as a stroking alpha, not as a solid line. The value is the alpha byte
  // over 255, so it lands a hair off the quarter it was written as.
  assert!(
    stroke_alphas(&inflated_text(&pdf))
      .iter()
      .any(|alpha| (alpha - 0.25).abs() < 0.01),
    "translucent text stroke reached the file opaque"
  );
}

/// `url()` layers: a bitmap background sized by its intrinsic dimensions,
/// tiled, covered, and used as a `mask-image` alpha source.
#[test]
fn url_layers() {
  let pdf = run_pdf_fixture("url-layers", |fonts| {
    let cell = |style: &str| {
      format!(
        r##"<div style="width: 96px; height: 96px; background-color: #f4f4f5; {style}"></div>"##
      )
    };
    let source = format!(
      r##"<div style="display: flex; width: 100%; height: 100%; padding: 12px; column-gap: 12px; background-color: #ffffff;">
        {}{}{}{}
      </div>"##,
      // background-size defaults to auto: the 8x8 checker's intrinsic size.
      cell("background-image: url(checker); background-repeat: no-repeat;"),
      cell("background-image: url(checker); background-size: 24px 24px;"),
      cell("background-image: url(checker); background-size: cover;"),
      cell(
        "background-color: #1d4ed8; mask-image: url(checker); mask-size: 48px 48px; mask-repeat: repeat;"
      ),
    );
    let node = from_html(&source, FromHtmlOptions::default()).expect("parse url layer fixture");
    let buffer =
      ImageBuffer::from_rgba_bytes(checker_pixels(), 8, 8).expect("checker image buffer");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((460, 120)))
      .images(HashMap::from([(
        "checker".into(),
        ImageSource::Bitmap(Arc::new(buffer)),
      )]))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert!(
    haystack.contains("/Subtype/Image"),
    "expected image XObjects for the url() layers"
  );
  assert!(
    haystack.contains("/XStep 48/YStep 48"),
    "expected the tiled mask layer to repeat at its mask-size"
  );
}

/// `background-size`, `-position` and the four `-repeat` styles: a sized tile
/// placed once, tiled, spaced out, and rounded to fit whole tiles.
#[test]
fn background_placement() {
  let pdf = run_pdf_fixture("background-placement", |fonts| {
    let cell = |style: &str| {
      format!(
        r##"<div style="width: 120px; height: 120px; background-color: #f4f4f5; background-image: linear-gradient(135deg, #ff5f6d, #3a1c71); background-size: 50px 35px; {style}"></div>"##
      )
    };
    let source = format!(
      r##"<div style="display: flex; width: 100%; height: 100%; padding: 16px; column-gap: 16px; background-color: #ffffff;">
        {}{}{}{}{}
      </div>"##,
      cell("background-repeat: no-repeat; background-position: right bottom;"),
      // A tile as wide as the box still tiles: the phase pulls a second one in.
      cell("background-repeat: repeat; background-size: 120px 120px; background-position: 20px 0;"),
      cell("background-repeat: repeat;"),
      cell("background-repeat: space;"),
      // The position still applies to the rescaled tile, shifting its phase.
      cell("background-repeat: round; background-position: center;"),
    );
    let node =
      from_html(&source, FromHtmlOptions::default()).expect("parse background placement fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((720, 160)))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  // Three of the four cells tile, and a tiling pattern is one shading reused
  // by a pattern object rather than one shading per tile. In a 120px box a
  // 50x35 tile repeats at its own size, spaces out to 70x42.5, and rounds to
  // two by three whole tiles.
  for needle in [
    "/XStep 50/YStep 35",
    "/XStep 70/YStep 42.5",
    "/XStep 60/YStep 40",
  ] {
    assert!(haystack.contains(needle), "missing pattern step {needle}");
  }
  assert_eq!(
    haystack.matches("/PatternType 1").count(),
    4,
    "expected one tiling pattern per repeating cell"
  );
}

/// `box-decoration-break: clone` on a fragmented container: every page
/// fragment paints full borders and radius; the avoided child moves whole.
#[test]
fn paged_clone_decorations() {
  run_pdf_fixture("paged-clone-decorations", |fonts| {
    let rows: String = (1..=24)
      .map(|i| {
        format!(
          r#"<div style="font-size: 13px; color: #1c1917;">Clause {i} of the agreement</div>"#
        )
      })
      .collect();
    let source = format!(
      r#"<div style="display: flex; flex-direction: column; width: 100%; padding: 14px; row-gap: 4px; border: 3px solid #1c1917; border-radius: 14px; box-decoration-break: clone; background-color: #fafaf9;">
        {rows}
        <div style="display: flex; flex-direction: column; row-gap: 4px; padding: 10px; background-color: #e7e5e4; break-inside: avoid;">
          <div style="font-size: 13px;">Kept-together block line one</div>
          <div style="font-size: 13px;">Kept-together block line two</div>
          <div style="font-size: 13px;">Kept-together block line three</div>
        </div>
      </div>"#
    );

    PdfOptions::builder()
      .node(from_html(&source, FromHtmlOptions::default()).expect("parse clone fixture"))
      .page(PageOptions {
        width: 360.0,
        height: 260.0,
        margin: PageMargins::uniform(20.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// The card after a cloned card that breaks starts below the decorations its continuation repeats.
#[test]
fn paged_clone_cards_in_column() {
  run_pdf_fixture("paged-clone-cards-in-column", |fonts| {
    let rows: String = (1..=9)
      .map(|i| format!(r#"<div style="font-size: 13px;">Route detail {i}</div>"#))
      .collect();
    let card = r#"display: flex; flex-direction: column; row-gap: 4px; padding: 16px; border-radius: 14px; box-decoration-break: clone; background-color: #fef3c7;"#;
    let source = format!(
      r#"<div style="display: flex; flex-direction: column; width: 100%; row-gap: 8px; color: #1c1917;">
        <div style="{card}">
          {rows}
          <div style="display: flex; flex-direction: column; row-gap: 4px; break-inside: avoid;">
            <div style="font-size: 13px;">Kept-together line one</div>
            <div style="font-size: 13px;">Kept-together last line</div>
          </div>
        </div>
        <div style="{card} background-color: #dcfce7;">
          <div style="font-size: 13px;">The next card starts below</div>
        </div>
      </div>"#
    );

    PdfOptions::builder()
      .node(from_html(&source, FromHtmlOptions::default()).expect("parse clone cards fixture"))
      .page(PageOptions {
        width: 360.0,
        height: 260.0,
        margin: PageMargins::uniform(20.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// A transformed box breaks across pages like any other, each fragment transformed about its own
/// border box as Blink's `ComputeReferenceBox` takes it: the rotated card splits at the page end.
#[test]
fn paged_transforms() {
  run_pdf_fixture("paged-transforms", |fonts| {
    let source = r#"<div style="display: flex; flex-direction: column; width: 100%; row-gap: 10px;">
      <div style="height: 150px; background-color: #dbeafe;"></div>
      <div style="width: 100%; height: 10px; transform: skewY(4deg); background-color: #111111;"></div>
      <div style="width: 220px; height: 90px; transform: rotate(8deg); background-color: #fecaca; border: 2px solid #b91c1c;"></div>
      <div style="height: 140px; background-color: #dcfce7;"></div>
      <div style="width: 200px; height: 70px; transform: scale(1.2) translate(20px, 0px); background-color: #fde68a;"></div>
      <div style="height: 150px; background-color: #f3e8ff;"></div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse transforms fixture"))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// A clipping box broken across pages clips each page to the whole box, so a positioned child its
/// transform pushes past the first page shows on the second, as Chromium prints it.
#[test]
fn paged_overflow_clip_spans_the_stitched_box() {
  let pdf = run_pdf_fixture("paged-overflow-clip-stitched", |fonts| {
    let source = r#"<div style="height: 200px; overflow: hidden; position: relative">
      <div style="position: absolute; width: 200px; height: 120px; background-color: #ffee00; transform: translate(0px, 50px)"></div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse stitched clip fixture"))
      .page(PageOptions {
        width: 200.0,
        height: 100.0,
        margin: PageMargins::uniform(0.0),
      })
      .fonts(fonts)
      .build()
  });
  let streams = page_streams(&pdf);
  let second_page = String::from_utf8_lossy(&streams[1]);

  assert_eq!(page_count(&pdf), 2);
  // The first page's clip, one 75pt page above the second, reaches down through it.
  assert!(second_page.contains("0 150 150 -150 re"), "{second_page}");
}

/// A box clipping to rounded corners across four pages curves its first page by its whole height,
/// though the stream reaches that page before the box ends.
#[test]
fn paged_rounded_clip_waits_for_the_whole_box() {
  let pdf = run_pdf_fixture("paged-rounded-clip-stitched", |fonts| {
    let source = r#"<div style="height: 400px; overflow: hidden; border-radius: 50%">
      <div style="height: 400px; background-color: #ffee00"></div>
    </div>"#;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse rounded clip fixture"))
      .page(PageOptions {
        width: 200.0,
        height: 100.0,
        margin: PageMargins::uniform(0.0),
      })
      .fonts(fonts)
      .build()
  });
  let streams = page_streams(&pdf);
  let first_page = String::from_utf8_lossy(&streams[0]);

  assert_eq!(page_count(&pdf), 4);
  // The ellipse runs from the box's top to its bottom 300pt below, three pages under the first.
  assert!(first_page.contains("75 -225 c"), "{first_page}");
}

/// A box broken across pages positions its background in the box its fragments stitch into, as
/// Chromium prints it: a sliced gradient and a covering image run once down the whole box, each
/// page going on where the page before stopped, and a cloned gradient sized to the whole box starts
/// again at the top of each page. The first page waits for the whole box, though the stream reaches
/// it before the box ends.
/// A table's own background spans the grids of its fragments stitched together, as Blink's
/// `OffsetInStitchedTableGrid` places it, so each page shows the part of one gradient.
#[test]
fn a_paged_table_background_spans_its_stitched_grid() {
  let pdf = run_pdf_fixture("paged-table-background-stitched", |fonts| {
    let row = r#"<tr><td style="height: 50px; padding: 0"></td></tr>"#.repeat(5);
    let source = format!(
      r#"<table style="width: 60px; border-spacing: 0; background-image: linear-gradient(#0d0035, #00a6a0)">{row}</table>"#
    );

    PdfOptions::builder()
      .node(from_html(&source, FromHtmlOptions::default()).expect("parse stitched table fixture"))
      .page(PageOptions {
        width: 200.0,
        height: 100.0,
        margin: PageMargins::uniform(0.0),
      })
      .fonts(fonts)
      .build()
  });
  let content: String = content_streams(&pdf)
    .iter()
    .map(|stream| String::from_utf8_lossy(stream))
    .collect();

  assert_eq!(page_count(&pdf), 3);
  // Each page draws the gradient as one tile 250px tall, from the top of the stitched grid.
  for above in [0, 100, 200] {
    let top = 75 + above * 3 / 4;

    assert!(
      content.contains(&format!(
        "0.75 0 0 -0.75 0 {top} cm/Pattern cs/p0 scn 0 0 60 250 re"
      )),
      "{content}"
    );
  }
}

#[test]
fn paged_backgrounds_span_the_stitched_box() {
  let pdf = run_pdf_fixture("paged-backgrounds-stitched", |fonts| {
    let source = r#"<div style="display: flex; column-gap: 10px">
      <div style="width: 60px; height: 250px; background-image: linear-gradient(#0d0035, #00a6a0)"></div>
      <div style="width: 60px; height: 250px; background-image: linear-gradient(#0d0035, #00a6a0); box-decoration-break: clone"></div>
      <div style="width: 60px; height: 250px; background: url(checker) center / cover no-repeat"></div>
    </div>"#;
    let buffer =
      ImageBuffer::from_rgba_bytes(checker_pixels(), 8, 8).expect("checker image buffer");

    PdfOptions::builder()
      .node(
        from_html(source, FromHtmlOptions::default()).expect("parse stitched background fixture"),
      )
      .page(PageOptions {
        width: 200.0,
        height: 100.0,
        margin: PageMargins::uniform(0.0),
      })
      .images(HashMap::from([(
        "checker".into(),
        ImageSource::Bitmap(Arc::new(buffer)),
      )]))
      .fonts(fonts)
      .build()
  });
  let streams = page_streams(&pdf);

  assert_eq!(page_count(&pdf), 3);
  // Each page draws the boxes in px from where they start, `above` px over the page's top.
  for (page, above) in [0, 100, 200].into_iter().enumerate() {
    let content = String::from_utf8_lossy(&streams[page]);
    let top = 75 + above * 3 / 4;
    let from_box_top = format!("0.75 0 0 -0.75 0 {top} cm");

    // The sliced gradient is one tile as tall as the whole box, starting where the box does.
    assert!(
      content.contains(&format!("{from_box_top}/Pattern cs/p0 scn 0 0 60 250 re")),
      "{content}"
    );
    // The cloned gradient is as tall, and starts again at the top of the page.
    assert!(
      content.contains(&format!(
        "{from_box_top}/Pattern cs/p1 scn 70 {above} 60 250 re"
      )),
      "{content}"
    );

    // The covering image is 250px tall, as the whole box is, and goes on up the page.
    let image = content
      .lines()
      .find_map(|line| line.strip_prefix("q ")?.strip_suffix(" cm/x0 Do"))
      .expect("a drawn covering image");
    let matrix: Vec<f32> = image
      .split_whitespace()
      .map(|number| number.parse().expect("a matrix number"))
      .collect();
    let &[_, _, _, height, _, y] = matrix.as_slice() else {
      panic!("the image matrix has six numbers: {image}");
    };

    assert!((height - 187.5).abs() < 0.01, "{image}");
    assert!((y - (above as f32 * 0.75 - 112.5)).abs() < 0.01, "{image}");
  }
}

/// Content a transform or `position: relative` moves past the last page adds the pages it reaches,
/// as Chromium prints it, while a shadow and content its box clips add none.
#[test]
fn content_moved_past_the_last_page_adds_pages() {
  fn options<'f>(html: &str, fonts: &'f Fonts) -> PdfOptions<'f> {
    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse the document"))
      .page(PageOptions {
        width: 300.0,
        height: 100.0,
        margin: PageMargins::uniform(0.0),
      })
      .fonts(fonts)
      .build()
  }

  let fonts = fonts();
  let pages = |html: &str| {
    page_count(&render(options(html, &fonts), &Warnings::empty()).expect("render the document"))
  };
  let lead = r#"<div style="height: 60px; background: #ddd"></div>"#;
  let transformed = format!(
    r#"{lead}<div style="height: 30px; background: #f87171; transform: translateY(120px)"></div>"#
  );

  assert_eq!(
    page_count(&run_pdf_fixture(
      "paged-transform-past-the-last-page",
      |fonts| { options(&transformed, fonts) }
    )),
    3
  );
  assert_eq!(
    pages(&format!(
      r#"{lead}<div style="height: 30px; background: #f87171; position: relative; top: 120px"></div>"#
    )),
    3
  );
  assert_eq!(
    pages(&format!(
      r#"{lead}<div style="height: 30px; background: #f87171; box-shadow: 0 150px 0 #60a5fa"></div>"#
    )),
    1
  );
  assert_eq!(
    pages(
      r#"<div style="height: 90px; overflow: hidden; background: #ddd"><div style="height: 30px; background: #f87171; transform: translateY(120px)"></div></div>"#
    ),
    1
  );
  // A clip on the inline axis alone leaves the block axis visible, as Chromium prints it.
  assert_eq!(
    pages(
      r#"<div style="height: 90px; overflow-x: clip; background: #ddd"><div style="height: 30px; background: #f87171; transform: translateY(120px)"></div></div>"#
    ),
    2
  );
  assert_eq!(
    pages(
      r#"<div style="height: 90px; overflow-x: hidden; background: #ddd"><div style="height: 30px; background: #f87171; transform: translateY(120px)"></div></div>"#
    ),
    1
  );
  // Scaling the clipping box leaves its block axis unbounded.
  assert_eq!(
    pages(
      r#"<div style="height: 90px; overflow-x: clip; background: #ddd; transform: scale(0.1); transform-origin: 0 0"><div style="height: 30px; background: #f87171; transform: translateY(1200px)"></div></div>"#
    ),
    2
  );
  // An absolute box moved past the last page adds none, as Chromium prints it.
  assert_eq!(
    pages(&format!(
      r#"{lead}<div style="position: absolute; top: 60px; height: 30px; width: 50px; background: #f87171; transform: translateY(120px)"></div>"#
    )),
    1
  );
  // A box on the first page moved past the content's second.
  assert_eq!(
    pages(
      r#"<div style="height: 30px; background: #f87171; transform: translateY(380px)"></div><div style="height: 150px; background: #ddd"></div>"#
    ),
    5
  );
  // Lines that overflow a box too short for them.
  assert_eq!(
    pages(&format!(
      r#"{lead}<div style="height: 30px; line-height: 40px; font-size: 20px">One<br>Two<br>Three</div>"#
    )),
    3
  );
}

/// A line taller than a page moves to the next page, as content precedes it, then runs on over the
/// page after it, where its text and the lines after it follow.
#[test]
fn paged_monolithic_overflow() {
  let pdf = run_pdf_fixture("paged-monolithic-overflow", |fonts| {
    let source = r##"<div style="font-size: 16px; line-height: 24px; color: #141414">
      <div>Line 1 before the tall line</div>
      <div>Line 2 before the tall line</div>
      <div>Line 3 before the tall line</div>
      <div><span style="display: inline-block; width: 120px; height: 360px; background-image: linear-gradient(#2563eb, #db2777)"></span> tall line text</div>
      <div>Line A after the tall line</div>
      <div>Line B after the tall line</div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse overflow fixture"))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(fonts)
      .build()
  });

  assert_eq!(
    page_count(&pdf),
    3,
    "the tall line starts page 2 and runs on into page 3"
  );
}

/// Content an `overflow: hidden` box clips past its end adds no pages after it, as in Chromium.
#[test]
fn paged_clipped_overflow() {
  let pdf = run_pdf_fixture("paged-clipped-overflow", |fonts| {
    let source = r##"<div>
      <div style="width: 200px; height: 100px; overflow: hidden; background: #eee">
        <div style="height: 50px; background: red"></div>
      </div>
      <div style="width: 200px; height: 100px; overflow: hidden; background: #eee">
        <div style="height: 400px; background: red"></div>
      </div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse clipped overflow fixture"))
      .page(PageOptions {
        width: 200.0,
        height: 100.0,
        margin: PageMargins::uniform(0.0),
      })
      .fonts(fonts)
      .build()
  });

  assert_eq!(
    page_count(&pdf),
    2,
    "the clipped 400px child stays on the second page"
  );
}

/// An inline-block taller than a page shows each line of its text on the one page that owns it, so
/// the text layer holds it once, as it does when the whole block fits on one page.
#[test]
fn an_overflowing_inline_block_emits_its_text_once() {
  let fonts = fonts();
  let source = r##"<div style="font-size: 16px; line-height: 24px">
    <div>Before</div>
    <div><span style="display: inline-block; width: 200px; height: 360px">First inside<br>Second inside<br>Third inside</span> after</div>
  </div>"##;
  let text_shows = |height: f32| {
    let pdf = render(
      PdfOptions::builder()
        .node(from_html(source, FromHtmlOptions::default()).expect("parse the doc"))
        .page(PageOptions {
          width: 400.0,
          height,
          margin: PageMargins::uniform(24.0),
        })
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    )
    .expect("render the doc");

    content_lines(&pdf)
      .filter(|line| line.ends_with(b"Tj") || line.ends_with(b"TJ"))
      .count()
  };

  assert!(text_shows(1000.0) > 0);
  assert_eq!(text_shows(300.0), text_shows(1000.0));
}

/// A glyph taller than a page is text on the page that owns its line, and outlines on the page it
/// runs on over.
#[test]
fn a_glyph_taller_than_a_page_runs_on_as_outlines() {
  let fonts = fonts();
  let pdf = render(
    PdfOptions::builder()
      .node(
        from_html(
          r#"<div style="font-size: 400px; line-height: 1">g</div>"#,
          FromHtmlOptions::default(),
        )
        .expect("parse the doc"),
      )
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the doc");

  assert_eq!(page_count(&pdf), 2);
  assert_eq!(
    content_lines(&pdf)
      .filter(|line| line.ends_with(b"Tj") || line.ends_with(b"TJ"))
      .count(),
    1
  );
  assert!(curve_operator_lines(&pdf) > 0);
}

/// Header and footer bands together, counters in both, a forced break, and a
/// keep-together block taller than the window (hard cut).
#[test]
fn paged_header_footer() {
  run_pdf_fixture("paged-header-footer", |fonts| {
    let tall_rows: String = (1..=30)
      .map(|i| format!(r#"<div style="font-size: 12px;">Overflowing row {i}</div>"#))
      .collect();
    let source = format!(
      r#"<div style="display: flex; flex-direction: column; width: 100%; row-gap: 4px;">
        <div style="font-size: 14px; break-after: page;">Section one ends here</div>
        <div style="display: flex; flex-direction: column; row-gap: 4px; break-inside: avoid; background-color: #f5f5f4;">
          {tall_rows}
        </div>
        <div style="font-size: 14px;">Trailing content</div>
      </div>"#
    );
    let band = |label: &str| {
      from_html(
        &format!(
          r#"<div style="display: flex; width: 100%; justify-content: space-between; font-size: 11px; color: #57534e; padding: 6px 0;">
            <div>{label}</div>
            <div style="display: flex; column-gap: 3px">Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>
          </div>"#
        ),
        FromHtmlOptions::default(),
      )
      .expect("parse band fixture")
    };

    PdfOptions::builder()
      .node(from_html(&source, FromHtmlOptions::default()).expect("parse header-footer fixture"))
      .page(PageOptions {
        width: 400.0,
        height: 320.0,
        margin: PageMargins::uniform(24.0),
      })
      .header(band("Quarterly report"))
      .footer(band("Confidential"))
      .fonts(fonts)
      .build()
  });
}

/// Bands taller than the default margin, with every side left at `auto`. The
/// page has to give them room, so the body starts below the header on every
/// page rather than under it.
#[test]
fn auto_margin_bands() {
  run_pdf_fixture("auto-margin-bands", |fonts| {
    let rows: String = (1..=24)
      .map(|i| format!(r#"<div style="font-size: 12px;">Row {i}</div>"#))
      .collect();
    let source = format!(
      r#"<div style="display: flex; flex-direction: column; width: 100%; row-gap: 4px;">{rows}</div>"#
    );
    let band = |label: &str, lines: usize| {
      let body: String = (1..=lines)
        .map(|line| format!(r#"<div style="font-size: 11px;">{label} line {line}</div>"#))
        .collect();
      from_html(
        &format!(
          r#"<div style="display: flex; flex-direction: column; width: 100%; row-gap: 2px; padding: 6px 12px; background-color: #f5f5f4;">
            {body}
            <div style="display: flex; column-gap: 3px; font-size: 11px;">Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>
          </div>"#
        ),
        FromHtmlOptions::default(),
      )
      .expect("parse auto margin band")
    };

    PdfOptions::builder()
      .node(from_html(&source, FromHtmlOptions::default()).expect("parse auto margin fixture"))
      .page(PageOptions {
        width: 400.0,
        height: 320.0,
        ..PageOptions::A4
      })
      .header(band("Header", 3))
      .footer(band("Footer", 2))
      .fonts(fonts)
      .build()
  });
}

/// Blend modes, nested opacity, and isolation on overlapping circles.
#[test]
fn blend_opacity_isolation() {
  run_pdf_fixture("blend-opacity", |fonts| {
    let source = r#"<div style="display: flex; width: 100%; height: 100%; padding: 20px; background-color: #ffffff;">
      <div style="display: flex; isolation: isolate; opacity: 0.9;">
        <div style="width: 110px; height: 110px; border-radius: 50%; background-color: #ef4444; mix-blend-mode: multiply;"></div>
        <div style="width: 110px; height: 110px; border-radius: 50%; margin-left: -40px; background-color: #3b82f6; mix-blend-mode: multiply;"></div>
        <div style="width: 110px; height: 110px; border-radius: 50%; margin-left: -40px; background-color: #22c55e; mix-blend-mode: screen; opacity: 0.6;"></div>
      </div>
    </div>"#;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse blend fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((320, 160)))
      .fonts(fonts)
      .build()
  });
}

/// PDF/UA-2 asks every link inside a document to name a structure element. A
/// link can point at anything with an id, including markup that carries no
/// meaning of its own and would otherwise leave no element to name.
#[test]
fn a_link_target_without_meaning_still_gets_an_element() {
  for target in [
    r#"<div id="target">plain target div</div>"#,
    r#"<div id="target"></div>"#,
  ] {
    let doc = format!(
      r##"<div style="width:700px;font-size:20px">
        <p><a href="#target">jump to target</a></p>
        <h1>heading for the outline</h1>
        {target}
      </div>"##
    );
    let pdf = render(
      PdfOptions::builder()
        .node(from_html(&doc, FromHtmlOptions::default()).expect("parse anchor doc"))
        .page(PageOptions::A4)
        .tagged(Tagging::Ua2)
        .standard(PdfStandard::A4)
        .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
        .metadata(PdfMetadata {
          title: Some("Anchors".into()),
          creation_date: Some(PdfDate {
            year: 2026,
            month: 8,
            day: 7,
            hour: 0,
            minute: 0,
            second: 0,
            utc_offset_minutes: 0,
          }),
          ..Default::default()
        })
        .fonts(&fonts())
        .build(),
      &Warnings::empty(),
    )
    .expect("render anchor doc");

    // The destination names this element, so the element has to be in the file.
    assert!(
      inflated_text(&pdf).contains("n.0.2"),
      "the link target left no structure element to name: {target}"
    );
  }
}

/// `:root` is the document's `<html>`, not the box the content is laid out in, so it beats an
/// `html` rule by specificity and declares the custom properties a theme on `<html>` overrides.
#[test]
fn root_matches_the_html_element() {
  let (fonts, [latin, chinese]) = fonts_and_families();
  let cases = [
    (
      format!(r#"html {{ font-family: "{latin}" }} :root {{ font-family: "{chinese}" }}"#),
      "<html><body>Performance</body></html>",
    ),
    (
      format!(r#"body {{ font-family: "{latin}" }} :root > body {{ font-family: "{chinese}" }}"#),
      "<html><body>Performance</body></html>",
    ),
    (
      format!(
        r#":root {{ --sans: "{latin}"; --font: var(--sans) }} [data-theme="a"] {{ --sans: "{chinese}" }} body {{ font-family: var(--font) }}"#
      ),
      r#"<html data-theme="a"><body>Performance</body></html>"#,
    ),
  ];

  for (css, html) in cases {
    let pdf = render(
      PdfOptions::builder()
        .node(from_html(html, FromHtmlOptions::default()).expect("parse the document"))
        .stylesheet(Arc::new(
          StyleSheet::parse(&css).expect("parse the stylesheet"),
        ))
        .page(PageOptions::A4)
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    )
    .expect("render the document");
    let haystack = inflated_text(&pdf);

    assert_eq!(embedded_subsets(&haystack, "Archivo"), 0, "{css}");
    assert_eq!(embedded_subsets(&haystack, "NotoSansTC"), 1, "{css}");
  }
}

/// A clip keeps content off the page, but a PDF clip does not keep it out of
/// the text layer. Content an ancestor cuts away must never be emitted, or it
/// stays extractable on whichever page its own geometry happens to land on.
///
/// The cut-away line is the only Chinese on the page, so the face it would need
/// says whether it reached the file.
#[test]
fn a_clipped_away_line_reaches_no_page() {
  let doc = r#"<div style="width:700px">
    <div style="overflow:hidden;height:40px;background:#eee">
      <div style="height:2600px">
        <div style="margin-top:1500px;font-size:24px">裁掉的秘密</div>
      </div>
    </div>
    <div style="font-size:24px;height:2200px">visible after box</div>
  </div>"#;
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse clipped doc"))
      .page(PageOptions::A4)
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("render clipped doc");
  let haystack = inflated_text(&pdf);

  assert!(
    embedded_subsets(&haystack, "Archivo") > 0,
    "the fixture stopped covering what it was meant to keep"
  );
  assert_eq!(
    embedded_subsets(&haystack, "NotoSansTC"),
    0,
    "content an overflow clip cuts away still reached the file"
  );
}

/// Overflow clipping: rounded clip on both axes, and a single-axis clip that
/// leaves the other axis unbounded.
#[test]
fn overflow_clipping() {
  run_pdf_fixture("overflow-clip", |fonts| {
    let source = r#"<div style="display: flex; width: 100%; height: 100%; padding: 16px; column-gap: 24px; background-color: #ffffff;">
      <div style="overflow: hidden; border-radius: 24px; width: 140px; height: 110px; border: 2px solid #333333;">
        <div style="width: 300px; height: 300px; background-image: linear-gradient(45deg, #f97316, #0ea5e9);"></div>
      </div>
      <div style="overflow-x: clip; width: 120px; height: 110px; border: 2px solid #999999;">
        <div style="width: 300px; height: 80px; background-color: #a3e635;"></div>
      </div>
    </div>"#;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse overflow fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((360, 150)))
      .fonts(fonts)
      .build()
  });
}

/// An overflow clip on a scaled box scales its content once.
#[test]
fn transformed_overflow_clip() {
  run_pdf_fixture("transformed-overflow-clip", |fonts| {
    let source = r#"<div style="display: block; width: 100%; height: 100%; background-color: #ffffff;">
      <div style="width: 100px; height: 100px; transform: scale(2); transform-origin: 0 0; overflow: hidden; background-color: #e2e8f0;">
        <div style="width: 10px; height: 10px; background-color: #ff0000;"></div>
      </div>
    </div>"#;
    let node =
      from_html(source, FromHtmlOptions::default()).expect("parse transformed clip fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((240, 240)))
      .fonts(fonts)
      .build()
  });
}

/// Repeating gradient variants and a stacked multi-layer background.
#[test]
fn repeating_gradients() {
  run_pdf_fixture("repeating-gradients", |fonts| {
    let source = r#"<div style="display: flex; width: 100%; height: 100%; padding: 20px; column-gap: 20px; background-color: #ffffff;">
      <div style="width: 110px; height: 110px; background-image: repeating-linear-gradient(45deg, #0f172a 0px, #0f172a 8px, #f8fafc 8px, #f8fafc 16px);"></div>
      <div style="width: 110px; height: 110px; background-image: repeating-radial-gradient(circle, #7c3aed 0px, #7c3aed 10px, #ede9fe 10px, #ede9fe 20px);"></div>
      <div style="width: 110px; height: 110px; background-image: linear-gradient(180deg, rgba(255, 0, 0, 0.5), rgba(255, 0, 0, 0)), conic-gradient(from 45deg, #fbbf24, #10b981, #fbbf24);"></div>
    </div>"#;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse repeating fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((440, 160)))
      .fonts(fonts)
      .build()
  });
}

/// Hard stops write no zero-width stitching subdomain, stops each opaque or transparent paint
/// through a clip with no soft mask, and gradients toward transparent keep their colour.
#[test]
fn hard_stop_gradients() {
  let pdf = run_pdf_fixture("hard-stop-gradients", |fonts| {
    let source = r#"<div style="display: flex; flex-direction: column; width: 100%; height: 100%; padding: 20px; row-gap: 16px; background-color: #fffbec; font-size: 32px; color: #1c2452;">
      <div>A <span style="background: linear-gradient(transparent 55%, #f4ef3a 55%); font-weight: 800;">highlighted</span> word</div>
      <div>A <span style="background: linear-gradient(transparent 58%, #f4ef3a 58%, #f4ef3a 92%, transparent 92%);">marked</span> word</div>
      <div style="display: flex; column-gap: 16px;">
        <div style="width: 120px; height: 60px; background-image: repeating-linear-gradient(90deg, #4357e0 0px, #4357e0 6px, transparent 6px, transparent 14px);"></div>
        <div style="width: 120px; height: 60px; background-image: linear-gradient(to right, #ff5a5f, transparent, #4357e0);"></div>
      </div>
    </div>"#;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse hard-stop fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((440, 240)))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);
  let bounds: Vec<Vec<f32>> = haystack
    .split("/Bounds[")
    .skip(1)
    .map(|rest| {
      rest[..rest.find(']').unwrap()]
        .split_whitespace()
        .map(|number| number.parse().unwrap())
        .collect()
    })
    .collect();

  assert_eq!(
    haystack.matches("/S/Luminosity").count(),
    1,
    "expected a soft mask for the fade alone"
  );
  assert!(!bounds.is_empty(), "expected stitched gradients");
  for bounds in bounds {
    assert!(
      bounds.windows(2).all(|pair| pair[0] < pair[1]),
      "zero-width subdomain in {bounds:?}"
    );
  }
}

/// Decoration lines with custom colors, letter spacing, and variable weight.
#[test]
fn text_decorations() {
  run_pdf_fixture("text-decorations", |fonts| {
    let source = r#"<div style="display: flex; flex-direction: column; width: 100%; height: 100%; padding: 16px; row-gap: 8px; background-color: #ffffff; font-size: 18px; color: #111111;">
      <div style="text-decoration-line: underline; text-decoration-color: #dc2626;">Underlined in red</div>
      <div style="text-decoration-line: line-through;">Struck through</div>
      <div style="text-decoration-line: overline underline;">Over and under</div>
      <div style="letter-spacing: 4px;">Wide tracking</div>
      <div style="font-weight: 700;">Bold weight text</div>
    </div>"#;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse decorations fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((360, 220)))
      .fonts(fonts)
      .build()
  });
}

/// Images flowing across a page cut are atoms: the straddling image moves
/// whole to the next page.
#[test]
fn paged_images() {
  run_pdf_fixture("paged-images", |fonts| {
    let checker = |dark: [u8; 4], light: [u8; 4]| {
      let mut pixels = Vec::with_capacity(8 * 8 * 4);

      for row in 0..8u32 {
        for col in 0..8u32 {
          let on = (row / 2 + col / 2) % 2 == 0;

          pixels.extend_from_slice(if on { &dark } else { &light });
        }
      }
      Node::image(ImageData {
        src: ImageSourceInput::Rgba(RgbaImage::new(pixels, 8, 8, false).expect("rgba image")),
        width: Some(120.0),
        height: Some(120.0),
      })
    };
    let children = vec![
      text("Before the images", 14.0),
      checker([220, 60, 60, 255], [255, 235, 235, 255]),
      checker([60, 60, 220, 255], [235, 235, 255, 255]),
      checker([60, 180, 90, 255], [230, 250, 235, 255]),
      text("After the images", 14.0),
    ];

    PdfOptions::builder()
      .node(column(children))
      .page(PageOptions {
        width: 300.0,
        height: 260.0,
        margin: PageMargins::uniform(20.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// Degenerate inputs stay silent instead of panicking or emitting garbage:
/// zero-sized boxes, empty and zero-font-size text, transparent paint.
#[test]
fn edge_degenerate() {
  run_pdf_fixture("edge-degenerate", |fonts| {
    let source = r#"<div style="display: flex; flex-direction: column; width: 100%; height: 100%; padding: 12px; row-gap: 6px; background-color: #ffffff;">
      <div style="width: 0px; height: 40px; background-color: #ef4444;"></div>
      <div style="width: 120px; height: 0px; background-color: #22c55e;"></div>
      <div style="font-size: 14px;"> </div>
      <div style="font-size: 0px;">Zero font size</div>
      <div style="opacity: 0; font-size: 14px;">Fully transparent text</div>
      <div style="width: 80px; height: 20px; background-color: rgba(0, 0, 0, 0); border: 2px solid rgba(255, 0, 0, 0);"></div>
      <div style="width: 1px; height: 1px; background-color: #3b82f6;"></div>
      <div style="width: 40px; height: 40px; border-radius: 50%; border: 1px solid #111111; background-color: #d4d4d8;"></div>
      <div style="font-size: 13px; color: #111111;">Visible sentinel after the degenerates</div>
    </div>"#;
    let node = from_html(source, FromHtmlOptions::default()).expect("parse degenerate fixture");

    PdfOptions::builder()
      .node(node)
      .viewport(Viewport::new((300, 260)))
      .fonts(fonts)
      .build()
  });
}

fn wrapping_rows(count: usize) -> Node {
  column(
    (1..=count)
      .map(|i| {
        text(
          &format!("Paragraph {i}: text long enough to wrap onto several lines when the page gets narrow, exercising line breaking against the page width"),
          13.0,
        )
      })
      .collect(),
  )
}

/// The same wrapping content on a narrow tall page: many short lines, cuts
/// landing mid-paragraph.
#[test]
fn paged_narrow() {
  run_pdf_fixture("paged-narrow", |fonts| {
    PdfOptions::builder()
      .node(wrapping_rows(10))
      .page(PageOptions {
        width: 200.0,
        height: 420.0,
        margin: PageMargins::uniform(16.0),
      })
      .fonts(fonts)
      .build()
  });
}

/// The same wrapping content on landscape US Letter with a wide margin: long
/// lines, few per page, preset + landscape + with_margin all in play.
#[test]
fn paged_landscape() {
  run_pdf_fixture("paged-landscape", |fonts| {
    PdfOptions::builder()
      .node(wrapping_rows(60))
      .page(PageOptions::LETTER.landscape().with_margin(60.0))
      .fonts(fonts)
      .build()
  });
}

#[test]
fn invoice() {
  run_pdf_fixture("invoice", |fonts| {
    PdfOptions::builder()
      .node(html_fixture("invoice.html"))
      .page(invoice_page())
      .footer(html_fixture("invoice-footer.html"))
      .fonts(fonts)
      .build()
  });
}

/// The invoice (paged, footer, gradients, links) renders under PDF/A-2b with
/// an sRGB output intent, and under PDF/A-4 with a PDF 2.0 header.
#[test]
fn archival_standards() {
  let a2b = run_pdf_fixture("invoice-pdfa-2b", |fonts| {
    PdfOptions::builder()
      .node(html_fixture("invoice.html"))
      .page(invoice_page())
      .footer(html_fixture("invoice-footer.html"))
      .standard(PdfStandard::A2b)
      .fonts(fonts)
      .build()
  });
  let haystack = String::from_utf8_lossy(&a2b);

  assert!(haystack.starts_with("%PDF-1.7"));
  assert!(haystack.contains("GTS_PDFA1"), "missing output intent");

  let a4 = run_pdf_fixture("invoice-pdfa-4", |fonts| {
    PdfOptions::builder()
      .node(html_fixture("invoice.html"))
      .page(invoice_page())
      .footer(html_fixture("invoice-footer.html"))
      .standard(PdfStandard::A4)
      .fonts(fonts)
      .build()
  });

  assert!(String::from_utf8_lossy(&a4).starts_with("%PDF-2.0"));
}

const FACTUR_X_NAMESPACE: &str = "urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#";

fn factur_x_schema() -> XmpSchema {
  XmpSchema {
    name: "Factur-X PDF/A Extension".to_string(),
    prefix: "fx".to_string(),
    namespace: FACTUR_X_NAMESPACE.to_string(),
    properties: vec![XmpProperty {
      name: "DocumentFileName".to_string(),
      value: "factur-x.xml".to_string(),
      description: "name of the embedded XML invoice file".to_string(),
    }],
  }
}

/// A schema whose prefix cannot be an XML name rejects the render: the XMP
/// writer would serialize it verbatim into a packet nothing can parse.
#[test]
fn invalid_xmp_schema_rejects() {
  let metadata = PdfMetadata {
    xmp: vec![XmpSchema {
      prefix: "1fx bad".to_string(),
      ..factur_x_schema()
    }],
    ..PdfMetadata::default()
  };
  let result = render(
    PdfOptions::builder()
      .node(text("invalid xmp", 16.0))
      .viewport(Viewport::new((200, 100)))
      .fonts(&fonts())
      .metadata(metadata)
      .build(),
    &Warnings::empty(),
  );

  assert!(matches!(result, Err(PdfError::InvalidXmpSchema(prefix)) if prefix == "1fx bad"));
}

/// A character no registered font covers shapes to `.notdef`. It paints nothing
/// and leaves nothing in the text layer, so the render stops and names it
/// instead of handing back a page with the character quietly gone.
#[test]
fn uncovered_character_stops_the_render() {
  let latin_only = {
    let mut fonts = Fonts::default();
    let data = fs::read(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf"),
    )
    .expect("read test font");

    fonts
      .register(FontResource::new(data))
      .expect("load test font");
    fonts
  };
  let render_with = |content: &str| {
    render(
      PdfOptions::builder()
        .node(text(content, 16.0))
        .viewport(Viewport::new((200, 100)))
        .fonts(&latin_only)
        .build(),
      &Warnings::empty(),
    )
  };

  assert!(render_with("covered").is_ok());
  assert!(
    matches!(render_with("uncovered \u{76F4}"), Err(PdfError::UncoveredCharacters(named)) if named == "直 (U+76F4)")
  );
}

/// `placeholder` draws glyph 0; `blank` leaves it out of the run.
#[test]
fn uncovered_character_renders_under_an_uncovered_text_policy() {
  let latin_only = latin_font();
  let render_with = |policy: UncoveredText| {
    render(
      PdfOptions::builder()
        .node(text("uncovered \u{76F4}", 16.0))
        .viewport(Viewport::new((200, 100)))
        .fonts(&latin_only)
        .uncovered_text(policy)
        .build(),
      &Warnings::empty(),
    )
  };

  assert!(matches!(
    render_with(UncoveredText::Error),
    Err(PdfError::UncoveredCharacters(_))
  ));

  let placeholder = render_with(UncoveredText::Placeholder).expect("render with the placeholder");
  let blank = render_with(UncoveredText::Blank).expect("render without the glyph");

  // The primary font shapes the uncovered character in the run of the text before it.
  assert!(
    inflated_text(&placeholder).contains("\\000\\000"),
    "the placeholder policy did not draw glyph 0"
  );
  assert!(
    !inflated_text(&blank).contains("\\000\\000"),
    "the blank policy drew glyph 0"
  );
}

/// A control character draws the font's missing glyph, as in an image, and copies as a space.
#[test]
fn text_control_characters() {
  run_pdf_fixture("text-control-characters", |fonts| {
    PdfOptions::builder()
      .node(column(vec![
        text("line\u{B}break", 24.0),
        text("form\u{C}feed bell\u{7}", 24.0),
        text("next\u{85}line", 24.0),
      ]))
      .viewport(Viewport::new((320, 120)))
      .fonts(fonts)
      .build()
  });
}

/// The box a missing character draws copies as that character, and a control character's as a space.
#[test]
fn a_missing_glyph_reads_as_its_text() {
  let fonts = latin_font();

  for (value, mapping) in [
    ("line\u{B}break", "<0000> <0020>"),
    ("a\u{4E2D}b", "<0000> <4E2D>"),
  ] {
    let pdf = render(
      PdfOptions::builder()
        .node(text(value, 16.0))
        .viewport(Viewport::new((200, 100)))
        .fonts(&fonts)
        .uncovered_text(UncoveredText::Placeholder)
        .build(),
      &Warnings::empty(),
    )
    .expect("render a missing glyph");

    assert!(inflated_text(&pdf).contains(mapping), "{value:?}");
  }
}

/// A standard that forbids glyph 0 leaves a control character's place empty.
#[test]
fn a_control_character_satisfies_every_standard() {
  let fonts = latin_font();

  for policy in [UncoveredText::Error, UncoveredText::Placeholder] {
    let pdf = render(
      PdfOptions::builder()
        .node(text("line\u{B}break", 16.0))
        .viewport(Viewport::new((200, 100)))
        .fonts(&fonts)
        .uncovered_text(policy)
        .standard(PdfStandard::A2b)
        .build(),
      &Warnings::empty(),
    )
    .expect("render a control character as PDF/A-2b");

    assert!(!inflated_text(&pdf).contains("\\000\\000"));
  }
}

/// The render names the standard itself, rather than failing as a generic
/// write error once the writer validates the file.
#[test]
fn a_forbidden_placeholder_names_the_standard() {
  let latin_only = latin_font();
  let render_with = |standard: PdfStandard, tagged: Tagging| {
    render(
      PdfOptions::builder()
        .node(text("uncovered \u{76F4}", 16.0))
        .viewport(Viewport::new((200, 100)))
        .fonts(&latin_only)
        .uncovered_text(UncoveredText::Placeholder)
        .standard(standard)
        .tagged(tagged)
        .build(),
      &Warnings::empty(),
    )
  };

  assert_eq!(
    render_with(PdfStandard::A2b, Tagging::On)
      .expect_err("PDF/A-2b forbids the placeholder")
      .to_string(),
    "No font the text can use draws 直 (U+76F4), and PDF/A-2b forbids the placeholder glyph. \
     Register a font that draws them, or set uncoveredText to \"blank\"."
  );
  assert!(matches!(
    render_with(PdfStandard::None, Tagging::Ua1),
    Err(PdfError::PlaceholderForbidden {
      standard: "PDF/UA-1",
      ..
    })
  ));
  assert!(
    render(
      PdfOptions::builder()
        .node(text("uncovered \u{76F4}", 16.0))
        .viewport(Viewport::new((200, 100)))
        .fonts(&latin_only)
        .uncovered_text(UncoveredText::Blank)
        .standard(PdfStandard::A2b)
        .build(),
      &Warnings::empty()
    )
    .is_ok(),
    "the blank policy should satisfy PDF/A-2b"
  );
}

/// A mark sharing a cluster with a covered letter rides that letter's source
/// range back into the text layer, even with its own glyph dropped.
#[test]
fn an_uncovered_mark_survives_in_the_text_layer() {
  let latin_only = latin_font();
  // U+0301 COMBINING ACUTE ACCENT, which Archivo does not cover.
  let accented = "e\u{301}";
  let blank = render(
    PdfOptions::builder()
      .node(text(accented, 16.0))
      .viewport(Viewport::new((200, 100)))
      .fonts(&latin_only)
      .uncovered_text(UncoveredText::Blank)
      .build(),
    &Warnings::empty(),
  )
  .expect("render without the mark's glyph");

  let bare = render(
    PdfOptions::builder()
      .node(text("e", 16.0))
      .viewport(Viewport::new((200, 100)))
      .fonts(&latin_only)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the letter alone");

  // The bare letter is the control: no mark in the source, no such codepoint.
  assert!(
    !inflated_text(&bare).contains("0301"),
    "the letter alone should map to no combining mark"
  );
  assert!(
    inflated_text(&blank).contains("0301"),
    "the mark left no trace in the text layer"
  );
}

/// The invoice carries a machine-readable XML attachment under PDF/A-3b:
/// the file spec, association kind, and name tree all serialize, the
/// modification date falls back to the metadata creation date, and a custom
/// XMP fragment lands inside the packet the writer writes.
#[test]
fn attachments() {
  let attachment = || Attachment {
    name: "factur-x.xml".to_string(),
    data: b"<invoice total=\"1290\"/>".to_vec(),
    mime_type: Some("application/xml".to_string()),
    description: Some("Factur-X invoice data".to_string()),
    relationship: AttachmentRelationship::Alternative,
    modification_date: None,
  };
  let metadata = || PdfMetadata {
    title: Some("Invoice".to_string()),
    creation_date: Some(PdfDate {
      year: 2026,
      month: 8,
      day: 6,
      hour: 0,
      minute: 0,
      second: 0,
      utc_offset_minutes: 0,
    }),
    xmp: vec![factur_x_schema()],
    ..PdfMetadata::default()
  };
  let a3b = run_pdf_fixture("invoice-pdfa-3b-attachment", |fonts| {
    PdfOptions::builder()
      .node(html_fixture("invoice.html"))
      .page(invoice_page())
      .footer(html_fixture("invoice-footer.html"))
      .standard(PdfStandard::A3b)
      .metadata(metadata())
      .attachments(vec![attachment()])
      .fonts(fonts)
      .build()
  });
  let haystack = String::from_utf8_lossy(&a3b);

  assert!(haystack.contains("factur-x.xml"), "missing file spec name");
  assert!(haystack.contains("/EmbeddedFiles"), "missing name tree");
  assert!(haystack.contains("/AFRelationship"), "missing association");
  // Scoped to the embedded file's Params dict: the Info dict also carries a
  // /ModDate, so a document-wide match would not prove the fallback.
  assert!(
    haystack.contains("/Params<</Size 23/ModDate(D:20260806000000Z)>>"),
    "missing attachment modification date fallback"
  );

  let (packet, _) = haystack
    .split_once("</rdf:RDF>")
    .expect("missing XMP packet");

  assert!(
    packet.contains("<fx:DocumentFileName>factur-x.xml</fx:DocumentFileName>"),
    "custom property missing from the packet"
  );
  // A packet carries at most one schema bag, so the custom entry has to land in
  // the one the writer writes: a second bag makes the whole packet unparseable.
  assert_eq!(
    packet.matches("<pdfaExtension:schemas>").count(),
    1,
    "custom schema entry did not merge into the packet's schema bag"
  );
  assert!(
    packet.contains(FACTUR_X_NAMESPACE),
    "custom schema description missing from the packet"
  );

  // PDF/A-4f is the PDF 2.0 spelling of the same container.
  let a4f = run_pdf_fixture("invoice-pdfa-4f-attachment", |fonts| {
    PdfOptions::builder()
      .node(html_fixture("invoice.html"))
      .page(invoice_page())
      .footer(html_fixture("invoice-footer.html"))
      .standard(PdfStandard::A4f)
      .metadata(metadata())
      .attachments(vec![attachment()])
      .fonts(fonts)
      .build()
  });
  let haystack = String::from_utf8_lossy(&a4f);

  assert!(haystack.starts_with("%PDF-2.0"));
  assert!(haystack.contains("/EmbeddedFiles"), "missing name tree");

  let fonts = fonts();
  let duplicate = render(
    PdfOptions::builder()
      .node(text("dup", 16.0))
      .page(PageOptions::A4)
      .attachments(vec![attachment(), attachment()])
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  );

  assert!(matches!(duplicate, Err(PdfError::DuplicateAttachment(name)) if name == "factur-x.xml"));

  let invalid_mime = render(
    PdfOptions::builder()
      .node(text("mime", 16.0))
      .page(PageOptions::A4)
      .attachments(vec![Attachment {
        mime_type: Some("not-a-mime".to_string()),
        ..attachment()
      }])
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  );

  assert!(matches!(invalid_mime, Err(PdfError::InvalidMimeType(mime)) if mime == "not-a-mime"));

  // PDF/A-2 forbids arbitrary attachments; PDF/A-3 requires the descriptive
  // fields and a date. These reach the render through Rust and wasm callers,
  // which the TypeScript union cannot guard.
  let a2b = render(
    PdfOptions::builder()
      .node(text("a2b", 16.0))
      .page(PageOptions::A4)
      .standard(PdfStandard::A2b)
      .metadata(metadata())
      .attachments(vec![attachment()])
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  );

  assert!(
    matches!(a2b, Err(PdfError::Writer(_))),
    "A-2b must reject attachments"
  );

  for stripped in [
    Attachment {
      mime_type: None,
      ..attachment()
    },
    Attachment {
      description: None,
      ..attachment()
    },
  ] {
    let incomplete = render(
      PdfOptions::builder()
        .node(text("incomplete", 16.0))
        .page(PageOptions::A4)
        .standard(PdfStandard::A3b)
        .metadata(metadata())
        .attachments(vec![stripped])
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    );

    assert!(
      matches!(incomplete, Err(PdfError::Writer(_))),
      "A-3b must require the field"
    );
  }

  let dateless = render(
    PdfOptions::builder()
      .node(text("dateless", 16.0))
      .page(PageOptions::A4)
      .standard(PdfStandard::A3b)
      .attachments(vec![attachment()])
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  );

  assert!(
    matches!(dateless, Err(PdfError::Writer(_))),
    "A-3b must require a date when the metadata fallback is absent"
  );
}

/// A marker belongs to the page of the item's first line, so a list item continuing across pages
/// does not repeat it.
#[test]
fn list_marker_pagination() {
  let doc = r#"<ol style="font-size:16px;line-height:20px;margin:0;">
    <li>one<br>two<br>three<br>four<br>five<br>six<br>seven<br>eight</li>
  </ol>"#;
  let fonts = fonts();
  let page = PageOptions {
    width: 240.0,
    height: 75.0,
    margin: PageMargins::uniform(0.0),
  };
  let pdf = run_pdf_fixture_with("list-marker-pagination", &fonts, |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse list doc"))
      .page(page)
      .tagged(Tagging::Off)
      .fonts(fonts)
      .build()
  });
  let without_marker = render(
    PdfOptions::builder()
      .node(
        from_html(
          &doc.replace("font-size:16px", "list-style:none;font-size:16px"),
          FromHtmlOptions::default(),
        )
        .expect("parse markerless list doc"),
      )
      .page(page)
      .tagged(Tagging::Off)
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render markerless list");

  let extra_shows: Vec<usize> = text_shows_per_page(&pdf)
    .iter()
    .zip(text_shows_per_page(&without_marker))
    .map(|(with, without)| with.len() - without.len())
    .collect();

  assert_eq!(
    extra_shows,
    [1, 0, 0],
    "the ordered marker belongs to the first page alone"
  );
}

/// An item whose first line stays beside a float while the rest of its text moves below it, pages
/// on, keeps its marker beside that first line, as Chrome does.
#[test]
fn a_marker_stays_on_the_page_of_the_first_line() {
  let fonts = fonts();
  let render_item = |list_style: &str| {
    let html = format!(
      r#"<div style="float: right; width: 400px; height: 300px"></div><ol style="margin: 0; padding-left: 30px; font-size: 16px; line-height: 20px; list-style-type: {list_style}"><li><br>below</li></ol>"#
    );

    run_pdf_fixture_with(
      &format!("list-marker-beside-a-float-{list_style}"),
      &fonts,
      |fonts| {
        PdfOptions::builder()
          .node(from_html(&html, FromHtmlOptions::default()).expect("parse list doc"))
          .page(PageOptions {
            width: 300.0,
            height: 80.0,
            margin: PageMargins::uniform(0.0),
          })
          .fonts(fonts)
          .build()
      },
    )
  };
  let shows =
    |pdf: &[u8]| -> Vec<usize> { text_shows_per_page(pdf).iter().map(Vec::len).collect() };

  assert_eq!(shows(&render_item("decimal")), [1, 0, 0, 1]);
  assert_eq!(shows(&render_item("none")), [0, 0, 0, 1]);
}

/// A non-marker in-flow inline box also belongs to the page that owns its
/// line, so a paragraph continuing across pages paints the box once instead
/// of on every page.
#[test]
fn inline_box_pagination() {
  let doc = r#"<p style="font-size:16px;line-height:20px;margin:0;">one<br><span style="display:inline-block">boxed</span><br>three<br>four<br>five<br>six<br>seven<br>eight</p>"#;
  let fonts = fonts();
  let page = PageOptions {
    width: 240.0,
    height: 75.0,
    margin: PageMargins::uniform(0.0),
  };
  let build = |source: &str| {
    render(
      PdfOptions::builder()
        .node(from_html(source, FromHtmlOptions::default()).expect("parse paragraph doc"))
        .page(page)
        .tagged(Tagging::Off)
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    )
    .expect("render paragraph doc")
  };
  let boxed = build(doc);
  let plain = build(&doc.replace(
    r#"<span style="display:inline-block">boxed</span>"#,
    "boxed",
  ));

  assert_eq!(
    text_show_operators(&boxed),
    text_show_operators(&plain),
    "the inline box was repeated across pages"
  );
}

/// The tag tree matches tags exactly, so an uppercase `LI` earns no `LI`
/// element. Its generated marker still has to reach the structure tree as
/// leading content instead of failing the whole render.
#[test]
fn an_uppercase_list_item_renders_tagged() {
  let item = Node::text("Loud item".to_string())
    .with_tag_name("LI")
    .with_style(
      Style::default()
        .with(StyleDeclaration::display(Display::ListItem))
        .with(StyleDeclaration::list_style_type(ListStyleType::Decimal)),
    );
  let list = Node::container(vec![item]).with_tag_name("OL");
  let pdf = render(
    PdfOptions::builder()
      .node(list)
      .page(PageOptions {
        width: 240.0,
        height: 120.0,
        margin: PageMargins::uniform(0.0),
      })
      .tagged(Tagging::On)
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("render uppercase list item tagged");

  let haystack = inflated_text(&pdf);

  assert!(
    !haystack.contains("/S/LI"),
    "an uppercase tag unexpectedly earned an LI element"
  );
}

/// A programmatic `display: list-item` box has no `LI` element to hold an
/// `Lbl`, so its marker label joins the node's own content and reads first,
/// matching the painted order.
#[test]
fn a_programmatic_list_item_reads_its_marker_first() {
  let doc =
    r#"<div style="display:list-item;list-style-type:decimal;font-size:16px;">item text</div>"#;
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse"))
      .page(PageOptions {
        width: 240.0,
        height: 120.0,
        margin: PageMargins::uniform(0.0),
      })
      .tagged(Tagging::On)
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("render");
  let haystack = inflated_text(&pdf);

  // The item's text paints first and takes MCID 0; the marker follows as
  // MCID 1. The paragraph element still has to read the marker first.
  assert!(
    haystack.contains("/K[1 0"),
    "the marker does not read before the item's content"
  );
}

/// A float breaks across pages as Blink's floats do: one that fits stays whole on its page, and a
/// taller one goes on where the page ends.
#[test]
fn a_float_breaks_only_when_it_does_not_fit_its_page() {
  let fonts = fonts();
  let float_heights = |height: u32| {
    let doc = format!(
      r#"<p style="font-size:16px;line-height:20px;margin:0;"><span style="float:right;width:40px;height:{height}px;background:#f00;"></span>one<br>two<br>three<br>four<br>five<br>six</p>"#
    );
    let pdf = render(
      PdfOptions::builder()
        .node(from_html(&doc, FromHtmlOptions::default()).expect("parse float doc"))
        .page(PageOptions {
          width: 240.0,
          height: 75.0,
          margin: PageMargins::uniform(0.0),
        })
        .tagged(Tagging::Off)
        .fonts(&fonts)
        .build(),
      &Warnings::empty(),
    )
    .expect("render float doc");

    page_fill_heights(&pdf)
  };

  assert_eq!(float_heights(65), [65.0]);
  assert_eq!(float_heights(120), [75.0, 45.0]);
}

/// `@page` and its margin boxes draw the images the render was given, as their content and as their
/// backgrounds.
#[test]
fn page_and_margin_boxes_draw_images() {
  const CSS: &str = "
    @page {
      size: 240px 200px;
      margin: 48px;
      background: url(tile) 0 0 / 24px 24px;
      @top-left { content: url(logo) }
      @bottom-right { content: ''; width: 48px; height: 24px; background: url(logo) 0 0 / 12px 12px }
    }
    div { height: 104px; background: white }
  ";
  let image = |color: [u8; 4], edge: u32| {
    let pixels = color.repeat((edge * edge) as usize);

    ImageSource::Bitmap(Arc::new(
      ImageBuffer::from_rgba_bytes(pixels, edge, edge).expect("image buffer"),
    ))
  };
  let pdf = run_pdf_fixture("page-box-images", |fonts| {
    PdfOptions::builder()
      .node(from_html("<div>Content</div>", FromHtmlOptions::default()).expect("parse the page"))
      .stylesheet(Arc::new(StyleSheet::parse(CSS).expect("parse @page")))
      .images(HashMap::from([
        ("tile".into(), image([253, 230, 138, 255], 4)),
        ("logo".into(), image([190, 24, 93, 255], 20)),
      ]))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });

  assert_eq!(inflated_text(&pdf).matches("/Subtype/Image").count(), 2);
}

/// CSS Paged Media §4: the page-margin rules nested in `@page` draw their content in the page's
/// margins, with `counter(page)` and `counter(pages)`, sized and placed as Chromium prints them.
#[test]
fn page_margin_boxes_draw_in_the_margins() {
  const CSS: &str = "
    @page {
      size: 420px 300px;
      margin: 50px 40px;
      font-size: 11px;
      color: #475569;

      @top-left { content: 'Quarterly report'; font-weight: 700 }
      @top-right { content: 'Confidential'; color: #b91c1c }
      @bottom-center { content: 'Page ' counter(page) ' of ' counter(pages) }
      @left-middle { content: ''; width: 6px; margin: 0 auto; background: #93c5fd }
      @bottom-right-corner { content: counter(page, upper-roman); background: #e2e8f0 }
    }
    @page :first {
      @top-left { content: none }
      @top-center { content: 'Cover'; border-bottom: 1px solid #94a3b8 }
    }
    p { margin: 0 0 8px; font-size: 12px; line-height: 16px }
  ";
  let paragraphs: String = (1..=30)
    .map(|index| format!("<p>Paragraph {index} of the report body.</p>"))
    .collect();
  let html = format!("<html><body>{paragraphs}</body></html>");
  let pdf = run_pdf_fixture("page-margin-boxes", |fonts| {
    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse the document"))
      .stylesheet(Arc::new(StyleSheet::parse(CSS).expect("parse @page")))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });

  assert_eq!(page_count(&pdf), 4);
}

/// A `width: 100%` box leaves its auto-sized neighbor no width, whose content still overflows it,
/// as Chromium prints it.
#[test]
fn a_page_margin_box_sized_to_nothing_draws_its_overflow() {
  const CSS: &str = "
    @page {
      size: 400px 300px;
      margin: 60px 30px;

      @top-left { content: 'LEFT HEADER'; width: 100% }
      @top-right { content: 'Invoice INV-2025' }
    }
  ";
  run_pdf_fixture("page-margin-box-zero-width", |fonts| {
    PdfOptions::builder()
      .node(from_html("<p>Body</p>", FromHtmlOptions::default()).expect("parse the document"))
      .stylesheet(Arc::new(StyleSheet::parse(CSS).expect("parse @page")))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });
}

/// CSS Paged Media §5: the page context's `background` covers the page, its `border` and
/// `padding` lie inside the margins around the page area, and a `width` narrower than the page
/// centers the area between `auto` margins, as Chromium prints them.
#[test]
fn the_page_box_has_a_background_border_padding_and_width() {
  const CSS: &str = "
    @page {
      size: 420px 300px;
      margin: 30px auto;
      width: 300px;
      padding: 12px 16px;
      border: 4px solid #1d4ed8;
      background: #eff6ff;
      box-sizing: border-box;

      @top-center { content: 'Page ' counter(page); font-size: 11px; color: #1e3a8a }
    }
    @page :first { border-color: #b91c1c; background: #fef2f2 }
    p { margin: 0 0 8px; font-size: 12px; line-height: 16px }
  ";
  let paragraphs: String = (1..=20)
    .map(|index| format!("<p>Paragraph {index} of the report body.</p>"))
    .collect();
  let html = format!("<html><body>{paragraphs}</body></html>");
  let pdf = run_pdf_fixture("page-box-model", |fonts| {
    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse the document"))
      .stylesheet(Arc::new(StyleSheet::parse(CSS).expect("parse @page")))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });

  assert_eq!(page_count(&pdf), 3);
}

/// `@page` reads the root element, as Blink's `StyleForPage` inherits its style: under
/// `direction: rtl` the first page is a left page, and `em` and `var()` take the root's font size
/// and custom properties.
#[test]
fn at_page_rules_read_the_root_element() {
  const CSS: &str = "
    html { direction: rtl; font-size: 20px; --inner: 3em }
    @page { size: A5; margin: 1em }
    @page :left { margin-left: var(--inner) }
    @page :right { margin-right: var(--inner) }
    p { margin: 0 0 6px; font-size: 11px; line-height: 15px }
  ";
  let paragraphs: String = (1..=90)
    .map(|index| format!("<p>Paragraph {index} wraps across the width each page leaves it.</p>"))
    .collect();
  let html = format!("<html><body>{paragraphs}</body></html>");
  let pdf = run_pdf_fixture("at-page-root-element", |fonts| {
    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse the document"))
      .stylesheet(Arc::new(StyleSheet::parse(CSS).expect("parse @page")))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });

  assert_eq!(page_clip_lefts(&pdf)[..3], [60.0, 20.0, 60.0]);
}

/// The left edge of the page area's clip, the first rectangle on each page, in CSS pixels.
fn page_clip_lefts(pdf: &[u8]) -> Vec<f32> {
  content_streams(pdf)
    .iter()
    .filter_map(|stream| {
      stream
        .split(|byte| *byte == b'\n')
        .find_map(|line| operands(line, "re"))
        .and_then(|operands| operands.first().map(|points| points * 96.0 / 72.0))
    })
    .collect()
}

/// The height of the first rectangle inside the page clip on each page that draws one, in CSS
/// pixels.
fn page_fill_heights(pdf: &[u8]) -> Vec<f32> {
  content_streams(pdf)
    .iter()
    .filter_map(|stream| {
      stream
        .split(|byte| *byte == b'\n')
        .filter_map(|line| operands(line, "re"))
        .skip(1)
        .find_map(|operands| operands.get(3).map(|height| height.abs()))
    })
    .collect()
}

#[test]
fn a_nonconforming_document_names_each_rule_it_breaks() {
  let fonts = fonts();
  let result = render(
    PdfOptions::builder()
      .node(Node::container([text("Untitled", 16.0)]))
      .fonts(&fonts)
      .page(PageOptions::A4)
      .tagged(Tagging::Ua1)
      .build(),
    &Warnings::empty(),
  );
  let message = result.expect_err("breaks PDF/UA-1").to_string();

  assert!(
    message.contains("- PDF/UA-1: the document has no title."),
    "{message}"
  );
  assert!(
    message.contains("- PDF/UA-1: the document has no heading to bookmark."),
    "{message}"
  );
}

/// The report renders tagged under PDF/UA-1 and PDF/A-2a: heading structure,
/// link alt text, document language, title and date all satisfy the
/// validators, and the structure tree serializes.
#[test]
fn tagged_standards() {
  let metadata = || PdfMetadata {
    title: Some("Annual report".into()),
    creation_date: Some(PdfDate {
      year: 2026,
      month: 8,
      day: 6,
      hour: 0,
      minute: 0,
      second: 0,
      utc_offset_minutes: 0,
    }),
    ..Default::default()
  };
  let lang = || takumi_core::style::Lang::parse("en").expect("lang");
  // PDF/UA-1 combined with PDF/A-2a: both validators run on one render.
  let ua1 = run_pdf_fixture("report-tagged-ua1", |fonts| {
    PdfOptions::builder()
      .node(html_fixture("report.html"))
      .page(PageOptions::A4)
      .tagged(Tagging::Ua1)
      .standard(PdfStandard::A2a)
      .lang(Some(lang()))
      .metadata(metadata())
      .fonts(fonts)
      .build()
  });
  let haystack = String::from_utf8_lossy(&ua1);

  assert!(
    haystack.contains("StructTreeRoot"),
    "missing structure tree"
  );

  let list_doc = r#"<main style="display:flex;flex-direction:column;font-size:14px;color:#141414;">
    <h1>Checklist</h1>
    <p>Steps with <strong>bold</strong> and <code>code</code>:</p>
    <ul><li>First item</li><li>Second item</li></ul>
    <ol><li>Ordered one</li><li>Ordered two</li></ol>
    <ol style="list-style-type:upper-roman"><li>Roman one</li></ol>
  </main>"#;

  let list = run_pdf_fixture("list-tagged-ua1", |fonts| {
    PdfOptions::builder()
      .node(from_html(list_doc, FromHtmlOptions::default()).expect("parse list doc"))
      .page(PageOptions::A4)
      .tagged(Tagging::Ua1)
      .lang(Some(lang()))
      .metadata(metadata())
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&list);

  for name in [
    "/S/LI",
    "/S/Lbl",
    "/S/LBody",
    "/ListNumbering/Disc",
    "/ListNumbering/Decimal",
    "/ListNumbering/UpperRoman",
  ] {
    assert!(haystack.contains(name), "missing {name} structure element");
  }
  assert_eq!(haystack.matches("/S/Lbl").count(), 5);

  run_pdf_fixture("report-tagged-a2a", |fonts| {
    PdfOptions::builder()
      .node(html_fixture("report.html"))
      .page(PageOptions::A4)
      .standard(PdfStandard::A2a)
      .lang(Some(lang()))
      .metadata(metadata())
      .fonts(fonts)
      .build()
  });
}

/// An inline-block lays out in a subtree of its own. Its content still belongs
/// to the structure tree, down to the elements nested inside it.
#[test]
fn tagged_inline_block_subtree() {
  let source = r#"<main style="display:flex;flex-direction:column;font-size:14px;color:#141414;">
    <h1>Report</h1>
    <div>Before <span style="display:inline-block;width:160px;"><span style="display:inline-block;"><h2>Inner heading</h2></span></span> after</div>
  </main>"#;

  let pdf = run_pdf_fixture("inline-block-tagged", |fonts| {
    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse inline-block doc"))
      .page(PageOptions::A4)
      .tagged(Tagging::Ua1)
      .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
      .metadata(PdfMetadata {
        title: Some("Report".into()),
        ..Default::default()
      })
      .fonts(fonts)
      .build()
  });

  assert!(
    inflated_text(&pdf).contains("/S/H2"),
    "the element inside the inline-block never reached the structure tree"
  );
}

/// Every structure element takumi emits, under PDF/A-4. A PDF 2.0 tag carries a
/// namespace and a role map that the PDF 1.7 fixtures never exercise.
#[test]
fn structure_types_pdf20() {
  let doc = r##"<main style="display:flex;flex-direction:column;font-size:14px;color:#141414;">
    <h1 id="top">Structure types</h1>
    <section>
      <h2>Prose</h2>
      <p>A paragraph with <strong>bold</strong>, <em>italic</em> and <code>code</code>.</p>
      <blockquote>A quotation on its own.</blockquote>
    </section>
    <article>
      <h3>Lists</h3>
      <ul><li>Unordered one</li><li>Unordered two</li></ul>
      <ol><li>Ordered one</li><li>Ordered two</li></ol>
    </article>
    <figure>
      <img src="pixel" alt="a grey square" style="width:40px;height:40px;" />
      <figcaption>A described pixel.</figcaption>
    </figure>
    <p><a href="#top">Back to the top</a> and <a href="https://example.com">out to the web</a>.</p>
  </main>"##;
  let pdf = run_pdf_fixture("structure-types-a4", |fonts| {
    let buffer = ImageBuffer::from_rgba_bytes(vec![128; 4 * 4 * 4], 4, 4).expect("image buffer");

    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse structure doc"))
      .images(HashMap::from([(
        "pixel".into(),
        ImageSource::Bitmap(Arc::new(buffer)),
      )]))
      .page(PageOptions::A4)
      .standard(PdfStandard::A4)
      .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
      .metadata(PdfMetadata {
        title: Some("Structure types".into()),
        creation_date: Some(PdfDate {
          year: 2026,
          month: 8,
          day: 8,
          hour: 0,
          minute: 0,
          second: 0,
          utc_offset_minutes: 0,
        }),
        ..Default::default()
      })
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  for name in [
    "/Sect",
    "/Art",
    "/H1",
    "/H2",
    "/H3",
    "/P",
    "/BlockQuote",
    "/L",
    "/LI",
    "/Lbl",
    "/LBody",
    "/Figure",
    "/Caption",
    "/Link",
  ] {
    assert!(haystack.contains(name), "missing {name} structure element");
  }
}

/// A lowered table surfaces as `Table → THead/TBody/TFoot → TR → TH/TD` with
/// a `Caption`, `Scope` on header cells and `RowSpan`/`ColSpan` on spanning
/// cells, per ISO 14289-2:2024 §8.2.5.26.
#[test]
fn table_structure_tags() {
  let doc = r##"<div style="width:700px;font-size:14px;color:#141414">
    <h1>Quarterly totals</h1>
    <table>
      <caption>Quarterly totals</caption>
      <thead><tr><th>Region</th><th>Q1</th><th>Q2</th></tr></thead>
      <tbody>
        <tr><th scope="row">North</th><td>10</td><td>20</td></tr>
        <tr><th scope="row" rowspan="2">South</th><td>30</td><td>40</td></tr>
        <tr><td colspan="2">subtotal</td></tr>
      </tbody>
      <tfoot><tr><td>Total</td><td>40</td><td>60</td></tr></tfoot>
    </table>
  </div>"##;
  let pdf = run_pdf_fixture("table-tagged-ua2", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse table doc"))
      .page(PageOptions::A4)
      .standard(PdfStandard::A4)
      .tagged(Tagging::Ua2)
      .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
      .metadata(PdfMetadata {
        title: Some("Quarterly totals".into()),
        creation_date: Some(PdfDate {
          year: 2026,
          month: 8,
          day: 30,
          hour: 0,
          minute: 0,
          second: 0,
          utc_offset_minutes: 0,
        }),
        ..Default::default()
      })
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  for name in [
    "/Table",
    "/THead",
    "/TBody",
    "/TFoot",
    "/TR",
    "/TH",
    "/TD",
    "/Caption",
    "/Scope",
    "/RowSpan 2",
    "/ColSpan 2",
  ] {
    assert!(haystack.contains(name), "missing {name} in the table tags");
  }
}

/// A link on a row or row group joins the structure tree in its last cell, as `TR` admits only cells
/// and a row group only rows.
#[test]
fn a_link_on_a_table_row_or_row_group_joins_the_structure_tree() {
  for tag in ["thead", "tbody", "tfoot", "tr"] {
    let link = |name: &str| {
      if name == tag {
        r#" href="https://example.com""#
      } else {
        ""
      }
    };
    let doc = format!(
      r#"<div style="font-size:14px"><h1>Rows</h1><table>
        <thead{}><tr><th>Head</th></tr></thead>
        <tbody{}><tr{} style="background:#eee"><td>a</td></tr></tbody>
        <tfoot{}><tr><td>Foot</td></tr></tfoot>
      </table></div>"#,
      link("thead"),
      link("tbody"),
      link("tr"),
      link("tfoot"),
    );

    for (tagged, standard) in [
      (Tagging::On, PdfStandard::None),
      (Tagging::Ua2, PdfStandard::A4),
    ] {
      let pdf = render(
        PdfOptions::builder()
          .node(from_html(&doc, FromHtmlOptions::default()).expect("parse table doc"))
          .page(PageOptions::A4)
          .tagged(tagged)
          .standard(standard)
          .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
          .metadata(PdfMetadata {
            title: Some("Rows".into()),
            creation_date: Some(PdfDate {
              year: 2026,
              month: 11,
              day: 2,
              hour: 0,
              minute: 0,
              second: 0,
              utc_offset_minutes: 0,
            }),
            ..Default::default()
          })
          .fonts(&fonts())
          .build(),
        &Warnings::empty(),
      )
      .unwrap_or_else(|error| panic!("a link on <{tag}> failed to render: {error}"));
      let haystack = inflated_text(&pdf);

      assert!(haystack.contains("/Link"), "<{tag}> lost its Link element");
      assert!(
        haystack.contains("https://example.com"),
        "<{tag}> lost its link annotation"
      );
    }
  }
}

/// PDF/UA-2 rides on PDF 2.0, so it pairs with PDF/A-4 and validates the same
/// structure tree PDF/UA-1 does.
#[test]
fn tagged_ua2() {
  let doc = r#"<main style="display:flex;flex-direction:column;font-size:14px;color:#141414;">
    <h1>Accessible report</h1>
    <p>A paragraph of prose.</p>
    <h2>Findings</h2>
    <ul><li>First finding</li><li>Second finding</li></ul>
    <figure>
      <img src="pixel" alt="a grey square" style="width:40px;height:40px;" />
      <figcaption>A described pixel.</figcaption>
    </figure>
  </main>"#;
  let pdf = run_pdf_fixture("report-tagged-ua2", |fonts| {
    let buffer = ImageBuffer::from_rgba_bytes(vec![128; 4 * 4 * 4], 4, 4).expect("image buffer");

    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse ua2 doc"))
      .images(HashMap::from([(
        "pixel".into(),
        ImageSource::Bitmap(Arc::new(buffer)),
      )]))
      .page(PageOptions::A4)
      .standard(PdfStandard::A4)
      .tagged(Tagging::Ua2)
      .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
      .metadata(PdfMetadata {
        title: Some("Accessible report".into()),
        creation_date: Some(PdfDate {
          year: 2026,
          month: 8,
          day: 8,
          hour: 0,
          minute: 0,
          second: 0,
          utc_offset_minutes: 0,
        }),
        ..Default::default()
      })
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert!(
    haystack.contains("<pdfuaid:part>2</pdfuaid:part>"),
    "missing PDF/UA-2 identification"
  );
  assert!(
    haystack.contains("/IDTree"),
    "outline destinations did not name a structure element"
  );
}

/// A border decoration is content no reader should announce, so it belongs in
/// an artifact sequence. A border that paints nothing belongs in no sequence at
/// all: an empty `BMC`/`EMC` pair is a region with nothing in it.
#[test]
fn tagged_borders_are_artifacts() {
  let doc = r#"<main style="display:flex;flex-direction:column;gap:8px;font-size:14px;color:#141414;">
    <h1>Borders</h1>
    <p style="border:3px dashed #b91c1c;padding:4px;">Dashed all round</p>
    <p style="border-top:4px solid rgba(255,0,0,0);border-left:2px solid rgba(0,0,255,0);padding:4px;">Invisible sides</p>
  </main>"#;
  let pdf = run_pdf_fixture("borders-tagged-ua1", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse border doc"))
      .page(PageOptions::A4)
      .standard(PdfStandard::A3a)
      .tagged(Tagging::Ua1)
      .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
      .metadata(PdfMetadata {
        title: Some("Borders".into()),
        creation_date: Some(PdfDate {
          year: 2026,
          month: 8,
          day: 9,
          hour: 0,
          minute: 0,
          second: 0,
          utc_offset_minutes: 0,
        }),
        ..Default::default()
      })
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);
  let stroke = haystack
    .find(" d ")
    .expect("no dashed stroke in the content stream");
  let opened = haystack[..stroke]
    .rfind("/Artifact BMC")
    .expect("the dashed border opened no artifact");

  assert!(
    !haystack[opened..stroke].contains("EMC"),
    "the dashed border strokes outside its artifact"
  );
  for region in haystack.split("/Artifact BMC").skip(1) {
    let region = &region[..region.find("EMC").expect("an artifact was never closed")];

    assert!(
      region
        .split_whitespace()
        .any(|token| matches!(token, "f" | "f*" | "S" | "Do")),
      "an artifact holds no painted content: {region:?}"
    );
  }
}

/// PDF/UA-2 requires the catalog to declare the document language, so a render
/// without one fails instead of writing a file that claims conformance.
#[test]
fn tagged_ua2_needs_lang() {
  let doc = "<main><h1>No language</h1></main>";
  let error = render(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse ua2 doc"))
      .page(PageOptions::A4)
      .standard(PdfStandard::A4)
      .tagged(Tagging::Ua2)
      .metadata(PdfMetadata {
        title: Some("No language".into()),
        creation_date: Some(PdfDate {
          year: 2026,
          month: 8,
          day: 8,
          hour: 0,
          minute: 0,
          second: 0,
          utc_offset_minutes: 0,
        }),
        ..Default::default()
      })
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect_err("a document without a language cannot claim PDF/UA-2");

  assert!(
    format!("{error:?}").contains("NoDocumentLanguage"),
    "unexpected error: {error:?}"
  );
}

/// An image inside a wrapper is an inline box rather than a node of its own,
/// so it draws from the inline layout. Only a direct child of the root used to
/// reach the page.
#[test]
fn inline_images() {
  let doc = r#"<main style="display:flex;flex-direction:column;font-size:14px;color:#141414;">
    <div><img src="wrapped" alt="wrapped in a div" style="width:40px;height:40px;" /></div>
    <div style="display:block">Text before <img src="inline" alt="between words" style="width:20px;height:20px;opacity:0.5;" /> and after.</div>
  </main>"#;
  let pdf = run_pdf_fixture("inline-images", |fonts| {
    // Distinct pixels: the writer dedups images by content, so one bitmap for both
    // would let a single painted box satisfy the assertion below.
    let wrapped = ImageBuffer::from_rgba_bytes(vec![64; 4 * 4 * 4], 4, 4).expect("image buffer");
    let inline = ImageBuffer::from_rgba_bytes(vec![192; 4 * 4 * 4], 4, 4).expect("image buffer");

    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse image doc"))
      .images(HashMap::from([
        ("wrapped".into(), ImageSource::Bitmap(Arc::new(wrapped))),
        ("inline".into(), ImageSource::Bitmap(Arc::new(inline))),
      ]))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  for name in ["/x0 Do", "/x1 Do"] {
    assert!(
      haystack.contains(name),
      "an inline image never reached the page: {name} missing"
    );
  }
  // The second image is half transparent, and an inline box gets its paint
  // state here rather than from the paint list.
  assert!(
    haystack.contains("/ca 0.5"),
    "an inline image ignored its opacity"
  );
}

/// A decorated inline image paints its background, shadow, and border as
/// artifacts, which cannot open inside the image's own tag in the same stream.
#[test]
fn inline_image_decorations_in_a_tagged_document() {
  let doc = r#"<div style="display:block;font-size:14px;">Text before <img src="inline" alt="decorated" style="width:20px;height:20px;background-color:#00f;border:2px solid #f00;box-shadow:2px 2px #0f0;" /> and a faded <img src="inline" alt="faded" style="width:20px;height:20px;opacity:0.5;border:2px solid #f00;box-shadow:2px 2px #0f0;" /> after.</div>"#;
  let pdf = run_pdf_fixture("inline-image-decorations", |fonts| {
    let inline = ImageBuffer::from_rgba_bytes(vec![128; 4 * 4 * 4], 4, 4).expect("image buffer");

    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse image doc"))
      .images(HashMap::from([(
        "inline".into(),
        ImageSource::Bitmap(Arc::new(inline)),
      )]))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert_eq!(
    haystack.matches("/x0 Do").count(),
    2,
    "expected both decorated inline images on the page"
  );
  assert!(
    haystack.contains("/ca 0.5"),
    "expected the faded inline image at half opacity"
  );
}

/// CSS trims a replaced element to its content edge curve, so `border-radius`
/// on an `<img>` rounds the picture and not only the box behind it.
#[test]
fn a_rounded_image_is_clipped_to_its_corner_curve() {
  let render_with = |radius: &str| {
    let doc = format!(
      r#"<div style="display:flex;padding:20px;background-color:#ffffff;"><img src="photo" style="width:200px;height:200px;border-radius:{radius};" /></div>"#
    );
    let photo = ImageBuffer::from_rgba_bytes(vec![64; 8 * 8 * 4], 8, 8).expect("image buffer");

    render_pinned(
      PdfOptions::builder()
        .node(from_html(&doc, FromHtmlOptions::default()).expect("parse image doc"))
        .images(HashMap::from([(
          "photo".into(),
          ImageSource::Bitmap(Arc::new(photo)),
        )]))
        .page(PageOptions::A4)
        .fonts(&fonts())
        .build(),
    )
  };

  let rounded = render_with("60px");
  let square = render_with("0");

  assert!(
    inflated_text(&rounded).contains("/x0 Do"),
    "the image never reached the page"
  );
  // The image fits its box, so nothing overflows: the only curve on the page is
  // the corner the picture is trimmed to.
  assert_eq!(curve_operator_lines(&square), 0);
  assert_eq!(curve_operator_lines(&rounded), 1);
}

/// CSS 2.1 Appendix E paints the outline last, so a negative `outline-offset`
/// draws over the box's own text instead of under it.
#[test]
fn outline_over_content() {
  let doc = r#"<main style="display:flex;font-size:40px;color:#141414;"><div style="display:block;outline:8px solid #ff0000;outline-offset:-8px;background-color:#ffffff;">TEXT</div></main>"#;
  let pdf = run_pdf_fixture("outline-over-content", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse outline doc"))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);
  let outline = haystack.find("1 0 0 rg").expect("no outline fill");
  let glyphs = haystack.find("Tj").or_else(|| haystack.find("TJ"));

  assert!(
    glyphs.is_some_and(|glyphs| outline > glyphs),
    "the outline painted under the text"
  );
}

/// The outline paints after the box's content but still under the box's own
/// transform, so a rotated box's outline rotates with it.
#[test]
fn outline_under_transform() {
  let doc = r#"<main style="display:flex;font-size:30px;color:#141414;"><div style="display:block;transform:rotate(20deg);outline:6px solid #ff0000;">TEXT</div></main>"#;
  let pdf = run_pdf_fixture("outline-under-transform", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse outline doc"))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });
  // The outline's fill has to sit inside the box's own rotation, so the two
  // land in the same `q` block.
  let haystack = inflated_text(&pdf);
  let block = haystack
    .split("q ")
    .find(|block| block.contains("1 0 0 rg"))
    .expect("no outline fill");

  assert!(
    block.starts_with("0.7047695 -0.2565151"),
    "the outline painted outside the box transform"
  );
}

/// An inline-level container is laid out by the inline layout, not the paint
/// list, so it needs a layout pass and a scene of its own to reach the page.
#[test]
fn inline_containers() {
  let doc = r#"<main style="display:flex;flex-direction:column;font-size:20px;color:#141414;">
    <div style="display:block">before <span style="display:inline-block;background-color:#ff0000;">block</span> after</div>
    <div style="display:block">before <span style="display:inline-flex;background-color:#00ff00;"><span>fl</span><span>ex</span></span> after</div>
    <div style="display:block">before <span style="display:inline-block;background-color:#0000ff;"><span style="display:inline-block;background-color:#ffff00;">nested</span></span> after</div>
    <div style="display:block"><span style="float:left;width:30px;height:30px;background-color:#ff00ff;"></span>floated</div>
  </main>"#;
  let pdf = run_pdf_fixture("inline-containers", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse inline doc"))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  for (name, fill) in [
    ("inline-block", "1 0 0 rg"),
    ("inline-flex", "0 1 0 rg"),
    ("nested inline-block", "1 1 0 rg"),
    ("float", "1 0 1 rg"),
  ] {
    assert!(haystack.contains(fill), "{name} never reached the page");
  }
  assert!(
    haystack.matches("Tj").count() + haystack.matches("TJ").count() > 8,
    "text inside the inline containers is missing"
  );
}

/// `alt=""` marks an image decorative: its content is an artifact and no
/// `Figure` element enters the structure tree. A non-empty `alt` still
/// produces a `Figure` that satisfies PDF/UA-1.
#[test]
fn decorative_image_artifact() {
  let doc = r#"<main style="display:flex;flex-direction:column;font-size:14px;color:#141414;">
    <h1>Images</h1>
    <img src="pixel" alt="" style="width:40px;height:40px;" />
    <img src="pixel" alt="a described pixel" style="width:40px;height:40px;" />
  </main>"#;
  let pdf = run_pdf_fixture("decorative-image-ua1", |fonts| {
    let buffer = ImageBuffer::from_rgba_bytes(vec![128; 4 * 4 * 4], 4, 4).expect("image buffer");

    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse image doc"))
      .images(HashMap::from([(
        "pixel".into(),
        ImageSource::Bitmap(Arc::new(buffer)),
      )]))
      .page(PageOptions::A4)
      .tagged(Tagging::Ua1)
      .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
      .metadata(PdfMetadata {
        title: Some("Images".into()),
        ..Default::default()
      })
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert_eq!(
    haystack.matches("/S/Figure").count(),
    1,
    "decorative image must not produce a Figure element"
  );
}

#[test]
fn certificate() {
  run_pdf_fixture("certificate", |fonts| {
    PdfOptions::builder()
      .node(html_fixture("certificate.html"))
      .viewport(Viewport::new((1123, 794)))
      .fonts(fonts)
      .build()
  });
}

/// Headings across a forced page break become outline entries; anchors become
/// link annotations on the page owning their box. An `href="#id"` resolves to
/// a destination in the document, and one pointing at no element is dropped.
#[test]
fn report_links_outline() {
  let pdf = run_pdf_fixture("report-links-outline", |fonts| {
    PdfOptions::builder()
      .node(html_fixture("report.html"))
      .page(PageOptions::A4)
      .outline(true)
      .metadata(PdfMetadata {
        title: Some("Annual report".into()),
        description: Some("Fixture exercising metadata, links, and outline".into()),
        authors: vec!["Takumi".into()],
        keywords: vec!["report".into(), "fixture".into()],
        creator: Some("takumi-pdf fixtures".into()),
        creation_date: None,
        xmp: Vec::new(),
      })
      .fonts(fonts)
      .build()
  });

  // `inflated_text` inflates every deflated stream, so a substring check finds
  // what it is after wherever the object ended up.
  let haystack = inflated_text(&pdf);

  for needle in [
    "https://example.com/numbers",
    "https://example.com/data",
    "/Dest",
    // A percent-encoded fragment resolves to the id it decodes to.
    "(#raw%20data)",
    "/Outlines",
  ] {
    assert!(haystack.contains(needle), "missing {needle} in pdf");
  }

  assert!(
    !haystack.contains("#nowhere"),
    "a fragment matching no element still produced an annotation"
  );
}

/// Measuring at a page lays out at the full page width; counter hooks are
/// filled with three-digit numbers so a counter-only band measures its real
/// height.
#[test]
fn measure_band_at_page_width() {
  let fonts = fonts();
  let band = from_html(
    r#"<div style="display: flex; justify-content: center; font-size: 12px;">
      Page <span class="pageNumber"></span> of <span class="totalPages"></span>
    </div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse band");
  let size = measure(
    MeasureOptions::builder()
      .node(band)
      .page(PageOptions::A4)
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("measure band");

  assert_eq!(size.width, PageOptions::A4.width.floor());
  assert!(size.height >= 12.0, "band height {}", size.height);
}

/// Measuring reports the size the tree laid out at, not the size it was laid
/// out against. A box narrower than the page measures its own width.
#[test]
fn measure_reports_content_width() {
  let fonts = fonts();
  let node = || {
    from_html(
      r#"<div style="border: 1px solid #000; width: 100px; height: 100px;">A</div>"#,
      FromHtmlOptions::default(),
    )
    .expect("parse node")
  };
  let at_page = measure(
    MeasureOptions::builder()
      .node(node())
      .page(PageOptions::A4)
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("measure at page");

  assert_eq!((at_page.width, at_page.height), (100.0, 100.0));

  let at_viewport = measure(
    MeasureOptions::builder()
      .node(node())
      .viewport(Viewport::new((600, Some(400))))
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("measure at viewport");

  assert_eq!((at_viewport.width, at_viewport.height), (100.0, 100.0));
}

/// The node a render starts from is the document's root element, which CSS blockifies, so a
/// container left `display: inline` still measures at its own width and height.
#[test]
fn measure_blockifies_the_root_node() {
  let node = Node::container([text("Hello PDF", 16.0)]).with_style(
    Style::default()
      .with(StyleDeclaration::width(Px(200.0)))
      .with(StyleDeclaration::height(Px(100.0))),
  );
  let size = measure(
    MeasureOptions::builder()
      .node(node)
      .viewport(Viewport::new((600, Some(300))))
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("measure the inline root");

  assert_eq!((size.width, size.height), (200.0, 100.0));
}

/// The root element's box establishes an independent formatting context, so a node holding only a
/// float measures tall enough to enclose it.
#[test]
fn measure_encloses_a_float_in_the_root_node() {
  let node = from_html(
    r#"<div><div style="float: left; width: 50px; height: 80px"></div></div>"#,
    FromHtmlOptions::default(),
  )
  .expect("parse node");
  let size = measure(
    MeasureOptions::builder()
      .node(node)
      .viewport(Viewport::new((600, Some(300))))
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("measure the floating content");

  assert_eq!(size.height, 80.0);
}

/// Without a page, measurement uses the viewport; omitting both is an error.
#[test]
fn measure_viewport_and_missing_viewport() {
  let fonts = fonts();
  let node = || {
    from_html(
      r#"<div style="font-size: 16px;">A line of wrapped text that needs several rows at a narrow width</div>"#,
      FromHtmlOptions::default(),
    )
    .expect("parse node")
  };
  let narrow = measure(
    MeasureOptions::builder()
      .node(node())
      .viewport(Viewport::new((120, None)))
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("measure at viewport");
  let wide = measure(
    MeasureOptions::builder()
      .node(node())
      .viewport(Viewport::new((600, None)))
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("measure at wide viewport");

  assert!(narrow.height > wide.height);
  assert!(
    measure(
      MeasureOptions::builder().node(node()).fonts(&fonts).build(),
      &Warnings::empty()
    )
    .is_err(),
    "expected MissingViewport"
  );
}

/// Font programs that leave the plain TrueType path: CFF outlines become a
/// `CIDFontType0`, colour tables become `Type3` glyph procedures, and a
/// collection file carries several faces. Scripts that reorder or join while
/// shaping ride along, because their `ToUnicode` maps are what the `u` and `a`
/// levels require. Every level renders the same document, so CI's veraPDF step
/// validates each conformance claim the renderer can make.
#[test]
fn font_format_standards() {
  let mut fonts = Fonts::default();
  let mut families = Vec::new();

  for path in [
    "../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf",
    "../assets/fonts/cjk-locl-test/CJKLoclTest.woff2",
    "../assets/fonts/ubuntu/Ubuntu.ttc",
    "../assets/fonts/twemoji/TwemojiMozilla-colr.woff2",
    "../assets/fonts/sil/scheherazade-new-v17-arabic-regular.woff2",
    "../assets/fonts/noto-sans/noto-sans-devanagari-v30-devanagari-regular.woff2",
  ] {
    let data = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).expect("read test font");
    let registered = fonts
      .register(FontResource::new(data))
      .expect("load test font");

    families.push(registered.first().expect("registered family").name.clone());
  }

  let [base, cff, collection, colr, arabic, devanagari]: [String; 6] =
    families.try_into().expect("six families");
  let doc = format!(
    r#"<main style="display:flex;flex-direction:column;font-family:{base};font-size:16px;color:#141414;">
      <h1>Font formats</h1>
      <p lang="zh" style="font-family:{cff};">直 骨 今 海 真 令 説 器</p>
      <p style="font-family:{collection};">A face out of a TrueType collection</p>
      <p style="font-family:{colr};">Colour glyphs 🎉 🚀</p>
      <p lang="ar" style="font-family:{arabic};">نص عربي للتشكيل</p>
      <p lang="hi" style="font-family:{devanagari};">संयुक्ताक्षर क्षत्र</p>
    </main>"#
  );
  let metadata = || PdfMetadata {
    title: Some("Font formats".into()),
    creation_date: Some(PdfDate {
      year: 2026,
      month: 8,
      day: 7,
      hour: 0,
      minute: 0,
      second: 0,
      utc_offset_minutes: 0,
    }),
    ..Default::default()
  };

  for (name, standard) in [
    ("2b", PdfStandard::A2b),
    ("2u", PdfStandard::A2u),
    ("2a", PdfStandard::A2a),
    ("3b", PdfStandard::A3b),
    ("3u", PdfStandard::A3u),
    ("3a", PdfStandard::A3a),
    ("4", PdfStandard::A4),
  ] {
    // PDF/UA-1 is PDF 1.7 only, so it cannot ride along with PDF/A-4.
    let tagging = if standard == PdfStandard::A4 {
      Tagging::On
    } else {
      Tagging::Ua1
    };
    let pdf = run_pdf_fixture_with(&format!("font-formats-pdfa-{name}"), &fonts, |fonts| {
      PdfOptions::builder()
        .node(from_html(&doc, FromHtmlOptions::default()).expect("parse font doc"))
        .page(PageOptions::A4)
        .standard(standard)
        .tagged(tagging)
        .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
        .metadata(metadata())
        .fonts(fonts)
        .build()
    });
    let haystack = inflated_text(&pdf);

    for subtype in ["/CIDFontType0", "/CIDFontType2", "/Type3"] {
      assert!(
        haystack.contains(subtype),
        "missing {subtype} font in font-formats-pdfa-{name}"
      );
    }
    // A paragraph in another language says so, so a reader switches voice
    // rather than reading Arabic aloud in English.
    for lang in ["/Lang(zh)", "/Lang(ar)", "/Lang(hi)"] {
      assert!(
        haystack.contains(lang),
        "missing {lang} in font-formats-pdfa-{name}"
      );
    }
  }
}

/// An inline box carries its own language, and the text around it keeps the
/// paragraph's. The box paints as a box of the page's own scene, so its text is
/// tagged in its own language too.
#[test]
fn inline_box_language() {
  let doc = r#"<main style="display:flex;flex-direction:column;font-size:14px;color:#141414;">
    <h1>Inline language</h1>
    <p lang="ar">before <span style="display:inline-block;" lang="hi">inside</span> after</p>
  </main>"#;
  let pdf = run_pdf_fixture("inline-box-lang-ua1", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse inline lang doc"))
      .page(PageOptions::A4)
      .standard(PdfStandard::A3a)
      .tagged(Tagging::Ua1)
      .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
      .metadata(PdfMetadata {
        title: Some("Inline language".into()),
        creation_date: Some(PdfDate {
          year: 2026,
          month: 8,
          day: 7,
          hour: 0,
          minute: 0,
          second: 0,
          utc_offset_minutes: 0,
        }),
        ..Default::default()
      })
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert!(
    haystack.contains("/Lang(ar)"),
    "the paragraph's text does not carry its language"
  );
  assert!(
    haystack.contains("/Lang(hi)"),
    "the inline box does not carry its own language"
  );
}

/// HTML numbers headings for looks, so a document can open at `h2` or jump
/// from `h1` to `h4`. PDF/UA rejects both, and rejects a list item without a
/// list around it. The structure tree renumbers by nesting depth and gives an
/// orphan item a list of its own. An empty heading is dropped without shifting
/// the ones that follow, and a heading whose text sits in child elements still
/// reaches the outline, which PDF/UA requires.
#[test]
fn heading_levels_and_orphan_list_item() {
  let doc = r#"<main style="display:flex;flex-direction:column;font-size:14px;color:#141414;">
    <h1></h1>
    <h2>Opens below h1</h2>
    <p>Body</p>
    <h4>Skips two levels</h4>
    <h3>Wrapped <strong>bold</strong> text</h3>
    <li>An item with no list</li>
  </main>"#;
  let pdf = run_pdf_fixture("heading-levels-ua1", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse heading doc"))
      .page(PageOptions::A4)
      .standard(PdfStandard::A3a)
      .tagged(Tagging::Ua1)
      .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
      .metadata(PdfMetadata {
        title: Some("Headings".into()),
        creation_date: Some(PdfDate {
          year: 2026,
          month: 8,
          day: 7,
          hour: 0,
          minute: 0,
          second: 0,
          utc_offset_minutes: 0,
        }),
        ..Default::default()
      })
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  for name in ["/S/H1", "/S/H2", "/S/L", "/S/LI"] {
    assert!(haystack.contains(name), "missing {name} structure element");
  }
  assert!(
    !haystack.contains("/S/H4"),
    "heading levels reached the file unnormalized"
  );
  // The structure element carries the same text under `/T`, so the outline's
  // own key is what proves the entry reached the bookmarks.
  assert!(
    haystack.contains("/Title(Wrapped bold text)"),
    "heading with inline children missing from the outline"
  );
}

/// Distinct subsets embedded for a family. Each one is written as
/// `/BaseFont/ABCDEF+Family`, with one tag per instanced font.
fn embedded_subsets(haystack: &str, family: &str) -> usize {
  haystack
    .match_indices("/BaseFont/")
    .filter_map(|(index, marker)| {
      haystack[index + marker.len()..]
        .split(|c: char| !(c.is_ascii_alphanumeric() || "+-,#".contains(c)))
        .next()
    })
    .filter(|name| {
      name
        .split_once('+')
        .is_some_and(|(_, rest)| rest.starts_with(family))
    })
    .collect::<HashSet<_>>()
    .len()
}

/// A variable font must be embedded at the weight the run was shaped at, once
/// per weight. A face with no bold or italic of its own gets the same faux bold
/// and faux oblique the raster renderer applies, so weight survives across
/// scripts either way.
#[test]
fn font_weights() {
  let mut fonts = Fonts::default();
  let mut families = Vec::new();

  for path in [
    "../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf",
    "../assets/fonts/noto-sans/NotoSansTC-VariableFont_wght.woff2",
    "../assets/fonts/sil/scheherazade-new-v17-arabic-regular.woff2",
    "../assets/fonts/noto-sans/noto-sans-devanagari-v30-devanagari-regular.woff2",
  ] {
    let data = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).expect("read test font");
    let registered = fonts
      .register(FontResource::new(data))
      .expect("load test font");

    families.push(registered.first().expect("registered family").name.clone());
  }

  let [latin, chinese, arabic, devanagari]: [String; 4] =
    families.try_into().expect("four families");
  let weights = [100, 300, 400, 600, 700, 900];
  let latin_rows = weights
    .iter()
    .map(|weight| {
      format!(r#"<p style="font-weight:{weight};">Weight {weight} · Variable axis</p>"#)
    })
    .collect::<String>();
  let chinese_rows = weights
    .iter()
    .map(|weight| {
      format!(r#"<p lang="zh-Hant" style="font-family:{chinese};font-weight:{weight};">字重 {weight} 的中文字樣</p>"#)
    })
    .collect::<String>();
  let doc = format!(
    r#"<main style="display:flex;flex-direction:column;font-family:{latin};font-size:16px;color:#141414;">
      <h1 style="font-weight:700;">Font weights</h1>
      {latin_rows}
      <p style="font-style:italic;">Oblique from the same variable face</p>
      {chinese_rows}
      <p lang="ar" style="font-family:{arabic};font-weight:700;">نص عربي عريض</p>
      <p lang="ar" style="font-family:{arabic};">نص عربي عادي</p>
      <p lang="hi" style="font-family:{devanagari};font-weight:700;">मोटा देवनागरी</p>
      <p lang="hi" style="font-family:{devanagari};font-style:italic;">तिरछा देवनागरी</p>
      <p lang="hi" style="font-family:{devanagari};font-weight:700;background-image:linear-gradient(90deg,#ff5f6d,#3a1c71);background-clip:text;color:transparent;">मोटा देवनागरी</p>
    </main>"#
  );

  let pdf = run_pdf_fixture_with("font-weights", &fonts, |fonts| {
    PdfOptions::builder()
      .node(from_html(&doc, FromHtmlOptions::default()).expect("parse weights doc"))
      .page(PageOptions::A4)
      .lang(Some(takumi_core::style::Lang::parse("en").expect("lang")))
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  // One embedded subset per weight: a single subset would mean they all fell
  // back to the variable font's default instance.
  assert_eq!(
    embedded_subsets(&haystack, "Archivo"),
    weights.len(),
    "variable latin face not embedded once per weight"
  );
  assert_eq!(
    embedded_subsets(&haystack, "NotoSansTC"),
    weights.len(),
    "variable chinese face not embedded once per weight"
  );
  // Faux bold strokes what it fills, which is text rendering mode 2.
  assert!(
    haystack.contains(" 2 Tr"),
    "no synthesized bold for the static faces"
  );
  // `background-clip: text` paints through the widened outline as well, so the
  // gradient reaches the stroke colour and not only the fill.
  assert!(
    haystack.contains("/Pattern CS"),
    "clip-text background missing from the synthesized bold outline"
  );
  // The clipped text is transparent, and a colour's alpha lives beside its
  // paint. A stroke built from the paint alone outlines it in solid black.
  assert!(
    stroke_alphas(&haystack).contains(&0.0),
    "faux bold outlines transparent text opaquely"
  );
}

/// `font-variation-settings` instances the embedded font as it shaped the run.
#[test]
fn font_variation_settings() {
  let doc = r#"<main style="display:flex;flex-direction:column;font-family:Archivo;font-size:32px;color:#141414;">
      <p>Default instance</p>
      <p style="font-variation-settings:'wght' 900;">Black through settings</p>
      <p style="font-variation-settings:'wdth' 62;">Condensed through settings</p>
    </main>"#;
  let pdf = run_pdf_fixture_with("font-variation-settings", &latin_font(), |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse variation doc"))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });

  assert_eq!(
    embedded_subsets(&inflated_text(&pdf), "Archivo"),
    3,
    "variation settings not embedded once per instance"
  );
}

/// A variable font's name, `StemV` and `ItalicAngle` are those of the instance it is embedded at.
#[test]
fn variable_font_instance_names() {
  let doc = r#"<main style="display:flex;flex-direction:column;font-family:Archivo;font-size:32px;color:#141414;">
      <p>Regular</p>
      <p style="font-weight:700;">Bold</p>
      <p style="font-weight:450;">Between instances</p>
      <p style="font-weight:700;font-stretch:62.5%;">Condensed bold</p>
    </main>"#;
  let pdf = run_pdf_fixture_with("variable-font-instance-names", &latin_font(), |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse instance doc"))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });
  let text = inflated_text(&pdf);
  let mut descriptors: Vec<_> = text
    .split("/FontName/")
    .skip(1)
    .map(|rest| {
      let name = rest.split(['/', '\n']).next().unwrap_or_default();
      let stem = rest
        .split_once("/StemV ")
        .and_then(|(_, stem)| stem.split(['/', '\n', '>']).next())
        .unwrap_or_default();

      (name.split_once('+').map_or(name, |(_, name)| name), stem)
    })
    .collect();

  descriptors.sort_unstable();
  assert_eq!(
    descriptors,
    [
      ("ArchivoRoman-Bold", "168.6"),
      ("ArchivoRoman-Regular", "95.4"),
      ("ArchivoRoman_450wght", "107.6"),
      ("ArchivoRoman_700wght_62.5wdth", "168.6"),
    ]
  );
}

/// `font-optical-sizing: auto` embeds the font at the `opsz` each size shaped at.
#[test]
fn font_optical_sizing() {
  let mut fonts = Fonts::default();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../assets/fonts/inter/inter-latin-opsz-wght-normal.woff2"),
  )
  .expect("read inter");

  fonts.register(FontResource::new(data)).expect("load inter");

  let doc = r#"<main style="display:flex;flex-direction:column;font-family:Inter;color:#141414;">
      <p style="font-size:14px;">Text size</p>
      <p style="font-size:72px;">Display size</p>
      <p style="font-size:72px;font-optical-sizing:none;">Text cut</p>
    </main>"#;
  let pdf = run_pdf_fixture_with("font-optical-sizing", &fonts, |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse optical sizing doc"))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });

  assert_eq!(
    embedded_subsets(&inflated_text(&pdf), "Inter"),
    2,
    "optical sizes not embedded once per instance"
  );
}

#[test]
fn cid_default_width_is_an_integer() {
  let mut fonts = Fonts::default();
  // A face whose units per em is not 1000 converts to fractional PDF widths, and
  // `/DW` is where the width most glyphs share is written once.
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../assets/fonts/sil/scheherazade-new-v17-arabic-regular.woff2"),
  )
  .expect("read arabic font");
  let arabic = fonts
    .register(FontResource::new(data))
    .expect("load arabic font")
    .first()
    .expect("registered family")
    .name
    .clone();

  let doc = format!(
    r#"<main style="display:flex;flex-direction:column;font-size:16px;color:#141414;">
      <p lang="ar" style="font-family:{arabic};">نص عربي عادي بحروف متكررة</p>
    </main>"#
  );
  let pdf = render_pinned(
    PdfOptions::builder()
      .node(from_html(&doc, FromHtmlOptions::default()).expect("parse arabic doc"))
      .page(PageOptions::A4)
      .lang(Some(takumi_core::style::Lang::parse("ar").expect("lang")))
      .fonts(&fonts)
      .build(),
  );

  let widths = default_widths(&pdf);

  assert!(!widths.is_empty(), "no /DW entry in the document");

  // PDF 32000-1 9.7.4.3 types `/DW` as an integer. Poppler ignores a real one
  // and falls back to the spec default of 1000 instead.
  for width in &widths {
    assert!(!width.contains('.'), "/DW written as a real: {width}");
  }

  let defaults: Vec<f32> = widths
    .iter()
    .map(|width| width.parse().expect("/DW is a number"))
    .collect();

  // Rounding `/DW` leaves the glyphs that shared the fractional width unequal to it, so
  // `/W` has to carry them rather than lose their advance. Such a glyph is the one whose
  // own width rounds to a `/DW` without matching it.
  assert!(
    exception_widths(&pdf).iter().any(|width| defaults
      .iter()
      .any(|default| width != default && (width - default).abs() < 0.5)),
    "no /W entry carries a glyph the rounded /DW displaced"
  );
}

/// A page counter renders in whatever counter style it is given, and a
/// non-decimal style reaches for characters no latin face carries. The counter
/// is generated rather than authored, so nothing in the document tells the
/// caller which font it will need.
#[test]
fn counter_style_needs_a_covering_font() {
  let rows: String = (1..=60)
    .map(|row| format!(r#"<div style="font-size:16px">Row {row}</div>"#))
    .collect();
  let doc = format!(r#"<div style="display:flex;flex-direction:column;width:100%">{rows}</div>"#);
  let footer = r#"<div style="display:flex;font-size:12px"><span class="totalPages trad-chinese-informal"></span></div>"#;
  let paged = |fonts: &Fonts| {
    render(
      PdfOptions::builder()
        .node(from_html(&doc, FromHtmlOptions::default()).expect("parse counter doc"))
        .footer(from_html(footer, FromHtmlOptions::default()).expect("parse counter footer"))
        .page(PageOptions {
          width: 400.0,
          height: 300.0,
          margin: PageMargins::uniform(24.0),
        })
        .fonts(fonts)
        .build(),
      &Warnings::empty(),
    )
  };
  let latin = {
    let mut latin = Fonts::default();
    let data = fs::read(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf"),
    )
    .expect("read latin font");

    latin
      .register(FontResource::new(data))
      .expect("load latin font");
    latin
  };

  assert!(
    matches!(paged(&latin), Err(PdfError::UncoveredCharacters(_))),
    "a chinese counter over a latin face should say what it cannot draw"
  );
  // The shared set carries a CJK face alongside the latin one.
  assert!(paged(&fonts()).is_ok(), "a covered chinese counter renders");
}

/// The stroking alphas a file sets. Read as numbers because `/CA 0` is a prefix
/// of `/CA 0.25`.
fn stroke_alphas(haystack: &str) -> Vec<f32> {
  haystack
    .match_indices("/CA ")
    .filter_map(|(at, marker)| {
      haystack[at + marker.len()..]
        .split(|character: char| !matches!(character, '0'..='9' | '.'))
        .next()?
        .parse()
        .ok()
    })
    .collect()
}

/// Registers both test fonts under one family as two `@font-face` rules would: each at the
/// default `font-weight: normal`, serving only its declared `unicode-range`.
fn ranged_subset_fonts() -> Fonts {
  let mut fonts = Fonts::default();

  for (path, range) in [
    (
      "tests/fonts/noto-sans-tc-caps.subset.ttf",
      UnicodeRange::new(0x4E00, 0x9FFF),
    ),
    (
      "../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf",
      UnicodeRange::new(0x0000, 0x00FF),
    ),
  ] {
    let data = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).expect("read test font");

    fonts
      .register(
        FontResource::new(data)
          .override_info(FontOverride {
            family_name: Some("Grouped".into()),
            weight: Some(400.0),
            ..Default::default()
          })
          .unicode_range(UnicodeRangeSet::from_iter([range])),
      )
      .expect("load test font");
  }
  fonts
}

/// A subset whose `cmap` reaches past its `unicode-range` must not steal codepoints from the
/// subset that declares them. The CJK subset also encodes the ASCII space and the capitals, and
/// registers first, so without the range it takes those and leaves the lowercase to Archivo —
/// one text object per fragment, each repositioned from scratch. Extractors rebuild words from
/// glyph geometry, and that is the shape they read wrong.
#[test]
fn a_ranged_subset_keeps_a_latin_run_whole() {
  let fonts = ranged_subset_fonts();
  let doc = r#"<main style="font-family:Grouped;font-size:16px;">
    <p>Average App Rating</p>
  </main>"#;
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse the doc"))
      .page(PageOptions::A4)
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the ranged family");

  let shows = content_lines(&pdf)
    .filter(|line| line.ends_with(b"TJ") || line.ends_with(b"Tj"))
    .count();

  assert_eq!(shows, 1, "the run was split across {shows} text objects");
}

/// Archivo without its precomposed accented letters, so `Ś` shapes as `S` and a positioned acute.
fn combining_fonts() -> Fonts {
  let mut fonts = Fonts::default();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/archivo-combining.subset.ttf"),
  )
  .expect("read combining font");

  fonts
    .register(FontResource::new(data))
    .expect("load combining font");
  fonts
}

/// A font without `Ś` shapes it as `S` and a positioned acute under one `/ActualText`. Poppler
/// ends that span where its last glyph's advance does, so the acute's character spacing has to
/// reach the end of the `S`, or `pdftotext` reads the gap after it as a space: `Ś winoujś cie`.
#[test]
fn a_cluster_closing_on_a_mark_spans_its_base() {
  let fonts = combining_fonts();
  let pdf = run_pdf_fixture_with("cluster-closing-on-a-mark", &fonts, |fonts| {
    PdfOptions::builder()
      .node(
        from_html(
          r#"<p style="font-size:16px;">Świnoujście</p>"#,
          FromHtmlOptions::default(),
        )
        .expect("parse the doc"),
      )
      .viewport(Viewport::new((240, 48)))
      .fonts(fonts)
      .build()
  });
  let content = content_lines(&pdf)
    .map(|line| String::from_utf8_lossy(&line).into_owned())
    .collect::<Vec<_>>()
    .join("\n");
  let spans = content
    .split("/ActualText")
    .skip(1)
    .filter_map(|span| span.split("EMC").next())
    .collect::<Vec<_>>();

  assert_eq!(spans.len(), 2, "expected a span for each accented letter");

  for span in spans {
    let spacing = span
      .split(" Tc")
      .next()
      .and_then(|before| before.rsplit(' ').next())
      .and_then(|value| value.parse::<f32>().ok());

    assert!(
      spacing.is_some_and(|spacing| spacing > 0.0),
      "the closing acute keeps its own advance: {span}"
    );
    assert!(
      span.trim_end().ends_with("0 Tc"),
      "character spacing outlives its span: {span}"
    );
  }
}

/// The glyphs of a cluster map to their own characters in ToUnicode, as Skia writes them. A
/// viewer that ignores `/ActualText` then reads `S` and U+0301 rather than `Ś` twice, and the
/// plain `S` of a later word still reads as `S`.
#[test]
fn a_clustered_glyph_maps_to_its_own_character() {
  let fonts = combining_fonts();
  let pdf = render(
    PdfOptions::builder()
      .node(
        from_html("<p>Świnoujście Sopot</p>", FromHtmlOptions::default()).expect("parse the doc"),
      )
      .viewport(Viewport::new((240, 48)))
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the decomposed letters");
  let haystack = inflated_text(&pdf);

  // A ToUnicode entry reads `<glyph> <codepoint>`.
  for (codepoint, mapped) in [
    ("0053", true),
    ("0301", true),
    ("015A", false),
    ("015B", false),
  ] {
    assert_eq!(
      haystack.contains(&format!("> <{codepoint}>")),
      mapped,
      "a glyph maps to U+{codepoint}"
    );
  }
}

/// A glyph with no `cmap` codepoint of its own, such as Noto's pre-base matra in `ति`, maps to
/// what the cluster's other glyphs leave of it: `ि`, not the whole `ति` again after `त`.
#[test]
fn a_glyph_without_a_codepoint_maps_to_the_rest_of_its_cluster() {
  let mut fonts = Fonts::default();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../assets/fonts/noto-sans/noto-sans-devanagari-v30-devanagari-regular.woff2"),
  )
  .expect("read devanagari font");

  fonts
    .register(FontResource::new(data))
    .expect("load devanagari font");

  let pdf = render(
    PdfOptions::builder()
      .node(
        from_html(r#"<p lang="hi">तिरछा</p>"#, FromHtmlOptions::default()).expect("parse the doc"),
      )
      .viewport(Viewport::new((240, 48)))
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the reordered cluster");
  let haystack = inflated_text(&pdf);

  assert!(
    haystack.contains("> <093F>"),
    "the matra maps to its own character"
  );
  assert!(
    !haystack.contains("> <0924093F>"),
    "the matra repeats its whole cluster"
  );
}

/// Encoded bitmaps reach the PDF as the bytes they came in as: a JPEG embeds
/// as a `DCTDecode` stream rather than a re-encode of its pixels.
#[test]
fn encoded_bitmaps_embed_their_own_bytes() {
  const JPEG: &[u8] = include_bytes!("images/checker.jpg");
  const WEBP: &[u8] = include_bytes!("images/checker.webp");

  let cache = CacheOptions::builder().max_bytes(1 << 20).build();
  let images: HashMap<Arc<str>, ImageSource> = [("jpeg", JPEG), ("webp", WEBP)]
    .into_iter()
    .map(|(name, bytes)| {
      let source = cache
        .decode_image(bytes, ImageCacheMode::Auto)
        .expect("decode test image");

      (name.into(), source)
    })
    .collect();
  let source = r##"<div style="display: flex; column-gap: 8px; padding: 8px;">
      <img src="jpeg" style="width: 32px; height: 32px;" />
      <img src="webp" style="width: 32px; height: 32px;" />
    </div>"##;
  let pdf = run_pdf_fixture("encoded-bitmaps", |fonts| {
    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse the fixture"))
      .viewport(Viewport::new((120, 48)))
      .images(images.clone())
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert_eq!(
    haystack.matches("/Subtype/Image").count(),
    2,
    "expected an image XObject per source"
  );
  assert!(
    haystack.contains("/DCTDecode"),
    "expected the JPEG to embed as a JPEG stream"
  );
  assert!(
    find(&pdf, JPEG).is_some(),
    "expected the original JPEG bytes in the PDF"
  );
}

/// A PNG whose rows carry no alpha needs no decode: its IDAT stream is already
/// deflate with the PNG predictors, which `/DecodeParms` describes. A paletted
/// source keeps its palette as an `/Indexed` colour space instead of widening
/// every pixel to RGB.
#[test]
fn opaque_pngs_embed_their_own_streams() {
  const RGB: &[u8] = include_bytes!("images/checker.png");
  const INDEXED: &[u8] = include_bytes!("images/checker-indexed.png");

  let cache = CacheOptions::builder().max_bytes(1 << 20).build();
  let images: HashMap<Arc<str>, ImageSource> = [("rgb", RGB), ("indexed", INDEXED)]
    .into_iter()
    .map(|(name, bytes)| {
      let source = cache
        .decode_image(bytes, ImageCacheMode::Auto)
        .expect("decode test image");

      (name.into(), source)
    })
    .collect();
  let source = r##"<div style="display: flex; column-gap: 8px; padding: 8px;">
      <img src="rgb" style="width: 32px; height: 32px;" />
      <img src="indexed" style="width: 32px; height: 32px;" />
    </div>"##;
  let pdf = run_pdf_fixture("png-streams", |fonts| {
    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse the fixture"))
      .viewport(Viewport::new((120, 48)))
      .images(images.clone())
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert_eq!(
    haystack.matches("/Predictor 15").count(),
    2,
    "expected both PNG streams to keep their row predictors"
  );
  assert!(
    haystack.contains("/Indexed"),
    "expected the paletted PNG to keep its palette"
  );

  for (name, bytes) in [("rgb", RGB), ("indexed", INDEXED)] {
    let idat = find(bytes, b"IDAT").expect("an IDAT chunk") + 8;
    let end = find(bytes, b"IEND").expect("an IEND chunk") - 8;

    assert!(
      find(&pdf, &bytes[idat..end]).is_some(),
      "expected the original {name} IDAT bytes in the PDF"
    );
  }
}

/// `/Producer` names takumi and carries the crate version, which tegami keeps
/// in step with the `takumi-pdf` npm package. The fixture harness pins its own
/// producer, so this renders outside it.
#[test]
fn the_producer_carries_the_crate_version() {
  let doc = r#"<div style="width: 40px; height: 40px; background: #000;"></div>"#;
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse the doc"))
      .viewport(Viewport::new((80, 80)))
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("render the doc");
  let haystack = inflated_text(&pdf);

  assert_eq!(
    takumi_pdf::PRODUCER,
    format!("takumi-pdf {}", env!("CARGO_PKG_VERSION")),
    "the producer should name takumi and its version"
  );
  assert!(
    haystack.contains(&format!("/Producer({})", takumi_pdf::PRODUCER)),
    "expected the producer in the info dictionary"
  );
  assert!(
    haystack.contains(&format!("<pdf:Producer>{}", takumi_pdf::PRODUCER)),
    "expected the producer in the XMP packet"
  );
}

fn render_filtered(filter: &str) -> (Vec<u8>, Vec<String>) {
  let cell = format!(
    r#"<div style="filter: {filter}; width: 40px; height: 40px; background: #c33;"></div>"#
  );
  let doc = format!("<div>{cell}{cell}</div>");
  let fonts = fonts();
  let mut options = PdfOptions::builder()
    .node(from_html(&doc, FromHtmlOptions::default()).expect("parse the doc"))
    .viewport(Viewport::new((80, 80)))
    .fonts(&fonts)
    .build();
  pin_producer(&mut options);
  let (pdf, warnings) = Warnings::collect(|warnings| render(options, warnings));
  (
    pdf.expect("render pdf"),
    warnings.iter().map(ToString::to_string).collect(),
  )
}

#[test]
fn blur_and_drop_shadow_are_left_out_with_one_warning_each() {
  let (plain, warnings) = render_filtered("grayscale(1)");
  assert_eq!(warnings, Vec::<String>::new());

  let (omitted, warnings) = render_filtered("blur(4px) grayscale(1) drop-shadow(2px 2px red)");
  assert_eq!(omitted, plain);
  assert_eq!(warnings.len(), 2, "{warnings:?}");
  assert_eq!(
    warnings[0],
    "left out `blur(4px)` of the `filter` of <div>, since a PDF cannot draw it."
  );
  assert!(
    warnings[1].starts_with("left out `drop-shadow("),
    "{warnings:?}"
  );

  let (zero, warnings) = render_filtered("blur(0) grayscale(1)");
  assert_eq!(zero, plain);
  assert_eq!(warnings, Vec::<String>::new());
}

#[test]
fn omitted_filters_keep_the_element_and_its_color_functions() {
  let doc = r##"<div style="display: flex; column-gap: 16px; padding: 16px; background: #fff; font-family: Archivo; font-size: 14px; color: #fff; width: 304px; height: 112px;">
      <div style="filter: blur(4px); width: 80px; height: 80px; background: #c33;">blur</div>
      <div style="filter: drop-shadow(6px 6px 0 #000); width: 80px; height: 80px; background: #36c;">shadow</div>
      <div style="filter: grayscale(1) blur(4px); width: 80px; height: 80px; background: #c33;">gray</div>
    </div>"##;
  run_pdf_fixture("omitted-filters", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse the doc"))
      .viewport(Viewport::new((304, 112)))
      .fonts(fonts)
      .build()
  });
}

/// An image whose bytes will not decode leaves a hole where the page expects a
/// picture. The render stops and names the source.
#[test]
fn an_undecodable_image_stops_the_render() {
  let mut bytes = ImageBuffer::from_rgba_bytes(vec![255; 8 * 8 * 4], 8, 8)
    .expect("an 8x8 buffer")
    .encode_png()
    .expect("encode the png");
  // The IHDR still reports 8x8; the compressed pixels no longer inflate.
  let idat = find(&bytes, b"IDAT").expect("an IDAT chunk") + 8;

  bytes[idat..].fill(0);

  let cache = CacheOptions::builder().max_bytes(1 << 20).build();
  let source = cache
    .decode_image(&bytes, ImageCacheMode::Auto)
    .expect("the png header still parses");
  let doc = r#"<img src="broken" style="filter: grayscale(1); width: 32px; height: 32px;" />"#;
  let error = render(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse the doc"))
      .viewport(Viewport::new((48, 48)))
      .images(HashMap::from([("broken".into(), source)]))
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect_err("a broken image should stop the render");

  assert!(
    matches!(&error, PdfError::UndrawableImage(reason) if reason.starts_with("broken:")),
    "unexpected error: {error:?}"
  );
}

/// A `fixed` box repeats on every page, so the page counters it holds count.
/// The box is the document's only text, which leaves the counters as the only
/// text operations the pages show.
#[test]
fn a_fixed_box_fills_its_page_counters() {
  let doc = r#"<main>
      <div style="position: fixed; bottom: 10px; left: 10px; display: flex; column-gap: 4px; font-size: 12px;">
        <span class="pageNumber"></span><span class="totalPages"></span>
      </div>
      <p style="height: 900px;"></p>
      <p style="height: 900px;"></p>
    </main>"#;
  let pdf = run_pdf_fixture("fixed-page-counters", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse the doc"))
      .page(PageOptions::A4)
      .fonts(fonts)
      .build()
  });
  let shown: Vec<Vec<u8>> = content_lines(&pdf)
    .filter(|line| line.ends_with(b"TJ") || line.ends_with(b"Tj"))
    .collect();

  assert_eq!(
    inflated_text(&pdf).matches("/Count 2").count(),
    1,
    "expected a two-page document"
  );
  assert_eq!(
    shown.len(),
    4,
    "expected both counters on both pages and nothing else"
  );
  assert_ne!(
    shown[0], shown[2],
    "expected the page number to change between pages"
  );
  // The page number before it may be a fraction of a pixel wider on one page, which moves it.
  let text = |line: &[u8]| {
    let at = line
      .windows(2)
      .rposition(|window| window == b"Tm")
      .map_or(0, |at| at + 2);

    line[at..].to_vec()
  };

  assert_eq!(
    text(&shown[1]),
    text(&shown[3]),
    "expected the total to stay the same on both pages"
  );
}

/// A page counter in the content names the page it lands on, which has to
/// render the document that carries the number written by hand.
#[test]
fn a_page_counter_in_the_content_names_its_own_page() {
  let document = |page: &str, total: &str| {
    format!(
      r#"<main>
        <p style="height: 1100px;"></p>
        <p style="font-size: 12px;">page {page} of {total}</p>
      </main>"#
    )
  };
  let hooked = document(
    r#"<span class="pageNumber"></span>"#,
    r#"<span class="totalPages"></span>"#,
  );
  let pdf = run_pdf_fixture("content-page-counters", |fonts| a4_options(&hooked, fonts));
  let numbered = document("<span>2</span>", "<span>2</span>");
  let expected = render_pinned(a4_options(&numbered, &fonts()));

  assert_eq!(
    pdf, expected,
    "content counters did not resolve to page 2 of 2"
  );
}

/// A `fixed` box the initial containing block holds repeats on every page, laid
/// out against the page area rather than the content column: a watermark, which
/// is what the property is for in print. Tagging is on, so the run also covers
/// a repeated link against the tag tree, which only knows the content.
#[test]
fn a_fixed_box_repeats_on_every_page() {
  let doc = r#"<main>
      <div style="position: fixed; inset: 0; display: flex; align-items: center; justify-content: center;">
        <span style="font-size: 48px;">DRAFT</span>
      </div>
      <div style="position: fixed; top: 20px; left: 30px; width: 40px; height: 40px; background: #000;"></div>
      <a href="https://takumi.kane.tw" style="position: fixed; bottom: 10px; left: 10px;">source</a>
      <div style="position: fixed; top: 200px; left: 200px; width: 50px; height: 50px; z-index: -1; background: #eee;"></div>
      <p style="height: 900px;">first</p>
      <p style="height: 900px;">second</p>
    </main>"#;
  let pdf = run_pdf_fixture("fixed-repeats-per-page", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse the doc"))
      .page(PageOptions::A4)
      .tagged(Tagging::On)
      .fonts(fonts)
      .build()
  });
  let haystack = inflated_text(&pdf);

  assert_eq!(
    haystack.matches("/Count 2").count(),
    1,
    "expected a two-page document"
  );
  assert_eq!(
    content_lines(&pdf)
      .filter(|line| line.ends_with(b"TJ") || line.ends_with(b"Tj"))
      .count(),
    6,
    "expected both fixed boxes on both pages, next to each page's own text"
  );
  assert_eq!(
    haystack.matches("/Subtype/Link").count(),
    2,
    "expected the fixed link to be clickable on both pages"
  );

  // Every fixed box paints under one page-space transform, so the operands are
  // page-area pixels: the corner box at its own insets, the watermark centered.
  let corners: Vec<[f32; 4]> = content_lines(&pdf)
    .filter_map(|line| operands(&line, "re"))
    .filter(|rect| rect.len() == 4)
    .map(|rect| [rect[0], rect[1], rect[2], rect[3]])
    .filter(|rect| rect[2] == 40.0 && rect[3] == 40.0)
    .collect();

  assert_eq!(
    corners,
    [[30.0, 20.0, 40.0, 40.0]; 2],
    "expected the offset box at its own insets on both pages"
  );

  let lines: Vec<Vec<u8>> = content_lines(&pdf).collect();
  let under = lines
    .iter()
    .position(|line| find(line, b"200 200 50 50 re").is_some())
    .expect("the z-index: -1 box");
  let first_text = lines
    .iter()
    .position(|line| line.ends_with(b"TJ") || line.ends_with(b"Tj"))
    .expect("some text");

  assert!(
    under < first_text,
    "expected a negative z-index box to paint under the content"
  );

  let watermarks: Vec<(f32, f32)> = content_lines(&pdf)
    .filter(|line| find(line, b"/f0 48 Tf").is_some())
    .filter_map(|line| operands(&line, "Tm"))
    .filter(|matrix| matrix.len() == 6)
    .map(|matrix| (matrix[4], matrix[5]))
    .collect();

  assert_eq!(watermarks.len(), 2, "expected a watermark on both pages");
  assert_eq!(
    watermarks[0], watermarks[1],
    "expected the watermark at the same place on both pages"
  );

  let (_, baseline) = watermarks[0];
  let footer = content_lines(&pdf)
    .filter_map(|line| operands(&line, "Tm"))
    .filter(|matrix| matrix.len() == 6)
    .map(|matrix| matrix[5])
    .fold(0.0_f32, f32::max);

  assert!(
    baseline > 100.0 && baseline < footer - 100.0,
    "expected the watermark centered in the page area, not pinned to an edge: {baseline} of {footer}"
  );
}

/// The numbers preceding a content-stream operator, as the operator's operands.
fn operands(line: &[u8], operator: &str) -> Option<Vec<f32>> {
  let text = std::str::from_utf8(line).ok()?;
  let (before, _) = text.rsplit_once(&format!(" {operator}"))?;

  Some(
    before
      .split_whitespace()
      .rev()
      .map_while(|token| token.parse::<f32>().ok())
      .collect::<Vec<_>>()
      .into_iter()
      .rev()
      .collect(),
  )
}

/// The paper sits under everything, including a box the content would
/// otherwise cover: paper, then the negative `z-index` watermark, then the
/// text.
#[test]
fn the_paper_paints_under_a_repeated_box() {
  let doc = r#"<main>
      <div style="position: fixed; top: 100px; left: 100px; width: 60px; height: 60px; z-index: -1; background: #123456;"></div>
      <p style="height: 900px;">first</p>
      <p style="height: 900px;">second</p>
    </main>"#;
  let pdf = run_pdf_fixture("page-background", |fonts| {
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse the doc"))
      .page(PageOptions::A4)
      .background_color(Color([239, 231, 213, 255]))
      .fonts(fonts)
      .build()
  });
  let lines: Vec<Vec<u8>> = content_lines(&pdf).collect();
  let paper = lines
    .iter()
    .position(|line| find(line, b"0.9373 0.9059 0.8353 rg").is_some())
    .expect("the paper fill");
  let watermark = lines
    .iter()
    .position(|line| find(line, b"100 100 60 60 re").is_some())
    .expect("the repeated box");
  let text = lines
    .iter()
    .position(|line| line.ends_with(b"TJ") || line.ends_with(b"Tj"))
    .expect("some text");

  assert!(
    paper < watermark && watermark < text,
    "expected paper, then the box, then the text: {paper} {watermark} {text}"
  );
}

/// A scaled overflow clip narrows nothing it does not cover on the page, so what it shows stays.
#[test]
fn scaled_overflow_clip_keeps_what_it_shows() {
  let fonts = fonts();
  let html = r##"<div style="display: block; width: 100px; height: 40px; overflow: hidden; transform: scale(2); transform-origin: 0 0"><div style="display: block; height: 30px"></div><div style="display: block; height: 10px; background-color: #123456"></div></div>"##;
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse the doc"))
      .page(PageOptions {
        width: 300.0,
        height: 200.0,
        margin: PageMargins::uniform(10.0),
      })
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the doc");

  assert!(
    inflated_text(&pdf).contains("0.0706 0.2039 0.3373 rg"),
    "the fill the scaled clip shows is missing"
  );
}

/// A badge fragment lands in one page's content stream, the page that owns
/// its line, not re-clipped into every page's.
#[test]
fn paged_inline_span_background_paints_once() {
  let fonts = fonts();
  // One paragraph spanning several pages, so its node survives the per-page
  // bounds pruning and the fragment loop itself must skip foreign pages.
  let words: String =
    "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod ".repeat(30);
  let html = format!(
    r##"<p style="margin: 0; font-size: 16px; color: #141414">{words}<span style="background-color: #fee2e2; padding: 2px 8px; border-radius: 9999px">soon</span> {words}</p>"##
  );
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse the doc"))
      .page(PageOptions {
        width: 400.0,
        height: 300.0,
        margin: PageMargins::uniform(24.0),
      })
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the doc");
  let haystack = inflated_text(&pdf);
  let pages = page_count(&pdf);

  assert!(pages > 1, "the document did not paginate");
  assert_eq!(
    haystack.matches("0.9961 0.8863 0.8863 rg").count(),
    1,
    "the badge fill must be emitted once, on its owning page"
  );
}

fn page_sized_boxes<'g>(fonts: &'g Fonts, page: PageOptions, height: &str) -> PdfOptions<'g> {
  let html = format!(
    r#"<div style="background: #e2e8f0; height: {height}"></div>
       <div style="background: #cbd5e1; height: {height}"></div>
       <div style="background: #94a3b8; height: {height}"></div>"#
  );

  PdfOptions::builder()
    .node(from_html(&html, FromHtmlOptions::default()).expect("parse boxes"))
    .page(page)
    .fonts(fonts)
    .build()
}

/// A box as tall as the page takes one page, in whole pixels or not, as the
/// page area rounds up to whole pixels (A4 is 1122.52px tall).
#[test]
fn a_box_as_tall_as_the_window_fills_exactly_one_page() {
  let fonts = fonts();
  let small = PageOptions {
    width: 300.0,
    height: 160.0,
    margin: PageMargins::uniform(20.0),
  };
  let a4 = PageOptions {
    margin: PageMargins::uniform(0.0),
    ..PageOptions::A4
  };

  assert_eq!(
    page_count(&render_pinned(page_sized_boxes(&fonts, small, "120px"))),
    3,
    "integer window"
  );
  assert_eq!(
    page_count(&run_pdf_fixture_with("page-sized-boxes", &fonts, |fonts| {
      page_sized_boxes(fonts, a4, "297mm")
    })),
    3,
    "a4 in mm"
  );
  assert_eq!(
    page_count(&render_pinned(page_sized_boxes(&fonts, a4, "1122.52px"))),
    3,
    "a4 in rounded px"
  );
}

/// A box a forced break puts at the top of an A4 page paints on that page
/// only, not as a line along the bottom of the page before it.
#[test]
fn a_box_at_the_top_of_a_page_paints_only_on_that_page() {
  let fonts = fonts();
  let html = r##"<div style="height: 200px"></div>
    <div style="break-before: page; height: 200px"></div>
    <div style="break-before: page; height: 100px; background-color: #0d0035"></div>"##;
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse the doc"))
      .page(PageOptions {
        margin: PageMargins::uniform(0.0),
        ..PageOptions::A4
      })
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("render the doc");

  assert_eq!(page_count(&pdf), 3);
  assert_eq!(
    inflated_text(&pdf).matches("0.051 0 0.2078 rg").count(),
    1,
    "the box must paint on its own page only"
  );
}

/// Viewport units in paged content resolve against the page area, as in
/// print media, although the column lays out at unbounded height.
#[test]
fn viewport_units_in_paged_content_take_the_page_area() {
  let fonts = fonts();
  let a4 = PageOptions {
    margin: PageMargins::uniform(0.0),
    ..PageOptions::A4
  };

  assert_eq!(
    page_count(&run_pdf_fixture_with(
      "page-area-viewport-units",
      &fonts,
      |fonts| { page_sized_boxes(fonts, a4, "100vh") }
    )),
    3
  );
  let column = PdfOptions::builder()
    .node(
      from_html(
        r#"<div style="width: 50vw; height: 50vh; background: #e2e8f0"></div>
           <div style="width: 100vw; height: 50vmin; background: #cbd5e1"></div>
           <div style="height: 40vmax; background: #94a3b8"></div>"#,
        FromHtmlOptions::default(),
      )
      .expect("parse viewport unit boxes"),
    )
    .page(PageOptions {
      width: 300.0,
      height: 160.0,
      margin: PageMargins::uniform(20.0),
    })
    .fonts(&fonts)
    .build();

  assert_eq!(
    page_count(&render_pinned(column)),
    2,
    "50vh + 50vmin + 40vmax = 60 + 60 + 104 in a 120 window"
  );
}

fn page_rule_options<'g>(fonts: &'g Fonts, pages: PageRules) -> PdfOptions<'g> {
  let filler: String = (1..=40)
    .map(|line| format!("<p style=\"margin: 0\">line {line}</p>"))
    .collect();
  let html = format!(r#"<div style="font-size: 12px; color: #141414">{filler}</div>"#);

  PdfOptions::builder()
    .node(from_html(&html, FromHtmlOptions::default()).expect("parse filler"))
    .page(PageOptions {
      width: 300.0,
      height: 200.0,
      margin: PageMargins::AUTO,
    })
    .header(text("Running header", 10.0))
    .footer(text("Page footer", 10.0))
    .pages(pages)
    .fonts(fonts)
    .build()
}

/// Page rules: the header stays off the first page, the last page swaps
/// in a taller closing footer, and the automatic margin fits the tallest band
/// on every page, so the pages break where they would with that footer on
/// every page.
#[test]
fn page_rules_override_the_bands_per_page() {
  let fonts = fonts();
  let closing = || {
    column(vec![
      text("Thank you for your business.", 12.0),
      text("Terms: net 30.", 12.0),
    ])
  };
  let pdf = run_pdf_fixture_with("page-rules", &fonts, |fonts| {
    page_rule_options(
      fonts,
      PageRules {
        first: PageOverride {
          header: Some(Band::Off),
          ..PageOverride::default()
        },
        last: PageOverride {
          footer: Some(closing().into()),
          ..PageOverride::default()
        },
        ..PageRules::default()
      },
    )
  });
  let closing_everywhere = render_pinned(page_rule_options(
    &fonts,
    PageRules {
      odd: PageOverride {
        footer: Some(closing().into()),
        ..PageOverride::default()
      },
      even: PageOverride {
        footer: Some(closing().into()),
        ..PageOverride::default()
      },
      ..PageRules::default()
    },
  ));

  assert!(page_count(&pdf) > 2);
  assert_eq!(page_count(&pdf), page_count(&closing_everywhere));
}

/// Each field falls through `first`, `last`, the page's parity, then the
/// document's own setting, and `Band::Off` stops the fall.
#[test]
fn page_rules_pick_first_then_last_then_parity_then_the_document() {
  let node = |name: &str| text(name, 10.0);
  let variants = PageRules {
    first: PageOverride {
      header: Some(node("first").into()),
      ..PageOverride::default()
    },
    last: PageOverride {
      header: Some(Band::Off),
      footer: Some(node("last footer").into()),
    },
    odd: PageOverride {
      header: Some(node("odd").into()),
      ..PageOverride::default()
    },
    even: PageOverride::default(),
  };
  let header = variants
    .header_band(Some(&node("document")))
    .expect("a header");
  let footer = variants.footer_band(None).expect("a footer");
  let name = |band: &PageBand, page: usize, pages: usize| {
    band.for_page(page, pages).map(|node| match &node.kind {
      NodeKind::Text(data) => data.text.clone(),
      _ => String::new(),
    })
  };

  assert_eq!(name(&header, 1, 1).as_deref(), Some("first"));
  assert_eq!(name(&header, 1, 4).as_deref(), Some("first"));
  assert_eq!(name(&header, 2, 4).as_deref(), Some("document"));
  assert_eq!(name(&header, 3, 4).as_deref(), Some("odd"));
  assert_eq!(name(&header, 4, 4), None);
  assert_eq!(name(&footer, 3, 4), None);
  assert_eq!(name(&footer, 4, 4).as_deref(), Some("last footer"));
  assert!(PageRules::default().footer_band(None).is_none());
}

/// A table taller than one layout grid keeps every row below the one before
/// it, and every row in the structure tree.
#[test]
fn a_table_taller_than_one_grid_keeps_every_row() {
  const ROWS: usize = 10_050;

  let doc = format!(
    r#"<table style="table-layout:fixed;width:100px;border-spacing:0">
      <thead><tr><th style="height:4px;padding:0"></th></tr></thead>
      <tbody>{}</tbody>
    </table>"#,
    r#"<tr><td style="height:4px;padding:0"></td></tr>"#.repeat(ROWS)
  );
  let node = || from_html(&doc, FromHtmlOptions::default()).expect("parse table");
  let fonts = fonts();
  let size = measure(
    MeasureOptions::builder()
      .node(node())
      .viewport(Viewport::new((100, 100)))
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  )
  .expect("measure table");

  assert_eq!(size.height, (ROWS + 1) as f32 * 4.0);

  let pdf = render_pinned(
    PdfOptions::builder()
      .node(node())
      .page(PageOptions::A4)
      .fonts(&fonts)
      .build(),
  );

  assert_eq!(inflated_text(&pdf).matches("/S/TR").count(), ROWS + 1);
}

/// A zero-width non-joiner keeps a glyph of its own that maps back to U+200C alone, so a reader
/// that follows `ToUnicode`, as Poppler does, extracts each one between the letters it sits between
/// in the source, in right-to-left Persian too. A mapping that joined it to a letter read it on the
/// letter's other side.
#[test]
fn persian_zero_width_non_joiners_keep_their_own_glyph() {
  let mut fonts = Fonts::default();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../assets/fonts/sil/scheherazade-new-v17-arabic-regular.woff2"),
  )
  .expect("read arabic font");
  let family = fonts
    .register(FontResource::new(data))
    .expect("load arabic font")
    .first()
    .expect("registered family")
    .name
    .clone();
  let doc = format!(
    r#"<p dir="rtl" lang="fa" style="font-family:{family};font-size:24px">سه‌ماهه می‌دهد لپ‌تاپ‌ها</p>"#
  );
  let pdf = render_pinned(
    PdfOptions::builder()
      .node(from_html(&doc, FromHtmlOptions::default()).expect("parse persian doc"))
      .page(PageOptions::A4)
      .fonts(&fonts)
      .build(),
  );
  let mappings: Vec<String> = inflated_text(&pdf)
    .lines()
    .filter(|line| line.contains("200C"))
    .filter_map(|line| line.rsplit('<').next())
    .map(|destination| destination.trim_end_matches('>').to_owned())
    .collect();

  assert!(!mappings.is_empty(), "no ToUnicode entry for U+200C");
  assert!(
    mappings.iter().all(|destination| destination == "200C"),
    "U+200C joined to another character: {mappings:?}"
  );
}

/// A synthesized italic leans right by a quarter, as raster output does, about its own baseline,
/// so it stays where its advance puts it.
#[test]
fn synthesized_italic_leans_right_about_the_baseline() {
  let fonts = latin_font();
  let doc = r#"<p style="margin:0">one <i>two</i> three</p><p style="margin:40px 0 0">one <i>two</i> three</p>"#;
  let pdf = render_pinned(
    PdfOptions::builder()
      .node(from_html(doc, FromHtmlOptions::default()).expect("parse italic doc"))
      .page(PageOptions::A4)
      .fonts(&fonts)
      .build(),
  );
  let lines: Vec<String> = content_lines(&pdf)
    .map(|line| String::from_utf8_lossy(&line).into_owned())
    .collect();
  // The six operands before `operator`, as `cm` and `Tm` take.
  let numbers = |line: &str, operator: &str| -> Vec<f32> {
    let tokens: Vec<&str> = line[..line.find(operator).expect("operator in line")]
      .split_whitespace()
      .collect();

    tokens[tokens.len() - 6..]
      .iter()
      .map(|token| token.parse().expect("numeric operand"))
      .collect()
  };
  let upright_x = lines
    .iter()
    .find(|line| line.contains(" cm") && numbers(line, " cm")[2] == 0.0)
    .map(|line| numbers(line, " cm")[4])
    .expect("an upright run");
  let mut sheared = 0;

  for (index, line) in lines.iter().enumerate() {
    if !line.contains(" cm") {
      continue;
    }

    let [a, _, c, _, e, _] = numbers(line, " cm")[..] else {
      panic!("cm takes six operands: {line}");
    };

    if c == 0.0 {
      continue;
    }

    let baseline = lines[index..]
      .iter()
      .find(|line| line.contains(" Tm"))
      .map(|line| numbers(line, " Tm")[5])
      .expect("a text matrix after the shear");

    sheared += 1;
    // Device y points down, so a glyph's top lands right of its foot when `c` is negative.
    assert!(
      (c / a + 0.25).abs() < 1e-4,
      "slant {} where a right lean is -0.25",
      c / a
    );
    assert!(
      (c * baseline + e - upright_x).abs() < 0.01,
      "baseline moved by {} pt under a {a} {c} shear",
      c * baseline + e - upright_x
    );
  }

  assert_eq!(sheared, 2, "expected one sheared run per paragraph");
}

/// 320x240 pages with 24px margins, so a few lines fill one.
const STREAM_PAGE: PageOptions = PageOptions {
  width: 320.0,
  height: 240.0,
  margin: PageMargins::uniform(24.0),
};

fn stream_options<'f>(source: &str, fonts: &'f Fonts) -> PdfOptions<'f> {
  PdfOptions::builder()
    .node(from_html(source, FromHtmlOptions::default()).expect("parse the streaming fixture"))
    .page(STREAM_PAGE)
    .fonts(fonts)
    .build()
}

/// A section on a page of its own, with a heading and a few lines.
fn stream_section(id: &str, title: &str, lines: usize) -> String {
  let body: String = (1..=lines)
    .map(|line| format!("<div>{title}, line {line}</div>"))
    .collect();

  format!(
    r#"<div id="{id}" style="display: flex; flex-direction: column; break-before: page;"><h2 style="font-size: 18px; margin: 0;">{title}</h2>{body}</div>"#
  )
}

fn stream_document(head: &str, sections: &[(&str, &str, usize)], tail: &str) -> String {
  let sections: String = sections
    .iter()
    .map(|&(id, title, lines)| stream_section(id, title, lines))
    .collect();

  format!(
    r#"<div style="display: flex; flex-direction: column; width: 100%; font-size: 14px; color: #141414;">{head}{sections}{tail}</div>"#
  )
}

/// A link on the first page names a section on the fourth, and a link to a missing id loses its
/// annotation.
#[test]
fn stream_forward_link() {
  let source = stream_document(
    r##"<a href="#last" style="display: flex;">Jump to the last section</a>
      <a href="#missing" style="display: flex;">Nowhere</a>
      <h1 id="first" style="font-size: 22px; margin: 0;">First</h1>"##,
    &[
      ("middle", "Middle", 4),
      ("later", "Later", 4),
      ("last", "Last", 4),
    ],
    r##"<a href="#first" style="display: flex;">Back to the top</a>"##,
  );

  let pdf = run_pdf_fixture("stream-forward-link", |fonts| {
    let mut options = stream_options(&source, fonts);

    options.outline = true;
    options
  });

  assert_eq!(page_count(&pdf), 4);
  assert_eq!(
    String::from_utf8_lossy(&pdf)
      .matches("/Subtype/Link")
      .count(),
    2,
    "the link to a missing id is dropped"
  );
}

/// A header and a repeated fixed box read the page count, and the header is taller than the margin.
#[test]
fn stream_total_pages_band() {
  let source = stream_document(
    r#"<div class="fixed-count" style="position: fixed; right: 4px; bottom: 4px; font-size: 10px;">of <span class="totalPages"></span></div>"#,
    &[("a", "Alpha", 6), ("b", "Beta", 6), ("c", "Gamma", 6)],
    "",
  );

  let pdf = run_pdf_fixture("stream-total-pages-band", |fonts| {
    let mut options = stream_options(&source, fonts);

    options.page = Some(PageOptions {
      margin: PageMargins {
        top: PageMargin::Auto,
        ..PageMargins::uniform(24.0)
      },
      ..STREAM_PAGE
    });
    options.header = Some(
      from_html(
        r#"<div style="font-size: 30px;">Page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
        FromHtmlOptions::default(),
      )
      .expect("parse the header"),
    );
    options
  });

  assert!(page_count(&pdf) >= 3);
}

/// Page, total and target counters in the content, read after a pass of layout.
#[test]
fn stream_content_counters() {
  let source = stream_document(
    r##"<a href="#c" style="display: flex; column-gap: 4px;">Chapter <span class="targetPageNumber"></span></a>
      <div>This report has <span class="totalPages"></span> pages, and this is page <span class="pageNumber"></span>.</div>"##,
    &[("a", "Alpha", 5), ("b", "Beta", 5), ("c", "Gamma", 5)],
    r#"<div>End of page <span class="pageNumber"></span> of <span class="totalPages"></span></div>"#,
  );

  let pdf = run_pdf_fixture("stream-content-counters", |fonts| {
    stream_options(&source, fonts)
  });

  assert_eq!(page_count(&pdf), 4);
}

/// Pages 1, 3 and 5 of five are kept, and the outline still reads the dropped pages' headings.
#[test]
fn stream_page_ranges_drop_middle_pages() {
  let source = stream_document(
    r#"<h1 id="top" style="font-size: 22px; margin: 0;">Report</h1>"#,
    &[
      ("b", "Beta", 4),
      ("c", "Gamma", 4),
      ("d", "Delta", 4),
      ("e", "Epsilon", 4),
    ],
    "",
  );

  let pdf = run_pdf_fixture("stream-page-ranges-middle", |fonts| {
    let mut options = stream_options(&source, fonts);

    options.outline = true;
    options.page_ranges = Some(vec![
      PageRange::single(1),
      PageRange::single(3),
      PageRange::single(5),
    ]);
    options
  });

  assert_eq!(page_count(&pdf), 3);
}

/// A tagged document with an outline and links out of the document over several pages.
#[test]
fn stream_tagged_outline() {
  let source = stream_document(
    r##"<h1 style="font-size: 22px; margin: 0;">Report</h1>
      <a href="https://example.com/report" style="display: flex;">Online</a>
      <a href="mailto:report@example.com" style="display: flex;">Write to us</a>"##,
    &[("one", "One", 6), ("two", "Two", 6), ("three", "Three", 6)],
    r#"<a href="https://example.com/end" style="display: flex;">The end</a>"#,
  );

  let pdf = run_pdf_fixture("stream-tagged-outline", |fonts| {
    let mut options = stream_options(&source, fonts);

    options.outline = true;
    options.tagged = Tagging::On;
    options
  });

  assert!(String::from_utf8_lossy(&pdf).contains("/StructTreeRoot"));
}

/// A box on the fourth page with a transform paints on the first, three pages back.
#[test]
fn stream_transform_paints_three_pages_back() {
  let source = stream_document(
    "",
    &[
      ("a", "Alpha", 3),
      ("b", "Beta", 3),
      ("c", "Gamma", 3),
      ("d", "Delta", 3),
    ],
    "",
  )
  .replace(
    "Delta, line 3</div>",
    r#"Delta, line 3</div><div style="width: 120px; height: 30px; background-color: rgb(200, 40, 40); transform: translateY(-576px);"></div>"#,
  );

  let pdf = run_pdf_fixture("stream-transform-three-pages-back", |fonts| {
    stream_options(&source, fonts)
  });

  assert_eq!(page_count(&pdf), 4);
}

/// A `position: relative` root with a `bottom: 0` child, held back to its last fragment.
#[test]
fn stream_relative_body_with_bottom_child() {
  let source = format!(
    r#"<div style="position: relative; display: flex; flex-direction: column; width: 100%; font-size: 14px; color: #141414;">{}<div style="position: absolute; bottom: 0; left: 0; height: 24px; width: 160px; background-color: rgb(40, 120, 200);">Watermark</div></div>"#,
    (1..=40)
      .map(|line| format!("<div>Line {line}</div>"))
      .collect::<String>()
  );

  let pdf = run_pdf_fixture("stream-relative-body-bottom", |fonts| {
    stream_options(&source, fonts)
  });

  assert!(page_count(&pdf) >= 3);
}

/// Each page's `/MediaBox` width and height in pt, in page order.
fn media_boxes(pdf: &[u8]) -> Vec<(f32, f32)> {
  String::from_utf8_lossy(pdf)
    .split("/MediaBox[0 0 ")
    .skip(1)
    .map(|rest| {
      let mut numbers = rest
        .split([' ', ']'])
        .map(|number| number.parse::<f32>().expect("a MediaBox number"));

      (
        numbers.next().expect("a width"),
        numbers.next().expect("a height"),
      )
    })
    .collect()
}

/// `@page` sizes and margins the pages as Blink's `StyleForPage` does: the first page by its
/// `:first` rule, then the left and right pages by theirs. Each page lays its content and its
/// repeated `fixed` box out at its own page area, and its footer band at its own width.
#[test]
fn at_page_rules_size_and_margin_the_first_left_and_right_pages() {
  const CSS: &str = "
    @page { size: A5; margin: 10mm }
    @page :first { size: A5 landscape; margin-top: 20mm }
    @page :left { margin-left: 25mm }
    @page :right { margin-right: 25mm }
    p { margin: 0 0 6px; font-size: 11px; line-height: 15px }
    .rule { position: fixed; top: 0; left: 0; right: 0; height: 2px; background: #2f6fde }
  ";
  let paragraphs: String = iter::once(r#"<div class="rule"></div>"#.to_owned())
    .chain((1..=75)
    .map(|index| {
      format!(
        "<p>Paragraph {index} runs long enough to wrap, so the width of each page decides where its lines break.</p>"
      )
    }))
    .collect();
  let pdf = run_pdf_fixture("at-page-first-left-right", |fonts| {
    PdfOptions::builder()
      .node(from_html(&paragraphs, FromHtmlOptions::default()).expect("parse the paragraphs"))
      .stylesheet(Arc::new(StyleSheet::parse(CSS).expect("parse @page")))
      .page(PageOptions::A4)
      .footer(
        from_html(
          r#"<div style="text-align: center; font-size: 10px; color: #141414; border-top: 1px solid #b4b4b4">
            Page <span class="pageNumber"></span> of <span class="totalPages"></span>
          </div>"#,
          FromHtmlOptions::default(),
        )
        .expect("parse the footer"),
      )
      .fonts(fonts)
      .build()
  });
  let boxes = media_boxes(&pdf);
  let a5 = (148.0 * 72.0 / 25.4, 210.0 * 72.0 / 25.4);

  assert!(boxes.len() >= 4, "{boxes:?}");
  for (page, &(width, height)) in boxes.iter().enumerate() {
    let expected = if page == 0 { (a5.1, a5.0) } else { a5 };

    assert!(
      (width - expected.0).abs() < 0.5 && (height - expected.1).abs() < 0.5,
      "page {page} is {width}x{height}, not {expected:?}"
    );
  }
}

/// The `page` property puts a box on a named page, which `@page` rules of that name size and
/// margin, as Blink's named pages do: a cover, the body, a landscape spread for a wide table, and
/// the body again. A change of page name breaks the page.
#[test]
fn named_pages_take_the_page_rules_of_their_name() {
  const CSS: &str = "
    @page { size: A5; margin: 15mm }
    @page cover { margin: 40mm 20mm }
    @page wide { size: A5 landscape; margin: 10mm }
    .cover { page: cover; font-size: 28px; font-weight: 700 }
    .wide { page: wide }
    p { margin: 0 0 6px; font-size: 11px; line-height: 15px }
    table { width: 100%; border-collapse: collapse; font-size: 10px }
    td { border: 1px solid #b4b4b4; padding: 2px 4px }
  ";
  let paragraph = |index: usize| {
    format!(
      "<p>Paragraph {index} sits on the body pages, between the cover and the wide table.</p>"
    )
  };
  let row = |index: usize| {
    format!(
      "<tr>{}</tr>",
      (1..=8)
        .map(|column| format!("<td>Row {index}, column {column}</td>"))
        .collect::<String>()
    )
  };
  let html = format!(
    r#"<div class="cover">Named pages</div>{}<div class="wide"><table>{}</table></div>{}"#,
    (1..=6).map(paragraph).collect::<String>(),
    (1..=12).map(row).collect::<String>(),
    (7..=12).map(paragraph).collect::<String>(),
  );
  let pdf = run_pdf_fixture("named-pages", |fonts| {
    PdfOptions::builder()
      .node(from_html(&html, FromHtmlOptions::default()).expect("parse the document"))
      .stylesheet(Arc::new(
        StyleSheet::parse(CSS).expect("parse the named pages"),
      ))
      .page(PageOptions::A4)
      .footer(
        from_html(
          r#"<div style="text-align: center; font-size: 10px; color: #141414">
            Page <span class="pageNumber"></span> of <span class="totalPages"></span>
          </div>"#,
          FromHtmlOptions::default(),
        )
        .expect("parse the footer"),
      )
      .fonts(fonts)
      .build()
  });
  let a5 = (148.0 * 72.0 / 25.4, 210.0 * 72.0 / 25.4);
  let landscape = (a5.1, a5.0);
  let boxes = media_boxes(&pdf);

  assert_eq!(boxes.len(), 4, "{boxes:?}");
  for (page, (&(width, height), expected)) in boxes.iter().zip([a5, a5, landscape, a5]).enumerate()
  {
    assert!(
      (width - expected.0).abs() < 0.5 && (height - expected.1).abs() < 0.5,
      "page {page} is {width}x{height}, not {expected:?}"
    );
  }
}

/// A paged PDF draws a line on the page that shows it: text in a rotated box on its own page, a
/// line an overflow clip cuts in half on the page holding its visible half, and a line a clip cuts
/// at the page edge on the page above it.
#[test]
fn paged_lines_under_a_transform_or_a_clip() {
  let render_paged = |name: &str, html: &str, width: f32, height: f32| {
    run_pdf_fixture(name, |fonts| {
      PdfOptions::builder()
        .node(from_html(html, FromHtmlOptions::default()).expect("parse the document"))
        .page(PageOptions {
          width,
          height,
          margin: PageMargins::uniform(0.0),
        })
        .fonts(fonts)
        .build()
    })
  };
  let text = "Our new plan adds scheduled exports, row-level security and a redesigned mobile app.";

  let rotated = render_paged(
    "paged-rotated-text",
    r#"<div style="height: 200px">Q3 results</div><div style="height: 200px; break-before: page"><div style="transform: rotate(-15deg)">Draft</div></div>"#,
    400.0,
    200.0,
  );
  let clipped = render_paged(
    "paged-clipped-line",
    &format!(
      r#"<div style="width: 240px; height: 60px; overflow: hidden; line-height: 24px">{text}</div>"#
    ),
    300.0,
    100.0,
  );
  let at_page_edge = render_paged(
    "paged-clipped-line-at-page-edge",
    &format!(
      r#"<html><body style="margin: 0; height: 100px; overflow: hidden"><div style="width: 240px; padding-top: 88px; line-height: 24px">{text}</div></body></html>"#
    ),
    300.0,
    100.0,
  );
  let translated_off = render_paged(
    "paged-translated-text-past-the-end",
    r#"<div style="line-height: 24px; transform: translateY(88px)">Total due</div>"#,
    300.0,
    100.0,
  );
  let across = render_paged(
    "paged-translated-text-across-pages",
    r#"<div style="height: 200px"><div style="line-height: 24px; transform: translateY(88px)">Total due</div></div>"#,
    300.0,
    100.0,
  );
  let first_page = String::from_utf8_lossy(&text_streams(&across)[0]).into_owned();

  // The first page draws the line's top as outlines, and the second holds its text.
  assert!(
    first_page
      .lines()
      .any(|line| line.ends_with(" f") || line == "f"),
    "{first_page}"
  );

  for (pdf, expected) in [
    (&across, &[0, 1][..]),
    (&rotated, &[1, 1]),
    (&clipped, &[3]),
    (&at_page_edge, &[1]),
    (&translated_off, &[0, 1]),
  ] {
    let pages = text_shows_per_page(pdf);
    let shows = pages.iter().flatten().collect::<HashSet<_>>();

    assert_eq!(pages.iter().map(Vec::len).collect::<Vec<_>>(), expected);
    assert_eq!(
      shows.len(),
      expected.iter().sum::<usize>(),
      "a line's text is drawn twice"
    );
  }
}

/// Each page's content stream, the page clip its first line.
fn text_streams(pdf: &[u8]) -> Vec<Vec<u8>> {
  content_streams(pdf)
    .into_iter()
    .filter(|stream| {
      stream
        .split(|byte| *byte == b'\n')
        .next()
        .is_some_and(|line| line.starts_with(b"q ") && line.ends_with(b" re"))
    })
    .collect()
}

/// The text each page's content stream shows, a show operator line per text object.
fn text_shows_per_page(pdf: &[u8]) -> Vec<Vec<Vec<u8>>> {
  text_streams(pdf)
    .iter()
    .map(|stream| {
      stream
        .split(|byte| *byte == b'\n')
        .filter(|line| line.ends_with(b"TJ") || line.ends_with(b"Tj"))
        .map(<[u8]>::to_vec)
        .collect()
    })
    .collect()
}

/// A PNG whose header claims billions of pixels, as a fuzzer found, fails to load instead of
/// aborting the process when the writer sizes a buffer from that header.
#[test]
fn png_claiming_billions_of_pixels_renders_without_it() {
  let fonts = fonts();
  let html = r#"<img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAsoupuPTgCCAYAAADzTCL+AAAACElEQVR4nAMAAAAAAUgGidIAAAAASUVORK5CYII=">"#;
  let pdf = render(
    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse oversized png"))
      .viewport(Viewport::new((200, 200)))
      .fonts(&fonts)
      .build(),
    &Warnings::empty(),
  );

  assert!(pdf.is_ok(), "{:?}", pdf.err());
}

/// An SVG image drawn many times at one size is one form XObject from its second draw on, a size
/// of its own for each width and height, and an SVG drawn once draws in place.
#[cfg(all(feature = "svg", feature = "images"))]
#[test]
fn a_repeated_svg_image_draws_once_more() {
  let repeated = to_data_url(
    "image/svg+xml",
    br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><circle cx="12" cy="12" r="10" fill="#0044ff"/></svg>"##,
  );
  let once = to_data_url(
    "image/svg+xml",
    br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="20" height="20" fill="#ff4400"/></svg>"##,
  );
  let html = format!(
    r#"<img src="{repeated}"><img src="{repeated}"><img src="{repeated}">
    <img src="{repeated}" style="width: 48px; height: 24px"><img src="{repeated}" style="width: 48px; height: 24px">
    <img src="{repeated}" style="width: 24px; height: 48px"><img src="{repeated}" style="width: 24px; height: 48px">
    <img src="{once}">"#
  );
  let pdf = run_pdf_fixture("svg-image-repeated", |fonts| a4_options(&html, fonts));
  let text = String::from_utf8_lossy(&pdf);

  assert_eq!(text.matches("/Subtype/Form").count(), 3, "{text}");
  assert_eq!(
    content_lines(&pdf)
      .filter(|line| line.ends_with(b" Do"))
      .count(),
    4
  );
}

/// An SVG image whose drawing uses a soft mask draws in place at every repeat, as a form would
/// wrap it in a transparency group that changes how it blends under a blend mode.
#[cfg(all(feature = "svg", feature = "images"))]
#[test]
fn a_repeated_svg_image_with_a_soft_mask_draws_in_place() {
  let svg = to_data_url(
    "image/svg+xml",
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><linearGradient id="g"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue" stop-opacity="0"/></linearGradient><rect width="24" height="24" fill="url(#g)"/></svg>"#,
  );
  let html = format!(r#"<img src="{svg}"><img src="{svg}"><img src="{svg}">"#);
  let fonts = fonts();
  let pdf = render_pinned(a4_options(&html, &fonts));

  assert_eq!(
    content_lines(&pdf)
      .filter(|line| line.ends_with(b" Do"))
      .count(),
    0
  );
}

/// An `svg` element whose root `color` takes the host's draws in each host's color, however its
/// draws repeat, and the same SVG as an image draws black, isolated from its host.
#[cfg(all(feature = "svg", feature = "images"))]
#[test]
fn a_repeated_svg_image_keeps_each_host_color() {
  let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" color="currentColor"><rect width="24" height="24" fill="currentColor"/></svg>"#;
  let image = to_data_url("image/svg+xml", svg.as_bytes());
  let html = format!(
    r#"<div style="color: #ff0000">{svg}</div><div style="color: #0000ff">{svg}</div><div style="color: #ff0000">{svg}</div><img src="{image}" style="color: #ff0000">"#
  );
  let fonts = fonts();
  let pdf = render_pinned(a4_options(&html, &fonts));
  let fills = |color: &str| {
    content_lines(&pdf)
      .filter(|line| String::from_utf8_lossy(line).contains(color))
      .count()
  };

  assert_eq!(fills("1 0 0 rg"), 2);
  assert_eq!(fills("0 0 1 rg"), 1);
  assert_eq!(fills("0 0 0 rg"), 1);
}

/// Noto Sans Arabic (SIL OFL 1.1) with an added `kern` lookup between `space` and each letter.
fn arabic_space_kern_fonts() -> Fonts {
  let mut fonts = Fonts::default();
  let data = fs::read(
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../assets/fonts/noto-sans/noto-sans-arabic-space-kern.subset.ttf"),
  )
  .expect("read arabic font");

  fonts
    .register(FontResource::new(data))
    .expect("load arabic font");
  fonts
}

/// The `/ActualText` of every span in `pdf`, in order.
fn actual_texts(pdf: &[u8]) -> Vec<String> {
  inflated_text(pdf)
    .split("/ActualText")
    .skip(1)
    .filter_map(|span| span.split('>').next().map(str::to_string))
    .collect()
}

/// A right-to-left paragraph that wraps after a space the font kerns.
fn wrapped_arabic_paragraph<'a>(fonts: &'a Fonts, style: &str) -> PdfOptions<'a> {
  let html = format!(
    r#"<html dir="rtl"><body style="font-family:Noto Sans Arabic;font-size:15px;width:130px"><p style="{style}">يلعب الأطفال في الحديقة بعد الظهر</p></body></html>"#
  );

  PdfOptions::builder()
    .node(from_html(&html, FromHtmlOptions::default()).expect("parse the doc"))
    .viewport(Viewport::new((160, 120)))
    .fonts(fonts)
    .build()
}

#[test]
fn a_wrapped_kerned_arabic_paragraph_renders_with_its_own_text() {
  let fonts = arabic_space_kern_fonts();
  let pdf = run_pdf_fixture_with("wrapped-kerned-arabic", &fonts, |fonts| {
    wrapped_arabic_paragraph(fonts, "")
  });
  assert_eq!(inflated_text(&pdf).matches("/ReversedChars").count(), 2);
  let kerned = actual_texts(&pdf);
  let unkerned = actual_texts(&render_pinned(wrapped_arabic_paragraph(
    &fonts,
    "font-kerning:none",
  )));

  assert!(!kerned.is_empty(), "the Arabic text has no /ActualText");
  assert_eq!(
    kerned, unkerned,
    "kerning changed the text the glyphs map to"
  );
}

#[test]
fn a_justified_wrapped_kerned_arabic_paragraph_keeps_its_text() {
  let fonts = arabic_space_kern_fonts();
  let start = actual_texts(&render_pinned(wrapped_arabic_paragraph(
    &fonts,
    "text-align:start",
  )));

  assert!(!start.is_empty(), "the Arabic text has no /ActualText");

  for align in [
    "text-align:justify",
    "text-align:justify;text-align-last:justify",
  ] {
    let justified = actual_texts(&render_pinned(wrapped_arabic_paragraph(&fonts, align)));

    assert_eq!(
      justified, start,
      "{align} changed the text the glyphs map to"
    );
  }
}

/// A grapheme cluster the render maps to an image draws the image over its em box, an SVG as
/// vector ops, and its shadow and `background-clip: text` mask take the image's alpha.
#[test]
fn image_glyphs() {
  let cache = CacheOptions::builder().build();
  let smile = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><circle cx="18" cy="18" r="18" fill="#ffcc4d"/><circle cx="12" cy="14" r="3" fill="#664500"/><circle cx="24" cy="14" r="3" fill="#664500"/></svg>"##;
  let checker = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/images/checker.png"))
    .expect("read checker");
  let images = HashMap::from([(
    Arc::from("checker.png"),
    cache
      .decode_image(&checker, ImageCacheMode::Auto)
      .expect("decode checker"),
  )]);
  let grapheme_images = GraphemeImages::from_iter([("😀", smile), ("👍🏽", "checker.png")]);

  run_pdf_fixture("image-glyphs", |fonts| {
    let source = r##"<div style="width: 100%; height: 100%; padding: 12px; background-color: #ffffff; font-size: 32px; color: #2563eb">
      <div>Hi 😀 there 👍🏽!</div>
      <div style="text-shadow: 3px 3px 0 #ef4444">Shadow 😀👍🏽</div>
      <div style="text-shadow: 0 0 4px black">Blur 😀👍🏽</div>
      <div style="background-image: linear-gradient(90deg, #10b981, #a855f7); background-clip: text; color: transparent">Clip 😀👍🏽</div>
    </div>"##;

    PdfOptions::builder()
      .node(from_html(source, FromHtmlOptions::default()).expect("parse image glyph fixture"))
      .viewport(Viewport::new((420, 220)))
      .fonts(fonts)
      .images(images.clone())
      .grapheme_images(grapheme_images.clone())
      .build()
  });
}

/// Hostile paged backgrounds: a box breaking over forty pages, a zero-height box whose children
/// break, and backgrounds of a huge and a one-pixel tile, each render without panicking and in a
/// bounded document.
#[test]
fn hostile_paged_backgrounds_render_bounded() {
  let cases = [
    r#"<div style="height: 12000px; background: linear-gradient(red, blue)"></div>"#,
    r#"<div style="height: 0; background: linear-gradient(red, blue)"><div style="height: 900px"></div><div style="break-before: page; height: 900px"></div></div>"#,
    r#"<div style="height: 3000px; background: linear-gradient(red, blue); background-size: 100000000px 100000000px"></div>"#,
    r#"<div style="height: 3000px; background: radial-gradient(red, blue); background-size: 1px 1px"></div>"#,
    r#"<div style="height: 3000px; border-radius: 40px; overflow: hidden; background: linear-gradient(red, blue); background-attachment: local; background-position: 99999999px -99999999px"></div>"#,
  ];

  for source in cases {
    let pdf = render_pinned(
      PdfOptions::builder()
        .node(from_html(source, FromHtmlOptions::default()).expect("parses"))
        .page(PageOptions {
          width: 400.0,
          height: 300.0,
          margin: PageMargins::uniform(0.0),
        })
        .fonts(&fonts())
        .build(),
    );

    assert!(pdf.len() < 8 << 20, "{} bytes for {source}", pdf.len());
  }
}

/// PDF has no Porter-Duff operators, so `mask-composite` becomes a luminance soft mask.
#[test]
fn mask_composite() {
  let html = r##"<div style="display: flex; flex-wrap: wrap; gap: 10px; padding: 10px; width: 100%; height: 100%">
  <div style="width: 250px; height: 120px; box-sizing: border-box; border-radius: 24px; padding: 8px; background: linear-gradient(90deg, #e11d48, #2563eb); mask: linear-gradient(#fff 0 0) content-box exclude, linear-gradient(#fff 0 0)"></div>
  <div style="width: 120px; height: 80px; background: #111; mask-image: linear-gradient(rgba(0, 0, 0, 0.6), rgba(0, 0, 0, 0.6)), linear-gradient(#000, #000); mask-size: 70px 50px, 80px 80px; mask-position: 50px 15px, 0 0; mask-repeat: no-repeat; mask-composite: add"></div>
  <div style="width: 120px; height: 80px; background: #111; mask-image: linear-gradient(rgba(0, 0, 0, 0.6), rgba(0, 0, 0, 0.6)), linear-gradient(#000, #000); mask-size: 70px 50px, 80px 80px; mask-position: 50px 15px, 0 0; mask-repeat: no-repeat; mask-composite: subtract"></div>
  <div style="width: 120px; height: 80px; background: #111; mask-image: linear-gradient(rgba(0, 0, 0, 0.6), rgba(0, 0, 0, 0.6)), linear-gradient(#000, #000); mask-size: 70px 50px, 80px 80px; mask-position: 50px 15px, 0 0; mask-repeat: no-repeat; mask-composite: intersect"></div>
  <div style="width: 120px; height: 80px; background: #111; mask-image: linear-gradient(rgba(0, 0, 0, 0.6), rgba(0, 0, 0, 0.6)), linear-gradient(#000, #000); mask-size: 70px 50px, 80px 80px; mask-position: 50px 15px, 0 0; mask-repeat: no-repeat; mask-composite: exclude"></div>
  <div style="width: 120px; height: 80px; background: #111; mask-image: linear-gradient(rgba(0, 0, 0, 0.6), rgba(0, 0, 0, 0.6)), linear-gradient(#000, #000); mask-size: 70px 50px, 80px 80px; mask-position: 50px 15px, 0 0; mask-repeat: no-repeat; -webkit-mask-composite: destination-out"></div>
  <div style="width: 120px; height: 80px; background: #111; mask-image: linear-gradient(rgba(0, 0, 0, 0.6), rgba(0, 0, 0, 0.6)), linear-gradient(#000, #000); mask-size: 70px 50px, 80px 80px; mask-position: 50px 15px, 0 0; mask-repeat: no-repeat; -webkit-mask-composite: destination-in"></div>
</div>"##;
  let pdf = run_pdf_fixture("mask-composite", |fonts| {
    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse mask composite fixture"))
      .viewport(Viewport::new((540, 320)))
      .fonts(fonts)
      .build()
  });

  assert!(
    inflated_text(&pdf).contains("/Luminosity"),
    "the composite lost its luminance mask"
  );
}

/// Renders a tagged paragraph whose `::before` has `content`.
fn render_generated_content(content: &str) -> Vec<u8> {
  let css = format!("p::before {{ content: {content} }}");

  render_styled_paragraph(r#"<p data-n="7">Body</p>"#, &css, PageOptions::A4)
}

/// Renders `html` tagged and styled by `css`, with a `pixel` image that `*` also draws.
fn render_styled_paragraph(html: &str, css: &str, page: PageOptions) -> Vec<u8> {
  let buffer = ImageBuffer::from_rgba_bytes(vec![128; 4 * 4 * 4], 4, 4).expect("image buffer");

  render(
    PdfOptions::builder()
      .node(from_html(html, FromHtmlOptions::default()).expect("parse paragraph"))
      .stylesheet(Arc::new(
        StyleSheet::parse(css).expect("parse the stylesheet"),
      ))
      .images(HashMap::from([(
        "pixel".into(),
        ImageSource::Bitmap(Arc::new(buffer)),
      )]))
      .grapheme_images(GraphemeImages::from_iter([("*", "pixel")]))
      // The test fonts have no Hebrew, which only has to reorder.
      .uncovered_text(UncoveredText::Placeholder)
      .page(page)
      .tagged(Tagging::On)
      .fonts(&fonts())
      .build(),
    &Warnings::empty(),
  )
  .expect("render generated content")
}

/// How many text-show operators sit in an artifact.
fn artifact_text_shows(pdf: &[u8]) -> usize {
  content_lines(pdf)
    .fold((0, false), |(count, artifact), line| {
      let artifact = if find(&line, b"BMC").is_some() {
        true
      } else {
        artifact && !line.starts_with(b"EMC")
      };
      let shows = line.ends_with(b"TJ") || line.ends_with(b"Tj");

      (count + usize::from(artifact && shows), artifact)
    })
    .0
}

#[test]
fn generated_content_without_alternative_text_reads_as_drawn() {
  let pdf = render_generated_content(r#""+""#);

  assert!(!inflated_text(&pdf).contains("/ActualText"));
  assert_eq!(artifact_text_shows(&pdf), 0);
}

#[test]
fn generated_content_with_empty_alternative_text_is_an_artifact() {
  let pdf = render_generated_content(r#""+" / """#);

  assert!(!inflated_text(&pdf).contains("/ActualText"));
  assert_eq!(artifact_text_shows(&pdf), 1);
}

#[test]
fn generated_content_reads_as_its_alternative_text() {
  let pdf = render_generated_content(r#""+" / "Item " attr(data-n)"#);

  assert!(inflated_text(&pdf).contains("/ActualText(Item 7)"));
  assert_eq!(artifact_text_shows(&pdf), 0);
}

#[test]
fn a_generated_image_takes_its_alternative_text() {
  let named = inflated_text(&render_generated_content(r#"url(pixel) / "Logo""#));

  assert!(named.contains("/Figure"));
  assert!(named.contains("/Alt(Logo)"));
  assert!(!inflated_text(&render_generated_content(r#"url(pixel) / """#)).contains("/Figure"));
}

/// The alternative text belongs to the content, however its boxes draw: it is read once when
/// white space collapses before an image, across pages, between the runs of another, through an
/// image glyph and on a gradient.
#[test]
fn an_alternative_text_is_read_once_however_the_content_draws() {
  let reads = |pdf: &str, alternative: &str| pdf.matches(alternative).count();
  let after_space = inflated_text(&render_generated_content(r#"" " url(pixel) / "Logo""#));

  assert_eq!(reads(&after_space, "/Alt(Logo)"), 1);

  let missing = render_generated_content(r#"url(missing) url(pixel) / "Logo""#);
  let missing = inflated_text(&missing);

  assert_eq!(reads(&missing, "/Alt(Logo)"), 1);

  let (before_image, _) = missing.split_once(" Do").expect("draws the image");

  assert!(
    before_image.rfind("BDC") > before_image.rfind("BMC"),
    "the image is no artifact"
  );

  let paged = render_styled_paragraph(
    "<p>Body</p>",
    r#"p { orphans: 1; widows: 1 }
       p::before { content: "a\A b\A c\A d" / "Label"; white-space: pre }"#,
    PageOptions {
      height: 120.0,
      ..PageOptions::A4
    },
  );

  assert!(page_count(&paged) > 1);
  assert_eq!(reads(&inflated_text(&paged), "/ActualText(Label)"), 1);

  // Visual order puts the second content's Hebrew between the two runs of the first.
  let interleaved = inflated_text(&render_styled_paragraph(
    "<p></p>",
    "p::before { content: 'x \u{5d0}\u{5d1}' / 'First' }
     p::after { content: '\u{5d2}\u{5d3}' / 'Second' }",
    PageOptions::A4,
  ));

  assert_eq!(reads(&interleaved, "/ActualText(First)"), 1);
  assert_eq!(reads(&interleaved, "/ActualText(Second)"), 1);

  let glyph = render_generated_content(r#""*" / "Icon""#);

  assert_eq!(reads(&inflated_text(&glyph), "/ActualText(Icon)"), 1);
  assert_eq!(
    artifact_text_shows(&render_generated_content(r#""*" / """#)),
    1
  );

  // An inline pseudo-element draws no gradient, so both are blocks.
  let gradient = |alternative: &str| {
    let css = format!(
      "p::before {{ display: block; content: linear-gradient(red, blue) / \"{alternative}\" }}"
    );

    inflated_text(&render_styled_paragraph(
      "<p>Body</p>",
      &css,
      PageOptions::A4,
    ))
  };

  assert_eq!(reads(&gradient("Status"), "/Alt(Status)"), 1);
  assert!(!gradient("").contains("/Figure"));
}

/// More mask layers must not stack more soft masks. Bytes cannot tell, since equal streams are
/// written once.
#[test]
fn mask_composite_draws_each_layer_once() {
  for operator in ["intersect", "subtract"] {
    let soft_masks = |layers: usize| {
      let images = vec!["linear-gradient(#000, #0000)"; layers].join(", ");
      let html = format!(
        r#"<div style="width: 100px; height: 100px; background: #111; mask-image: {images}; mask-composite: {operator}"></div>"#
      );
      let pdf = render_pinned(
        PdfOptions::builder()
          .node(from_html(&html, FromHtmlOptions::default()).expect("parse masked box"))
          .viewport(Viewport::new((100, 100)))
          .fonts(&fonts())
          .build(),
      );

      inflated_text(&pdf).matches("/SMask").count()
    };

    assert_eq!(soft_masks(12), soft_masks(24), "{operator}");
  }
}

#[test]
fn float_in_a_block_in_an_inline() {
  let pdf = run_pdf_fixture("float-in-block-in-inline", |fonts| {
    PdfOptions::builder()
      .node(
        from_html(
          r#"<div style="height:90px">Start</div><figure>before <span><p>Tx <input value="v1" style="float:left"></p>after text</span></figure>"#,
          FromHtmlOptions::default(),
        )
        .unwrap(),
      )
      .page(PageOptions {
        width: 300.0,
        height: 260.0,
        margin: PageMargins::uniform(38.0),
      })
      .fonts(fonts)
      .build()
  });
  assert_eq!(text_show_operators(&pdf), 5);
}

#[test]
fn a_table_break_keeps_the_link_on_one_page() {
  let pdf = run_pdf_fixture("table-link-on-one-page", |fonts| {
    PdfOptions::builder()
      .node(
        from_html(
          r#"<div style="height:160px">Start</div>
             <table>
               <tr><td>word<br>word<br>word<br>word<br>word<br>word<br>word<br></td></tr>
               <p><a href="https://example.com">link</a></p>
               <tr><td style="break-before:avoid;height:70px">next</td></tr>
             </table>"#,
          FromHtmlOptions::default(),
        )
        .unwrap(),
      )
      .page(PageOptions {
        width: 300.0,
        height: 260.0,
        margin: PageMargins::uniform(38.0),
      })
      .fonts(fonts)
      .build()
  });
  assert_eq!(inflated_text(&pdf).matches("/Subtype/Link").count(), 1);
  assert_eq!(text_show_operators(&pdf), 10);
}

#[test]
fn inline_badge_and_ellipsis() {
  run_pdf_fixture("inline-badge-and-ellipsis", |fonts| {
    PdfOptions::builder()
      .node(
        from_html(
          r#"<div style="position:relative;width:140px">
               <button>Inbox<b style="position:absolute;top:0;right:0">3</b></button>
             </div>
             <div style="text-overflow:ellipsis;overflow:hidden;white-space:nowrap;width:80px;text-shadow:3px 3px lime">
               <span style="display:inline-block;width:40px;visibility:hidden">a</span><span style="display:inline-block;width:60px">b</span>
             </div>"#,
          FromHtmlOptions::default(),
        )
        .unwrap(),
      )
      .page(PageOptions {
        width: 200.0,
        height: 120.0,
        margin: PageMargins::uniform(16.0),
      })
      .fonts(fonts)
      .build()
  });
}

fn render_fragmented_html(name: &str, height: f32) -> Vec<u8> {
  let mut fonts = Fonts::default();
  for (family, path) in [
    ("Inter", "inter/inter-latin-opsz-wght-normal.woff2"),
    ("TC", "noto-sans/NotoSansTC-VariableFont_wght.woff2"),
    ("Arab", "sil/scheherazade-new-v17-arabic-regular.woff2"),
  ] {
    let data = fs::read(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../assets/fonts")
        .join(path),
    )
    .unwrap();
    fonts
      .register(FontResource::new(data).override_info(FontOverride {
        family_name: Some(family.into()),
        ..Default::default()
      }))
      .unwrap();
  }
  run_pdf_fixture_with(name, &fonts, |fonts| {
    PdfOptions::builder()
      .node(html_fixture(&format!("{name}.html")))
      .fonts(fonts)
      .tagged(Tagging::Off)
      .page(PageOptions {
        width: 200.0,
        height,
        margin: PageMargins::uniform(10.0),
      })
      .build()
  })
}

#[test]
fn last_page_keeps_the_repeated_footer() {
  let pdf = render_fragmented_html("repeated-footer-last-page", 90.0);
  assert!(
    text_shows_per_page(&pdf)
      .last()
      .unwrap()
      .iter()
      .any(|line| line.windows(8).any(|bytes| bytes == b"3 307 Tm"))
  );
}

#[test]
fn cloned_cell_clips_background_inside_its_border() {
  let pdf = render_fragmented_html("cloned-cell-clip", 100.0);
  assert!(inflated_text(&pdf).contains("10.5 64.5 9 -55.5 re 10.5 6 9 -28.5 re"));
}

#[test]
fn sliced_overflow_includes_the_next_fragment() {
  let pdf = render_fragmented_html("sliced-overflow", 70.0);
  assert!(inflated_text(&pdf).contains("14.25 38.25 121.5 -42 re"));
}
