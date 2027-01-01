//! The pages of a document: their geometry, and the walk that draws each.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use takumi_core::{
  context::BoxStyle,
  geometry::{Point, Rect, Size},
  layout::{
    node::Node,
    page_container::{PageContainer, PageContainers, PageFragment},
    page_sizes::{PageBox, PageSizer, PageSizes},
    tree::Boxes,
  },
  page_stream::Settle,
  scene::{SceneRef, SceneView},
  style::{
    Affine, Color, PageName, StyleSheet,
    page_rule::{PageContext, PageKind, PageStyles},
  },
  viewport::{MediaTarget, Viewport},
};

use crate::{
  bands::{Bands, RepeatablePage, RepeatedBoxes},
  document::DocumentState,
  emitter::Emitter,
  interactive::{AnchorTarget, PageSummary, add_link_annotations, collect_links, xyz_destination},
  options::{PT_PER_PX, PageBand, PageOptions, PageRange, PageSelection, PdfError},
  page_kinds::PerPage,
  pagination::{Counted, Counts, PageSlice, Paginated, Prepared, reads_layout, walk_pages},
  paint::paint_page_background,
  tree::{PreparedTree, TreeInputs},
  window::{ContentWindow, Window},
  writer::{Document, destination::XyzDestination, page::Sheet, surface::Surface, tagging::TagId},
};

/// One page's geometry: everything derived from [`PageOptions`] and the measured band heights.
#[derive(Clone)]
pub(crate) struct PageFrame {
  /// Page size in px.
  pub(crate) size: Size<f32>,
  /// Page size in pt, the unit pages are written in.
  pub(crate) page_size: Size<f32>,
  pub(crate) margin: Rect<f32>,
  pub(crate) content_width: f32,
  pub(crate) window_height: f32,
  /// Full page width, unbounded height: what a band lays out against.
  pub(crate) band_viewport: Viewport,
  /// The content box, which a repeated box positions against.
  pub(crate) page_area: Viewport,
  /// The page before its `@page` style applies: its size and the margins the options and the
  /// bands give it.
  pub(crate) base_box: PageBox,
}

impl PageFrame {
  /// Resolves the geometry, a band taller than its margin overlapping content as in Chromium.
  pub(crate) fn resolve(
    page: &PageOptions,
    (header_height, footer_height): (Option<f32>, Option<f32>),
  ) -> Result<Self, PdfError> {
    let page_size = Size::positive(page.width * PT_PER_PX, page.height * PT_PER_PX)
      .ok_or(PdfError::InvalidPageSize)?;
    let margin = page
      .margin
      .resolve(page.size(), header_height, footer_height);
    let content = page.content_size(margin);

    if !content.has_area() {
      return Err(PdfError::InvalidPageSize);
    }

    // Blink lays content out on the page area rounded up to whole px, and Chromium's printing
    // rounds it up too, so the clip takes the same area.
    // <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/page_border_box_layout_algorithm.cc>
    // Approximate: viewport units take this area too. Blink rounds the page to whole px and
    // floors its area for them, so `vh` here can be a pixel taller.
    // <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/layout_view.cc>
    let content = content.map(f32::ceil);

    Ok(Self {
      size: page.size(),
      page_size,
      margin,
      content_width: content.width,
      window_height: content.height,
      band_viewport: band_viewport(page),
      page_area: print_viewport(content.width, Some(content.height), content),
      base_box: PageBox {
        size: page.size(),
        margin,
        ..PageBox::default()
      },
    })
  }

  /// The frame with the box model `styles` give the page under `root`, as Blink's
  /// `ResolvePageBoxGeometry` resolves it: the content keeps clear of the page's borders and
  /// padding, and a `width` or `height` sizes the page or centers its area.
  fn with_page_style(self, root: &BoxStyle, styles: &PageStyles) -> Result<Self, PdfError> {
    let page_box = PageContainers::page_box(root, styles, self.base_box);

    if page_box == self.base_box {
      return Ok(self);
    }

    let area = page_box.area();
    let origin = page_box.area_origin();
    let size = page_box.size;
    let content = area.map(f32::ceil);

    Ok(Self {
      size,
      page_size: Size::positive(size.width * PT_PER_PX, size.height * PT_PER_PX)
        .ok_or(PdfError::InvalidPageSize)?,
      margin: Rect {
        top: origin.y,
        right: size.width - origin.x - area.width,
        bottom: size.height - origin.y - area.height,
        left: origin.x,
      },
      content_width: content.width,
      window_height: content.height,
      page_area: print_viewport(content.width, Some(content.height), content),
      ..self
    })
  }

