#![deny(missing_docs)]
#![deny(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::unreachable,
  clippy::todo,
  clippy::unimplemented
)]
#![cfg_attr(
  test,
  allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
  )
)]
//! Writes vector PDFs from HTML or a takumi node tree, without a browser. Text stays selectable and
//! searchable because the file embeds a subset of each font it uses. Layout comes from
//! `takumi-core`, the same engine that renders takumi images.
//!
//! JavaScript projects use the [`takumi-pdf`](https://www.npmjs.com/package/takumi-pdf) npm
//! package, which wraps this crate.
//!
//! # Example
//!
//! This renders an HTML file to an A4 PDF. It needs `takumi-core` with the `html` feature next to
//! `takumi-pdf`. Takumi loads no system fonts, so register every font the document uses.
//!
//! ```rust,no_run
//! use std::{error::Error, fs, sync::Arc};
//!
//! use takumi_core::{
//!   Fonts, RenderOptions, diagnostics::Warnings,
//!   html::{FromHtmlOptions, parse_html},
//!   resources::font::FontResource,
//!   style::StyleSheet,
//! };
//! use takumi_pdf::{PageOptions, PdfOptions, render};
//!
//! fn main() -> Result<(), Box<dyn Error>> {
//!   let mut fonts = Fonts::default();
//!   fonts.register(FontResource::new(fs::read("Geist.woff2")?))?;
//!
//!   let warnings = Warnings::empty();
//!   let html = parse_html(&fs::read_to_string("invoice.html")?, FromHtmlOptions::default(), &warnings)?;
//!   let pdf = render(
//!     PdfOptions::builder()
//!       .document(
//!         RenderOptions::builder()
//!           .node(html.node)
//!           .stylesheet(Arc::new(StyleSheet::parse_owned_list_loosy(html.css)))
//!           .fonts(&fonts)
//!           .build(),
//!       )
//!       .page(PageOptions::A4)
//!       .build(),
//!   )?;
//!
//!   fs::write("invoice.pdf", pdf)?;
//!   Ok(())
//! }
//! ```
//!
//! [`parse_html`] returns the tree in `node` and the CSS of the document's `<style>` elements in
//! `css`, which the example passes as the stylesheet.
//!
//! [`PdfOptions::document`] takes the same options as an image render. Without
//! [`PdfOptions::page`], it is a single page the size of its viewport. [`measure`] lays out a tree without writing a PDF, for example to find
//! how tall a header band is. [`needs`] lists the images and fonts a tree needs fetched before it
//! renders.
//!
//! # Pages
//!
//! With [`PdfOptions::page`] set, content flows across pages as Chromium lays out a printed
//! document. Lines, boxes, flex and grid items, and table rows break between pages. Content that
//! cannot break, such as an image, moves to the next page, and continues over the following pages
//! when it is taller than one.
//!
//! Pagination honors `break-before: page`, `break-after: page`, `break-inside: avoid`, and the
//! `widows` and `orphans` minimums, which default to 2 as in Chromium. A table repeats its header
//! or footer group on every page it crosses when the group has `break-inside: avoid`, which
//! `<thead>` and `<tfoot>` have by default, and is at most a quarter of the page tall.
//!
//! [`PdfOptions::header`] and [`PdfOptions::footer`] repeat a band in the top and bottom page
//! margins, like Chromium's print headers. A band is a node tree, such as the `node` of another
//! `parse_html` call. Inside a band, takumi fills elements with the class `pageNumber` or
//! `totalPages` with the current page number or the page count.
//!
//! # Document features
//!
//! Besides the pages, [`PdfOptions`] sets what else the file carries:
//!
//! - Links become link annotations, and [`PdfOptions::outline`] builds an outline from `h1`–`h6`.
//! - [`PdfOptions::metadata`] writes the document metadata.
//! - [`PdfOptions::tagged`] writes a structure tree, which is on by default.
//! - [`PdfOptions::standard`] makes the file conform to PDF/A, and the render fails when the file
//!   does not validate.
//! - [`PdfOptions::attachments`] embeds files.
//! - [`PdfOptions::page_ranges`] keeps only some of the pages.
//!
//! # What draws
//!
//! These CSS features draw in the PDF:
//!
//! - Backgrounds: colors, gradients, and `url()` layers, with `background-size`,
//!   `background-position`, `background-repeat`, `background-origin`, `background-clip` (including
//!   `text`), and a blend mode per layer.
//! - Borders, `border-radius`, `outline`, and `box-shadow`.
//! - Text with decorations, `text-shadow`, and `-webkit-text-stroke`.
//! - Images, with `object-fit` and `object-position`.
//! - `clip-path`, `mask-image`, and the color `filter` functions.
//! - Opacity, blend modes, overflow clipping, and affine transforms.
//!
//! Two of these are approximate. Shadow blur is drawn as bands. An inline element fills its
//! `background-color` for each line separately, as `box-decoration-break: slice` does.
//! [`InlineBackgroundFragment`] lists where that differs from Chromium.
//!
//! A PDF has no operator for `filter: blur()` or `drop-shadow()`, so [`render`] draws the element
//! without them and logs a warning. `backdrop-filter` is ignored. A `url(data:image/svg+xml,...)`
//! filter fails with [`PdfError::UnsupportedFilter`].
//!
//! [`InlineBackgroundFragment`]: https://docs.rs/takumi-core/latest/takumi_core/layout/inline/struct.InlineBackgroundFragment.html
//! [`PdfError::UnsupportedFilter`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/enum.PdfError.html#variant.UnsupportedFilter
//! [`PdfOptions`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html
//! [`PdfOptions::attachments`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.attachments
//! [`PdfOptions::footer`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.footer
//! [`PdfOptions::header`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.header
//! [`PdfOptions::metadata`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.metadata
//! [`PdfOptions::outline`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.outline
//! [`PdfOptions::page`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.page
//! [`PdfOptions::page_ranges`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.page_ranges
//! [`PdfOptions::standard`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.standard
//! [`PdfOptions::tagged`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.tagged
//! [`PdfOptions::document`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/struct.PdfOptions.html#structfield.document
//! [`measure`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/fn.measure.html
//! [`needs`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/fn.needs.html
//! [`parse_html`]: https://docs.rs/takumi-core/latest/takumi_core/html/fn.parse_html.html
//! [`render`]: https://docs.rs/takumi-pdf/latest/takumi_pdf/fn.render.html
use std::{io::Write, mem::take};