  /// The page area, which the content lays out on.
  fn area(&self) -> Size<f32> {
    Size {
      width: self.content_width,
      height: self.window_height,
    }
  }

  /// The content column: content width, unbounded height. Viewport units
  /// take the page area, as in print media.
  pub(crate) fn column(&self) -> Viewport {
    print_viewport(
      self.content_width,
      None,
      Size {
        width: self.content_width,
        height: self.window_height,
      },
    )
  }
}

/// Each kind of page's geometry.
pub(crate) type PageFrames = PerPage<PageFrame>;

impl PageFrames {
  /// Resolves each page's geometry around the bands measured for it, as [`PageFrame::resolve`]
  /// does.
  fn resolve(
    pages: &PerPage<PageOptions>,
    bands: &PerPage<Rc<Bands>>,
    page_boxes: &PageBoxSource,
  ) -> Result<Self, PdfError> {
    pages
      .try_zip_map(bands, |page, bands| {
        PageFrame::resolve(page, bands.heights())
      })?
      .try_map_pages(|kind, name, frame| {
        let mut frame = frame.clone();
        let descriptors =
          page_boxes
            .stylesheet
            .page_descriptors(page_boxes.media, kind, name, &page_boxes.context);
        frame.base_box.marks = descriptors.marks.unwrap_or_default();
        frame.base_box.bleed = descriptors.bleed(&page_boxes.context.sizing(page_boxes.media));
        frame.with_page_style(&page_boxes.root, &page_boxes.styles(kind, name))
      })
  }

  /// Each page's area, which the content lays out on.
  pub(crate) fn page_sizer(&self) -> PageSizer {
    let areas = self.map(|f| {
      (
        f.area(),
        if f.margin.bottom == 0.0 {
          f.base_box.bleed
        } else {
          0.0
        },
      )
    });

    PageSizer::with_bleed(move |page, name| *areas.get(page, name))
  }

  /// Whether every page has the margins it has in `other`, so the content lays out the same.
  fn has_margins_of(&self, other: &Self) -> bool {
    self.map(|frame| frame.margin) == other.map(|frame| frame.margin)
  }
}

/// Full page width, unbounded height: what a band lays out against, with
/// viewport units taking the whole page.
pub(crate) fn band_viewport(page: &PageOptions) -> Viewport {
  print_viewport(page.width, None, page.size())
}

/// A print-media viewport `width` wide, `height` tall or unbounded, whose
/// viewport units resolve against `units`.
fn print_viewport(width: f32, height: Option<f32>, units: Size<f32>) -> Viewport {
  Viewport::new((width as u32, height.map(|height| height as u32)))
    .with_media_target(MediaTarget::Print)
    .with_unit_reference(units)
}

/// What a paged render takes from its options besides the content.
pub(crate) struct PageBands<'o> {
  pub(crate) header: Option<PageBand>,
  pub(crate) footer: Option<PageBand>,
  pub(crate) page_ranges: Option<&'o [PageRange]>,
}

/// The paginated document once its pages are drawn: what the outline, the structure tree and the
/// destinations read.
pub(crate) struct PagePlan {
  pub(crate) frames: PageFrames,
  pub(crate) selection: PageSelection,
  /// Whether destinations name tag-tree structure elements.
  pub(crate) structural: bool,
  pub(crate) boxes: Boxes,
  pub(crate) summary: PageSummary,
  pub(crate) sizes: PageSizes,
}

impl PagePlan {
  fn destinations(&self) -> Destinations<'_> {
    Destinations {
      frames: &self.frames,
      selection: &self.selection,
      sizes: &self.sizes,
      structural: self.structural,
    }
  }

  /// The destination a link or outline entry jumps to, as [`Destinations::destination`] says.
  pub(crate) fn destination(&self, top: f32, id: &TagId) -> Option<XyzDestination> {
    self.destinations().destination(top, id)
  }

  /// Where `href="#id"` lands, or `None` when nothing carries that id or its
  /// page is dropped.
  fn anchor_destination(&self, id: &str) -> Option<XyzDestination> {
    self.destinations().anchor(&self.summary.anchors, id)
  }
}

/// Where a position in the content lands in the output, once the pages are counted and the ones
/// kept are known.
struct Destinations<'p> {
  frames: &'p PageFrames,
  selection: &'p PageSelection,
  sizes: &'p PageSizes,
  structural: bool,
}

impl Destinations<'_> {
  /// The page `top` falls on, at its position inside that page. `None` when the page is dropped
  /// by [`crate::PdfOptions::page_ranges`].
  fn destination(&self, top: f32, id: &TagId) -> Option<XyzDestination> {
    let index = self.sizes.page_at(top);
    let emitted = self.selection.emitted(index)?;
    let margin = self.frames.get(index, self.sizes.name(index)).margin;
    let y = margin.top + (top - self.sizes.top(index)).max(0.0);

    Some(xyz_destination(
      emitted,
      Point::new(margin.left * PT_PER_PX, y * PT_PER_PX),
      id,
      self.structural,
    ))
  }

  fn anchor(&self, anchors: &HashMap<Box<str>, AnchorTarget>, id: &str) -> Option<XyzDestination> {
    let anchor = anchors.get(id)?;

    self.destination(anchor.top, &anchor.id)
  }
}

struct Solved {
  frames: PageFrames,
  /// The bands of each page, measured at its width.
  bands: PerPage<Rc<Bands>>,
  page_boxes: PageBoxSource,
}

/// What each page's boxes around its area are styled from.
struct PageBoxSource {
  /// The root element's context, which page boxes inherit from.
  root: BoxStyle,
  stylesheet: Arc<StyleSheet>,
  /// The page the `@media` of the rules is read at.
  media: Viewport,
  context: PageContext,
}

impl PageBoxSource {
  /// The declarations the `@page` rules give a `kind` page named `name`, made for each use: a style
  /// sheet may name thousands of pages that no box asks for.
  fn styles(&self, kind: PageKind, name: &PageName) -> PageStyles {
    self
      .stylesheet
      .page_styles(self.media, kind, name, &self.context)
  }

  /// [`Self::styles`] of page `page`, counted from 0.
  fn styles_of(&self, page: usize, name: &PageName) -> PageStyles {
    self.styles(PageKind::of(page, self.context.direction()), name)
  }
}

/// What the passes that solved the frame left of the content.
enum Content {
  /// No pass was needed, so its pages draw as they lay out.
  Stream(Prepared),
  /// The passes that settled the frame and the counters.
  Counted(Counted),
}

pub(crate) struct PageDrawing<'d, 'g, 'w> {
  pub(crate) pdf: &'d mut Document<'w>,
  pub(crate) inputs: &'d TreeInputs<'g>,
  pub(crate) state: &'d mut DocumentState,
  pub(crate) background: Option<Color>,
}