use takumi_core::{geometry::Size, style::Affine};

mod background;
mod bands;
mod color_glyph;
mod counters;
mod date;
mod device;
mod document;
mod emitter;
mod filter;
mod glyph;
mod gradient;
#[cfg(feature = "images")]
mod image;
mod inline;
mod interactive;
mod interner;
#[cfg(test)]
mod memory_tests;
mod options;
mod page;
mod page_kinds;
mod pagination;
mod paint;
#[cfg(feature = "images")]
mod raster;
mod rects;
mod shadow;
#[cfg(test)]
mod streaming_tests;
mod svg;
mod tags;
#[cfg(test)]
mod test_support;
mod tree;
mod window;

#[allow(missing_docs, clippy::all, clippy::redundant_closure_for_method_calls)]
mod subsetter;
#[allow(missing_docs, clippy::all, clippy::redundant_closure_for_method_calls)]
// The writer's raster image half has no caller without the `images` feature.
#[cfg_attr(not(feature = "images"), allow(dead_code, unused_imports))]
mod writer;

use takumi_core::{
  RenderOptions,
  geometry::Point,
  layout::{needs::RenderNeeds, tree::Boxes},
  page_stream::{SETTLED_PAGES, Settle},
  style::{Color, Lang, page_rule::PageContext},
  viewport::{MediaTarget, Viewport},
};

/// Written as `/Producer` and `pdf:Producer` in every document takumi renders.
pub const PRODUCER: &str = concat!("takumi-pdf ", env!("CARGO_PKG_VERSION"));

pub use crate::options::{
  Attachment, AttachmentRelationship, Band, MeasuredSize, PageBand, PageMargin, PageMargins,
  PageOptions, PageOverride, PageRange, PageRules, PdfDate, PdfError, PdfMetadata, PdfOptions,
  PdfStandard, Tagging, UncoveredText, XmpProperty, XmpSchema,
};
#[cfg(feature = "page-scenes")]
pub use crate::page::{PageLayer, PageSceneSink, PageScenesError, render_page_scenes};
pub use crate::rects::PageRect;
#[cfg(feature = "page-scenes")]
pub use crate::tree::PrintPrep;
use crate::{
  counters::substitute_counter_characters,
  document::DocumentState,
  emitter::Emitter,
  glyph::Uncovered,
  interactive::{Interactive, PageSummary, add_link_annotations, xyz_destination},
  options::{PT_PER_PX, PageSelection},
  page::{PageBands, PageDrawing, PagePlan, PdfPageSink, band_viewport},
  paint::paint_page_background,
  tree::{PreparedTree, TreeInputs, fill_root},
  window::{ContentWindow, Window},
  writer::{
    Document, SerializeSettings,
    configure::Configuration,
    destination::XyzDestination,
    tagging::{TagId, TagSink, TagWriter},
  },
};