impl PageDrawing<'_, '_, '_> {
  /// Lays the content out on pages and draws each kept page once no later page paints on it.
  pub(crate) fn render(
    &mut self,
    page: PageOptions,
    bands: PageBands<'_>,
    node: Node,
    structural: bool,
    settle: Settle<'_>,
  ) -> Result<PagePlan, PdfError> {
    let selection = PageSelection::new(bands.page_ranges)?;
    let initial = self.inputs.context(page.viewport());
    let root = PageContext::from_root(&initial, &node);
    let pages = page.with_page_rules(&self.inputs.document.stylesheet, &root);
    let page_boxes = PageBoxSource {
      root: root.root_context(&initial),
      stylesheet: Arc::clone(&self.inputs.document.stylesheet),
      media: page.viewport(),
      context: root,
    };
    let (solved, content) = Self::solve(self.inputs, &pages, &bands, node, settle, page_boxes)?;

    match content {
      Content::Stream(content) => self.stream(solved, content, None, selection, structural, settle),
      Content::Counted(Counted::Pages { content, counts }) => self.stream(
        solved,
        *content,
        Some(counts),
        selection,
        structural,
        settle,
      ),
      Content::Counted(Counted::Laid(paginated)) => {
        let selection = selection.with_pages(paginated.content.sizes.len())?;

        self.compose(solved, paginated, selection, structural)
      }
    }
  }

  /// Lays the bands out, resolves the page frames around them, and, when the page count or
  /// the boxes' pages are needed first, lays the content out on pages.
  fn solve(
    inputs: &TreeInputs<'_>,
    pages: &PerPage<PageOptions>,
    templates: &PageBands<'_>,
    node: Node,
    settle: Settle<'_>,
    page_boxes: PageBoxSource,
  ) -> Result<(Solved, Content), PdfError> {
    // Bands lay out at full page width and draw inside the margin areas,
    // like Chromium's print header and footer templates.
    let measure_bands = |count: usize| {
      pages.try_map_shared(band_viewport, |page| {
        Bands::measure(inputs, templates, band_viewport(page), count)
      })
    };
    let mut bands = measure_bands(1)?;
    let mut frames = PageFrames::resolve(pages, &bands, &page_boxes)?;
    // A counter band and the page count depend on each other, so the band is measured again until
    // its height settles.
    let dynamic = bands.values().any(|bands| bands.dynamic());

    if !dynamic && !reads_layout(&node) && !inputs.document.stylesheet.page_margins_count_pages() {
      let content = Prepared::new(node, inputs, &frames)?;

      return Ok((
        Solved {
          frames,
          bands,
          page_boxes,
        },
        Content::Stream(content),
      ));
    }

    // Only a margin that follows a band can move the frame, which is when the content lays out
    // again from the source.
    let follows_bands = pages.values().any(|page| page.margin.follow_bands());
    let source = (dynamic && follows_bands).then(|| node.clone());
    let mut counted = Counted::settle(node, inputs, &frames, settle)?;

    if dynamic {
      const BAND_PASSES: usize = 3;

      for _ in 0..BAND_PASSES {
        let next_bands = measure_bands(counted.pages())?;
        let stable = next_bands.map(|bands| bands.heights()) == bands.map(|bands| bands.heights());

        bands = next_bands;
        if stable {
          break;
        }

        let next_frames = PageFrames::resolve(pages, &bands, &page_boxes)?;

        // The content lays out the same in frames whose margins did not move.
        if next_frames.has_margins_of(&frames) {
          break;
        }
        let Some(source) = &source else {
          break;
        };

        frames = next_frames;
        counted = Counted::settle(source.clone(), inputs, &frames, settle)?;
      }
    }

    Ok((
      Solved {
        frames,
        bands,
        page_boxes,
      },
      Content::Counted(counted),
    ))
  }

  /// Lays `content` out a page at a time and draws each page, in order, once `settle` says it is
  /// settled. `counts` is what the passes that counted the pages left, when any ran.
  fn stream(
    &mut self,
    solved: Solved,
    content: Prepared,
    counts: Option<Counts>,
    mut selection: PageSelection,
    structural: bool,
    settle: Settle<'_>,
  ) -> Result<PagePlan, PdfError> {
    let Solved {
      frames,
      bands,
      page_boxes,
    } = solved;
    let Prepared {
      boxes,
      repeated,
      reads_summary,
    } = content;
    let mut composer = PageComposer::new(self, &frames, &bands, &repeated, page_boxes);
    let mut summary = PageSummary::new(false);
    let counted_pages = counts.as_ref().map(|counts| counts.sizes.len());

    if let Some(pages) = counted_pages {
      selection = selection.with_pages(pages)?;
    }

    let markers = self.state.rects.is_some();
    let sizes = walk_pages(
      &boxes,
      frames.page_sizer(),
      settle,
      markers,
      |stream, index| {
        let kept = match counted_pages {
          Some(_) => selection.keeps(index),
          None => selection.push_page().is_some(),
        };

        let mut collect_from_window = false;
        if reads_summary {
          let pages = stream.pages_of(index);
          collect_from_window = kept && stream.pages_reaching(index) == pages;
          if !collect_from_window {
            summary.absorb(PageSummary::of_page(
              &boxes,
              stream.results(),
              stream.sizes(),
              &pages,
              false,
            )?);
          }
        }
        if kept {
          let slice = PageSlice::of(index, stream.sizes(), stream.is_finished());
          let scene = stream.window(index)?;
          if collect_from_window {
            summary.absorb(PageSummary::collect(scene.view(), false));
          }
          composer.compose(
            self.pdf,
            self.state,
            &slice,
            counted_pages.unwrap_or_default(),
            scene.view(),
            |id| {
              let counts = counts.as_ref()?;

              Destinations {
                frames: &frames,
                selection: &selection,
                sizes: &counts.sizes,
                structural,
              }
              .anchor(&counts.anchors, id)
            },
          )?;
        }
        Ok(())
      },
    )?;

    selection.finish()?;
    Ok(PagePlan {
      frames,
      selection,
      structural,
      boxes,
      summary: summary.finished(),
      sizes,
    })
  }

  fn compose(
    &mut self,
    solved: Solved,
    paginated: Box<Paginated>,
    selection: PageSelection,
    structural: bool,
  ) -> Result<PagePlan, PdfError> {
    let Solved {
      frames,
      bands,
      page_boxes,
    } = solved;
    let summary = paginated.summary()?;
    let Paginated {
      content,
      windows,
      repeated,
      ..
    } = *paginated;
    let (boxes, results, sizes) = content.into_parts();
    let plan = PagePlan {
      frames,
      selection,
      structural,
      boxes,
      summary,
      sizes,
    };
    let mut composer = PageComposer::new(self, &plan.frames, &bands, &repeated, page_boxes);

    for slice in PageSlice::all(&plan.sizes) {
      if !plan.selection.keeps(slice.index) {
        continue;
      }
      let scene = SceneRef::window(
        &plan.boxes,
        &results,
        &plan.sizes,
        &windows.pages_reaching(&plan.sizes, slice.index),
        true,
      )?;

      composer.compose(
        self.pdf,
        self.state,
        &slice,
        plan.sizes.len(),
        scene.view(),
        |id| plan.anchor_destination(id),
      )?;
    }
    Ok(plan)
  }
}

/// Draws the paginated content one page at a time.
struct PageComposer<'c, 'g> {
  frames: &'c PageFrames,
  bands: &'c PerPage<Rc<Bands>>,
  repeated: &'c RepeatedBoxes,
  inputs: &'c TreeInputs<'g>,
  /// Each page's context, which a repeated box lays out in against the page area.
  page_contexts: PerPage<Rc<BoxStyle>>,
  background: Option<Color>,
  page_boxes: PageBoxSource,
  /// The page containers, laid out in page order, and the page the next one is for.
  containers: (usize, PageContainers),
}

impl<'c, 'g> PageComposer<'c, 'g> {
  fn new(
    drawing: &PageDrawing<'c, 'g, '_>,
    frames: &'c PageFrames,
    bands: &'c PerPage<Rc<Bands>>,
    repeated: &'c RepeatedBoxes,
    page_boxes: PageBoxSource,
  ) -> Self {
    let page_contexts = frames.map_shared(
      |frame| frame.page_area,
      |frame| drawing.inputs.context(frame.page_area),
    );

    Self {
      frames,
      bands,
      repeated,
      inputs: drawing.inputs,
      page_contexts,
      background: drawing.background,
      containers: (0, PageContainers::new(page_boxes.root.clone())),
      page_boxes,
    }
  }

  /// Blink's `PageContainerLayoutAlgorithm` for the page: its background, border box, and
  /// page-margin boxes. A page the page ranges skipped counts as an unnamed page.
  fn page_container(
    &mut self,
    frame: &PageFrame,
    slice: &PageSlice,
    pages: usize,
  ) -> PageContainer {
    let (next, containers) = &mut self.containers;
    let unnamed = PageName::default();

    for skipped in *next..slice.index {
      containers.skip_next(
        &self.page_boxes.styles_of(skipped, &unnamed),
        self.frames.get(skipped, &unnamed).base_box,
      );
    }

    *next = slice.index + 1;
    containers.lay_out_next(
      &self.page_boxes.styles_of(slice.index, &slice.name),
      frame.base_box,
      Some(pages),
    )
  }

  /// Emits a box of the page container at its place on the page, as an artifact when the
  /// document is tagged.
  fn emit_page_fragment(
    fragment: PageFragment,
    background_bleed: f32,
    frame: &PageFrame,
    state: &mut DocumentState,
    surface: &mut Surface,
  ) -> Result<(), PdfError> {
    let size = fragment.size.map(|length| length.ceil() as u32);

    let viewport = Viewport::new((size.width, size.height)).with_media_target(MediaTarget::Print);
    let tree = PreparedTree::lay_out(fragment.boxes, viewport)?;

    ContentWindow {
      clip: if background_bleed > 0.0 {
        frame.bleed_clip()
      } else {
        (0.0, 0.0, frame.size.width, frame.size.height)
      },
      translate: Point {
        x: fragment.offset.x,
        y: fragment.offset.y,
      },
      window: Window {
        background_bleed,
        ..Window::default()
      },
      artifact: state.tags.is_some(),
    }
    .emit(Emitter::new(tree.view(), state, false), surface)
  }