/// Lays out a node tree without rendering and returns its size.
///
/// With `page` set the tree lays out like a header/footer band in [`render`]: full page width,
/// unbounded height, `pageNumber` / `totalPages` class hooks filled with three-digit counters. The
/// returned height is the band height a page margin needs to accommodate. Without it the tree is
/// measured as-is in the document's viewport, counter hooks untouched.
///
/// The size is the tree's own, not the space it laid out against: a box with
/// `width: 100px` measures 100 wide on any page.
pub fn measure(
  mut document: RenderOptions<'_>,
  page: Option<PageOptions>,
) -> Result<MeasuredSize, PdfError> {
  let node = take(&mut document.node);
  let viewport = measured_viewport(&document, page);
  let inputs = TreeInputs {
    document,
    prep: tree::PrintPrep::default(),
  };
  let tree = match page {
    Some(_) => inputs.prepare_band(&node, 999, 999, viewport)?,
    None => inputs.prepare(node, viewport)?,
  };
  let Size { width, height } = tree.content_size();

  Ok(MeasuredSize { width, height })
}

/// What a node tree needs fetched before it renders, with page counter hooks filled, laid out as
/// [`measure`] does. See [`Boxes::needs`].
pub fn needs(mut document: RenderOptions<'_>, page: Option<PageOptions>) -> RenderNeeds {
  let mut node = take(&mut document.node);
  let viewport = measured_viewport(&document, page);

  substitute_counter_characters(&mut node);
  Boxes::from_initial_containing_block(
    &document.root_style(viewport).without_timed_culling(),
    fill_root(node, viewport),
  )
  .needs()
}

/// The viewport a tree is measured in: a band's on `page`, else the document's own.
fn measured_viewport(document: &RenderOptions<'_>, page: Option<PageOptions>) -> Viewport {
  match page {
    Some(page) => band_viewport(
      page
        .with_page_rules(&document.stylesheet, &PageContext::default())
        .first(),
    ),
    None => document.viewport.with_media_target(MediaTarget::Print),
  }
}

/// Renders a node tree to a PDF: single-page at the viewport size, or paged
/// when [`PdfOptions::page`] is set.
pub fn render(options: PdfOptions<'_>) -> Result<Vec<u8>, PdfError> {
  let mut bytes = Vec::new();
  render_to(options, &mut bytes)?;
  Ok(bytes)
}

/// [`render`] into a writer. Each page is written as soon as no later page paints on it, so discard
/// what was written when this fails. With the `rayon` feature, pages after the first also wait
/// until they are compressed, up to 1 MiB of them.
pub fn render_to(options: PdfOptions<'_>, writer: &mut dyn Write) -> Result<(), PdfError> {
  write_settling(
    options,
    false,
    SETTLED_PAGES,
    writer,
    tree::PrintPrep::default(),
  )?;
  Ok(())
}

/// The PDF and the number of pages written to it.
#[derive(Debug)]
#[non_exhaustive]
pub struct RenderedPdf {
  /// The same bytes as [`render`].
  pub bytes: Vec<u8>,
  /// Pages kept after applying [`PdfOptions::page_ranges`].
  pub page_count: usize,
  /// Each fragment of a named element, in output page order.
  pub rects: Vec<PageRect>,
}

/// Renders a PDF and reports its layout.
pub fn render_document(options: PdfOptions<'_>) -> Result<RenderedPdf, PdfError> {
  render_settling(options, true, SETTLED_PAGES)
}

/// Renders a PDF and reports its layout, reusing an optional prebuilt print box tree and settling
/// animations on the styled trees built for the document.
#[cfg(feature = "page-scenes")]
pub fn render_document_with(
  options: PdfOptions<'_>,
  prep: tree::PrintPrep,
) -> Result<RenderedPdf, PdfError> {
  let mut bytes = Vec::new();
  let (page_count, rects) = write_settling(options, true, SETTLED_PAGES, &mut bytes, prep)?;
  Ok(RenderedPdf {
    bytes,
    page_count,
    rects,
  })
}

/// [`render`] with `settle`, given the layout, saying how many of the first pages of a document
/// that streams are safe to draw.
fn render_settling(
  options: PdfOptions<'_>,
  collect_rects: bool,
  settle: Settle<'_>,
) -> Result<RenderedPdf, PdfError> {
  let mut bytes = Vec::new();
  let (page_count, rects) = write_settling(
    options,
    collect_rects,
    settle,
    &mut bytes,
    tree::PrintPrep::default(),
  )?;
  Ok(RenderedPdf {
    bytes,
    page_count,
    rects,
  })
}

/// Writes the document, and returns its page count and the rects of its named elements.
fn write_settling(
  mut options: PdfOptions<'_>,
  collect_rects: bool,
  settle: Settle<'_>,
  writer: &mut dyn Write,
  prep: tree::PrintPrep,
) -> Result<(usize, Vec<PageRect>), PdfError> {
  let attachments = take(&mut options.attachments);
  let mut pdf = open_document(&mut options, attachments, writer)?;
  let tagged = options.writes_structure();
  let lang = options.document.lang;
  let node = take(&mut options.document.node);
  let mut inputs = TreeInputs {
    document: options.document,
    prep,
  };
  let uncovered = Uncovered::new(
    options.uncovered_text,
    options
      .standard
      .forbids_placeholder()
      .or_else(|| options.tagged.forbids_placeholder()),
  );
  let mut state = DocumentState::new(tagged, collect_rects, lang, uncovered);
  let structural = options.tagged.names_structure_destinations();
  let rendered = match options.page {
    Some(page) => {
      let bands = PageBands {
        header: options.pages.header_band(options.header.as_ref()),
        footer: options.pages.footer_band(options.footer.as_ref()),
        page_ranges: options.page_ranges.as_deref(),
      };
      let plan = PageDrawing {
        sink: PdfPageSink {
          pdf: &mut pdf,
          state: &mut state,
        },
        inputs: &mut inputs,
        background: options.background_color,
      }
      .render(page, bands, node, structural, settle)?;

      Rendered::Paged(Box::new(plan))
    }
    None => {
      // A viewport render is one page, so the ranges only have page 1 to keep.
      PageSelection::resolve(options.page_ranges.as_deref(), 1)?;
      let viewport = measured_viewport(&inputs.document, None);
      let content = inputs.with_settled(
        node,
        |inputs, node| inputs.prepare(node, viewport),
        |content, trees| trees.push(&content.scene.boxes),
      )?;
      let page = SinglePage::compose(
        &mut pdf,
        content,
        &mut state,
        options.background_color,
        structural,
      )?;

      Rendered::Single(Box::new(page))
    }
  };

  if (options.outline || options.tagged.requires_outline())
    && !rendered.summary().headings.is_empty()
  {
    pdf.set_outline(
      rendered
        .summary()
        .outline(|heading| rendered.destination(heading.top, &heading.id)),
    );
  }
  let tags = state.tags.take();
  let lang = state.lang.take();
  let rects = state.finish()?;
  let page_count = pdf.page_count();
  let write_tags = tags.map(|mut collector| {
    let targets = rendered
      .summary()
      .destination_targets(|top, id| rendered.destination(top, id).is_some());
    // Keep only the box tree for tag emission; drop layout summary, page sizes, and scene now.
    let boxes = rendered.into_boxes();
    Box::new(move |sink: &mut TagSink<'_, '_>, struct_tree_root| {
      collector.emit_tree(
        boxes.root(),
        lang.as_ref().map(Lang::as_str),
        &targets,
        sink,
        struct_tree_root,
      )
    }) as TagWriter<'_>
  });
  pdf.finish(write_tags)?;
  Ok((page_count, rects))
}