  /// Draws one page of `pages`, the content it shows being `scene`. `anchor` says where
  /// `href="#id"` lands.
  fn compose(
    &mut self,
    pdf: &mut Document,
    state: &mut DocumentState,
    slice: &PageSlice,
    pages: usize,
    scene: SceneView<'_>,
    anchor: impl Fn(&str) -> Option<XyzDestination>,
  ) -> Result<(), PdfError> {
    let frame = self.frames.get(slice.index, &slice.name);
    let bands = self.bands.get(slice.index, &slice.name);
    let page_context = self.page_contexts.get(slice.index, &slice.name);
    // In draw order: the header band, the repeated boxes, the footer band.
    let resolved = bands
      .header
      .iter()
      .chain(self.repeated.get(slice.index, &slice.name).iter())
      .chain(&bands.footer)
      .map(|repeatable| {
        repeatable.for_page(self.inputs, page_context, frame, slice.index + 1, pages)
      })
      .collect::<Result<Vec<_>, _>>()?;
    let links = collect_links(scene);
    let page_number = pdf.page_count() + 1;
    let sheet = Sheet {
      marks: frame.base_box.marks,
      trim: frame.page_size,
      bleed: frame.base_box.bleed * PT_PER_PX,
    };
    let mut pdf_page = pdf.start_page(sheet);
    let mut surface = pdf_page.surface();

    surface.push_transform(&Affine::scale(PT_PER_PX, PT_PER_PX));
    paint_page_background(
      self.background,
      frame.size,
      frame.base_box.bleed,
      &mut surface,
    );

    let container = self.page_container(frame, slice, pages);

    if let Some(background) = container.background {
      Self::emit_page_fragment(background, frame.base_box.bleed, frame, state, &mut surface)?;
    }
    for fragment in container.below.into_iter().chain(container.border_box) {
      Self::emit_page_fragment(fragment, 0.0, frame, state, &mut surface)?;
    }
    for repeatable in resolved.iter().filter(|page| page.draws_before_content()) {
      repeatable.emit(frame, state, &mut surface)?;
    }
    let mut content = frame.content_window(slice);
    state.record_rects(scene, page_number, &content);
    content.window.page_top = Some(slice.start);
    if frame.base_box.bleed > 0.0 {
      content.window.area =
        Rect::from_xywh(0.0, slice.start, frame.content_width, frame.window_height);
      content.clip = frame.bleed_clip();
      let top = content.clip.1 - content.translate.y;
      content.window.y = Some((top, top + content.clip.3));
    }
    content.emit(Emitter::new(scene, state, true), &mut surface)?;
    for repeatable in resolved.iter().filter(|page| !page.draws_before_content()) {
      repeatable.emit(frame, state, &mut surface)?;
    }
    for fragment in container.above {
      Self::emit_page_fragment(fragment, 0.0, frame, state, &mut surface)?;
    }
    surface.pop();
    sheet.draw_marks(&mut surface, state.tags.is_some());
    surface.finish();
    add_link_annotations(
      &mut pdf_page,
      &links,
      (slice.start, slice.end),
      Point {
        x: frame.margin.left,
        y: frame.margin.top,
      },
      state.tags.as_mut(),
      &anchor,
    );
    // A repeated box's links go on every page against the page area, outside the structure.
    add_link_annotations(
      &mut pdf_page,
      resolved.iter().flat_map(RepeatablePage::links),
      (0.0, frame.window_height),
      Point {
        x: frame.margin.left,
        y: frame.margin.top,
      },
      None,
      &anchor,
    );
    pdf_page.finish()
  }
}

impl PageFrame {
  pub(crate) fn bleed_clip(&self) -> (f32, f32, f32, f32) {
    let b = self.base_box.bleed;
    (
      -b,
      -b,
      self.size.width + 2.0 * b,
      self.size.height + 2.0 * b,
    )
  }

  fn content_window(&self, slice: &PageSlice) -> ContentWindow {
    ContentWindow {
      clip: (
        self.margin.left,
        self.margin.top,
        self.content_width,
        self.window_height,
      ),
      translate: Point {
        x: self.margin.left,
        y: self.margin.top - slice.start,
      },
      window: Window {
        y: Some((slice.start, slice.end)),
        lines: Some(slice.lines()),
        ..Window::default()
      },
      artifact: false,
    }
  }
}