/// A document with its validators, metadata and attachments set, before any
/// page is drawn.
fn open_document<'a>(
  options: &mut PdfOptions<'_>,
  attachments: Vec<Attachment>,
  writer: &'a mut dyn Write,
) -> Result<Document<'a>, PdfError> {
  let configuration =
    Configuration::new(options.standard.archival(), options.tagged.accessibility())
      .ok_or(PdfError::InvalidStandard)?;
  let mut document = Document::new(
    SerializeSettings {
      warnings: options.document.warnings.clone(),
      configuration,
      producer: options
        .producer
        .take()
        .unwrap_or_else(|| PRODUCER.to_string()),
    },
    writer,
  )?;

  let fallback_date = options.metadata.as_ref().and_then(|m| m.creation_date);
  if let Some(metadata) = options.metadata.take().or_else(|| {
    (options.writes_structure() && options.document.lang.is_some()).then(PdfMetadata::default)
  }) {
    document.set_metadata(metadata.validate()?, options.document.lang);
  }
  for mut attachment in attachments {
    attachment.modification_date = attachment.modification_date.or(fallback_date);
    document.embed_file(attachment)?;
  }
  Ok(document)
}

/// What the pages were drawn from, which the outline and structure tree read
/// after them.
enum Rendered {
  Paged(Box<PagePlan>),
  Single(Box<SinglePage>),
}

/// A viewport render: one page at the content's size.
struct SinglePage {
  content: PreparedTree,
  interactive: Interactive,
  structural: bool,
}

impl Rendered {
  fn into_boxes(self) -> Boxes {
    match self {
      Self::Paged(plan) => plan.boxes,
      Self::Single(page) => page.content.scene.boxes,
    }
  }

  fn summary(&self) -> &PageSummary {
    match self {
      Self::Paged(plan) => &plan.summary,
      Self::Single(page) => &page.interactive.summary,
    }
  }

  fn destination(&self, top: f32, id: &TagId) -> Option<XyzDestination> {
    match self {
      Self::Paged(plan) => plan.destination(top, id),
      Self::Single(page) => Some(page.destination(top, id)),
    }
  }
}

impl SinglePage {
  /// Draws the one page and collects its interactive targets.
  fn compose(
    pdf: &mut Document,
    content: PreparedTree,
    state: &mut DocumentState,
    background: Option<Color>,
    structural: bool,
  ) -> Result<Self, PdfError> {
    let page_size = Size::positive(
      content.scene.size.width * PT_PER_PX,
      content.scene.size.height * PT_PER_PX,
    )
    .ok_or(PdfError::InvalidPageSize)?;
    let mut page = pdf.start_page(page_size.into());
    let mut surface = page.surface();

    surface.push_transform(&Affine::scale(PT_PER_PX, PT_PER_PX));
    paint_page_background(background, content.scene.size, 0.0, &mut surface);

    state.record_rects(
      content.view(),
      1,
      &ContentWindow {
        clip: (
          0.0,
          0.0,
          content.scene.size.width,
          content.scene.size.height,
        ),
        translate: Point::ZERO,
        window: Window::default(),
        background_bleed: 0.0,
        artifact: false,
      },
    );
    Emitter::new(content.view(), state, true).emit(&mut surface)?;
    surface.pop();
    surface.finish();
    let rendered = Self {
      interactive: Interactive::collect(&content),
      content,
      structural,
    };

    add_link_annotations(
      &mut page,
      &rendered.interactive.links,
      (0.0, rendered.content.scene.size.height),
      Point::ZERO,
      state.tags.as_mut(),
      |id| {
        rendered
          .interactive
          .summary
          .anchors
          .get(id)
          .map(|anchor| rendered.destination(anchor.top, &anchor.id))
      },
    );
    page.finish()?;
    Ok(rendered)
  }

  fn destination(&self, top: f32, id: &TagId) -> XyzDestination {
    xyz_destination(
      0,
      Point::new(0.0, top.max(0.0) * PT_PER_PX),
      id,
      self.structural,
    )
  }
}

#[cfg(test)]
mod tests {
  use takumi_core::{geometry::Size, units::ONE_IN_PX};

  use super::*;
  use crate::options::BAND_EDGE_PADDING;

  const A4: Size<f32> = PageOptions::A4.size();

  #[test]
  fn page_selection_maps_kept_pages_to_output_order() {
    let ranges = [
      PageRange::single(1),
      PageRange {
        from: Some(3),
        to: None,
      },
    ];
    let selection = PageSelection::resolve(Some(&ranges), 5).unwrap();

    assert_eq!(
      (0..5)
        .map(|index| selection.emitted(index))
        .collect::<Vec<_>>(),
      vec![Some(0), None, Some(1), Some(2), Some(3)]
    );
    assert!(selection.keeps(0));
    assert!(!selection.keeps(1));
  }

  #[test]
  fn page_selection_without_ranges_keeps_every_page() {
    let selection = PageSelection::resolve(None, 3).unwrap();

    assert_eq!(selection.emitted(2), Some(2));
  }

  #[test]
  fn page_selection_rejects_invalid_and_out_of_bounds_ranges() {
    assert!(matches!(
      PageSelection::resolve(
        Some(&[PageRange {
          from: Some(4),
          to: Some(2)
        }]),
        5
      ),
      Err(PdfError::InvalidPageRange(_))
    ));
    assert!(matches!(
      PageSelection::resolve(Some(&[PageRange::single(0)]), 5),
      Err(PdfError::InvalidPageRange(_))
    ));
    assert!(matches!(
      PageSelection::resolve(
        Some(&[PageRange {
          from: Some(6),
          to: None
        }]),
        5
      ),
      Err(PdfError::PageRangesOutOfBounds(5))
    ));
  }

  #[test]
  fn presets_match_css_page_keywords() {
    // px at 96 dpi, from the millimetres and inches CSS Paged Media lists.
    for (page, width, height) in [
      (PageOptions::A3, 1122.52, 1587.40),
      (PageOptions::A4, 793.70, 1122.52),
      (PageOptions::A5, 559.37, 793.70),
      (PageOptions::B4, 944.88, 1334.17),
      (PageOptions::B5, 665.20, 944.88),
      (PageOptions::JIS_B4, 971.34, 1375.75),
      (PageOptions::JIS_B5, 687.87, 971.34),
      (PageOptions::LEDGER, 1056.0, 1632.0),
      (PageOptions::LEGAL, 816.0, 1344.0),
      (PageOptions::LETTER, 816.0, 1056.0),
    ] {
      assert!(
        (page.width - width).abs() < 0.1,
        "width of {width}x{height}"
      );
      assert!(
        (page.height - height).abs() < 0.1,
        "height of {width}x{height}"
      );
      assert!(page.width < page.height, "presets are portrait");
    }

    let a4 = PageOptions::A4;

    let landscape = PageOptions::A4.landscape();

    assert_eq!(landscape.width, a4.height);
    assert_eq!(landscape.height, a4.width);
    assert_eq!(
      PageOptions::A4
        .with_margin(0.0)
        .margin
        .resolve(A4, None, None)
        .top,
      0.0
    );
  }

  #[test]
  fn auto_margin_takes_the_band_it_holds() {
    let margins = PageOptions::A4.margin;

    assert_eq!(
      margins.resolve(A4, None, None).top,
      PageOptions::DEFAULT_MARGIN,
      "a side with no band sits at the default"
    );
    assert_eq!(
      margins.resolve(A4, Some(4.0), None).top,
      PageOptions::DEFAULT_MARGIN,
      "a band that fits inside the default does not shrink the page"
    );
    assert_eq!(
      margins.resolve(A4, Some(80.0), None).top,
      80.0 + BAND_EDGE_PADDING,
      "a taller band takes its height plus the inset it draws at"
    );
    assert_eq!(
      margins.resolve(A4, None, Some(80.0)).bottom,
      80.0 + BAND_EDGE_PADDING
    );
    assert_eq!(
      margins.resolve(A4, None, Some(80.0)).left,
      PageOptions::DEFAULT_MARGIN,
      "the sides hold no band"
    );
  }

  /// Chromium drops the default margin on an axis of at most an inch.
  #[test]
  fn a_page_under_an_inch_keeps_no_margin_on_that_axis() {
    for width in [ONE_IN_PX, ONE_IN_PX - 1.0] {
      let margins = PageMargins::AUTO.resolve(Size::new(width, 4.0 * ONE_IN_PX), None, None);

      assert_eq!(margins.left, 0.0, "width of {width}");
      assert_eq!(margins.right, 0.0, "width of {width}");
      assert_eq!(margins.top, PageOptions::DEFAULT_MARGIN);
      assert_eq!(margins.bottom, PageOptions::DEFAULT_MARGIN);
    }
    assert_eq!(
      PageMargins::AUTO
        .resolve(Size::new(ONE_IN_PX + 1.0, 4.0 * ONE_IN_PX), None, None)
        .left,
      PageOptions::DEFAULT_MARGIN,
      "an axis past the inch keeps its margin"
    );
  }
}
