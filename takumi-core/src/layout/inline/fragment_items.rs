//! An inline formatting context's content once shaped and broken into lines, after Blink's
//! `FragmentItems`: glyph runs, inline boxes and span fragments, with nothing left to shape or
//! break. A run's glyphs sit in one flat array, eight bytes each for plain text, like the glyph
//! data of Blink's `ShapeResult`.

mod builder;

pub(super) use builder::line_span_fragments;

use std::{
  cell::Ref,
  ops::{Deref, Range},
  rc::Rc,
  sync::Arc,
};

use skrifa::FontRef;

use super::{
  ImageGlyph,
  background::{BackgroundItem, InlineBackgroundFragment},
  decorations::DecorationPlacement,
  metrics::VisualInlineBox,
  outline::{InlineOutlineRect, OutlineOrder},
  runs::{
    MeasuredInlineBox, MeasuredInlineRun, PositionedGlyph, TextFace, slice_text_at_char_boundaries,
  },
  text_fit::LineScaleState,
};
#[cfg(feature = "fragmentation")]
use crate::painter::{LineItem, OwnContent};
#[cfg(feature = "paint-tree")]
use crate::sort_key::sort_by;
use crate::{
  context::RenderResources,
  font_style::SizedFontStyle,
  geometry::{ComputedLayout, Point, Size},
  layout::{list_marker::SymbolMarker, node::Node, tree::RenderNode},
  resources::{
    font::FontError,
    glyph::{GlyphTable, ResolvedGlyph},
  },
};

/// The laid-out content of an inline formatting context.
pub struct FragmentItems {
  /// The content box it laid out in.
  pub(crate) content_box: ContentBox,
  /// The text layout shaped, then the ellipses and hyphens it generated.
  pub(crate) text: String,
  /// Where the generated text starts in `text`.
  #[cfg(feature = "paint-tree")]
  pub(crate) generated_text_start: usize,
  /// Each line box's top and bottom, below the content box's top.
  line_boxes: Vec<(f32, f32)>,
  /// The first and last shown line's baselines, below the content box's top; `None` when it has
  /// no lines.
  baselines: Option<(f32, f32)>,
  /// What its ink covers.
  pub(crate) ink: Ink,
  /// How far its spans' decorations, shadows and strokes reach past the glyphs.
  pub(crate) span_ink_reach: f32,
  text_items: Vec<TextItem>,
  glyphs: GlyphStore,
  /// In-flow and out-of-flow inline boxes, sorted by id.
  inline_boxes: Vec<VisualInlineBox>,
  outline_rects: Vec<InlineOutlineRect>,
  /// Each block-in-inline, with where the outline phase paints its outline among the
  /// outline rects' elements.
  block_in_inline_outlines: Vec<(usize, OutlineOrder)>,
  backgrounds: Vec<BackgroundItem>,
  layers: Vec<InlineLayerRect>,
  #[cfg(feature = "fragmentation")]
  named_rects: Vec<NamedRect>,
}

#[cfg(feature = "fragmentation")]
struct NamedRect {
  layer: Option<usize>,
  id: Box<str>,
  origin: Point<f32>,
  size: Size<f32>,
  line: LineItem,
}

#[cfg(test)]
impl std::fmt::Debug for FragmentItems {
  fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    fmt
      .debug_struct("FragmentItems")
      .field("text", &self.text)
      .field("line_boxes", &self.line_boxes)
      .finish_non_exhaustive()
  }
}

/// A span painting as a layer of its own: the border boxes of its fragments on these lines,
/// united, in border-box space.
#[derive(Clone, Copy, Debug)]
pub(crate) struct InlineLayerRect {
  /// The span's decoration id.
  pub(crate) span: usize,
  pub(crate) origin: Point<f32>,
  pub(crate) size: Size<f32>,
}

/// What an inline formatting context's ink covers.
#[derive(Clone, Copy, Default)]
pub(crate) struct Ink {
  /// Its runs, glyph ink and inline boxes, in content-box space.
  pub(crate) content: Option<InkBox>,
  /// Its decoration lines, in border-box space.
  pub(crate) decorations: Option<InkBox>,
}

/// A local box ink falls in, grown one placed rectangle at a time.
#[derive(Clone, Copy)]
pub(crate) struct InkBox {
  min: Point<f32>,
  max: Point<f32>,
}

impl InkBox {
  /// `ink` grown to take the rectangle at `origin` of `size`.
  pub(crate) fn include(ink: &mut Option<Self>, origin: Point<f32>, size: Size<f32>) {
    let max = Point {
      x: origin.x + size.width,
      y: origin.y + size.height,
    };

    *ink = Some(ink.map_or(Self { min: origin, max }, |ink| Self {
      min: Point {
        x: ink.min.x.min(origin.x),
        y: ink.min.y.min(origin.y),
      },
      max: Point {
        x: ink.max.x.max(max.x),
        y: ink.max.y.max(max.y),
      },
    }));
  }

  /// Its top-left and size.
  pub(crate) fn rect(self) -> (Point<f32>, Size<f32>) {
    (
      self.min,
      Size {
        width: self.max.x - self.min.x,
        height: self.max.y - self.min.y,
      },
    )
  }
}

/// What fragment items read of the layout they lay out in: where its content box sits in its
/// border box, and the content box's size.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ContentBox {
  offset: Point<f32>,
  size: Size<f32>,
}

impl ContentBox {
  pub(crate) fn of(layout: ComputedLayout) -> Self {
    Self {
      offset: layout.content_box_offset(),
      size: layout.content_box_size(),
    }
  }

  pub(crate) fn width(&self) -> f32 {
    self.size.width
  }
}

/// A glyph run on its line: Blink's `FragmentItem` of type `kText`.
pub struct TextItem {
  /// An ellipsis belongs to the line's block and has no source text.
  pub(crate) has_text_owner: bool,
  pub(crate) owner: usize,
  pub(crate) symbol_marker: Option<SymbolMarker>,
  pub(crate) image_glyph: Option<Rc<ImageGlyph>>,
  /// Font instance that shaped these glyphs.
  pub face: Rc<TextFace>,
  /// Start of the run from the line origin.
  pub offset: f32,
  /// Baseline from the top of the content box.
  pub baseline: f32,
  /// Horizontal advance before text fitting.
  pub advance: f32,
  /// Source bytes in the block's text.
  pub text_range: Range<usize>,
  glyphs: RunGlyphs,
  pub(crate) line_scale: LineScaleState,
  pub(crate) decoration_placement: DecorationPlacement,
  pub(crate) line_box: (f32, f32),
}

impl Deref for TextItem {
  type Target = TextFace;
  fn deref(&self) -> &TextFace {
    &self.face
  }
}

/// A text item and its glyphs borrowed for one paint pass.
pub struct TextFragment<'a> {
  /// The box whose style paints this fragment.
  pub node: &'a RenderNode,
  /// The resolved text style of the box.
  pub style: SizedFontStyle<'a>,
  pub(crate) block: &'a RenderNode,
  item: &'a TextItem,
  pub(crate) items: &'a FragmentItems,
  resolved: Ref<'a, GlyphTable>,
  pub(crate) paint_offset: Point<f32>,
  #[cfg(feature = "paint-tree")]
  pub(crate) index: usize,
}

impl Deref for TextFragment<'_> {
  type Target = TextItem;
  fn deref(&self) -> &TextItem {
    self.item
  }
}

impl TextFragment<'_> {
  /// The text node, absent for an ellipsis.
  pub fn text_node(&self) -> Option<&RenderNode> {
    self.has_text_owner.then_some(self.node)
  }

  /// Positioned glyphs in visual order.
  pub fn glyphs(&self) -> impl ExactSizeIterator<Item = PositionedGlyph> {
    self.items.glyphs.glyphs(&self.item.glyphs)
  }

  /// Source bytes of each glyph in visual order.
  pub fn clusters(&self) -> impl ExactSizeIterator<Item = Range<usize>> {
    self.items.glyphs.clusters(&self.item.glyphs)
  }

  /// The glyph outline or bitmap resolved during layout.
  pub fn resolved_glyph(&self, id: u32) -> Option<&Arc<ResolvedGlyph>> {
    self.resolved.get(&id)?.as_ref()
  }
}

/// The glyphs of every run of a [`FragmentItems`], in two encodings.
#[derive(Default)]
struct GlyphStore {
  simple: Vec<SimpleGlyph>,
  full: Vec<FullGlyph>,
}

/// Where a run's glyphs sit in its [`GlyphStore`].
enum RunGlyphs {
  /// One glyph per cluster on one baseline, its clusters adjoining in logical order, the first
  /// starting at `cluster_start` and the last ending at `cluster_end`.
  Simple {
    glyphs: Range<u32>,
    y: f32,
    cluster_start: usize,
    cluster_end: usize,
  },
  /// Glyphs with other offsets or cluster order.
  Full { glyphs: Range<u32> },
}

impl RunGlyphs {
  fn indices(&self) -> Range<u32> {
    match self {
      Self::Simple { glyphs, .. } | Self::Full { glyphs } => glyphs.start..glyphs.end,
    }
  }
}

/// A glyph of a [`RunGlyphs::Simple`] run.
#[derive(Clone, Copy)]
struct SimpleGlyph {
  x: f32,
  id: u16,
  /// Where its cluster starts past the run's `cluster_start`, below [`SimpleGlyph::SKIPS_INK`].
  cluster: u16,
}

impl SimpleGlyph {
  /// The bit of `cluster` holding [`PositionedGlyph::skips_ink`].
  const SKIPS_INK: u16 = 1 << 15;

  /// `glyph`, its cluster starting `offset` past its run's, when it fits on the run's baseline `y`.
  fn of(glyph: &PositionedGlyph, offset: usize, y: f32) -> Option<Self> {
    let offset = u16::try_from(offset)
      .ok()
      .filter(|offset| offset & Self::SKIPS_INK == 0)?;
    let skips_ink = if glyph.skips_ink { Self::SKIPS_INK } else { 0 };

    (glyph.y.to_bits() == y.to_bits()).then_some(Self {
      x: glyph.x,
      id: u16::try_from(glyph.id).ok()?,
      cluster: offset | skips_ink,
    })
  }

  fn glyph(self, y: f32) -> PositionedGlyph {
    PositionedGlyph {
      id: u32::from(self.id),
      x: self.x,
      y,
      skips_ink: self.cluster & Self::SKIPS_INK != 0,
    }
  }

  fn cluster_offset(self) -> usize {
    usize::from(self.cluster & !Self::SKIPS_INK)
  }
}

/// A glyph of a [`RunGlyphs::Full`] run.
#[derive(Clone, Copy)]
struct FullGlyph {
  glyph: PositionedGlyph,
  cluster: (u32, u32),
}

impl GlyphStore {
  fn glyphs(&self, run: &RunGlyphs) -> impl ExactSizeIterator<Item = PositionedGlyph> {
    run.indices().map(move |i| match run {
      RunGlyphs::Simple { y, .. } => self.simple[i as usize].glyph(*y),
      RunGlyphs::Full { .. } => self.full[i as usize].glyph,
    })
  }

  fn clusters(&self, run: &RunGlyphs) -> impl ExactSizeIterator<Item = Range<usize>> {
    run.indices().map(move |i| match run {
      RunGlyphs::Simple {
        glyphs,
        cluster_start,
        cluster_end,
        ..
      } => {
        let start = cluster_start + self.simple[i as usize].cluster_offset();
        let end = if i + 1 == glyphs.end {
          *cluster_end
        } else {
          cluster_start + self.simple[i as usize + 1].cluster_offset()
        };
        start..end
      }
      RunGlyphs::Full { .. } => {
        let (start, end) = self.full[i as usize].cluster;
        start as usize..end as usize
      }
    })
  }
}

impl FragmentItems {
  /// The items placed in the content box of `layout`, the box they were laid out in once its
  /// block size is known.
  pub(crate) fn in_content_box_of(mut self, layout: ComputedLayout) -> Self {
    self.content_box = ContentBox::of(layout);
    self
  }

  /// Frees the room its lists grew past their items, since a node keeps them for the render.
  fn shrink_to_fit(&mut self) {
    self.text.shrink_to_fit();
    self.line_boxes.shrink_to_fit();
    self.text_items.shrink_to_fit();
    self.glyphs.simple.shrink_to_fit();
    self.glyphs.full.shrink_to_fit();
    self.inline_boxes.shrink_to_fit();
    self.outline_rects.shrink_to_fit();
    self.block_in_inline_outlines.shrink_to_fit();
    self.backgrounds.shrink_to_fit();
    self.layers.shrink_to_fit();
  }

  /// Adds `run` as a text item, passing `ink` each glyph that draws with what it resolves to.
  fn push_run(
    &mut self,
    resources: &RenderResources,
    run: TextItem,
    mut ink: impl FnMut(&PositionedGlyph, &ResolvedGlyph),
  ) {
    let glyphs = self.glyphs.glyphs(&run.glyphs);
    let mut table = run.glyph_table.borrow_mut();

    if self
      .glyphs
      .glyphs(&run.glyphs)
      .any(|glyph| !table.contains_key(&glyph.id))
      && let Ok(font) = FontRef::from_index(run.font_data(), run.font_index)
    {
      resources.cache().glyphs().resolve_into(
        &mut table,
        run.run_face(),
        font,
        self.glyphs.glyphs(&run.glyphs).map(|glyph| glyph.id),
      );
    }
    for glyph in glyphs {
      if let Some(Some(resolved)) = table.get(&glyph.id) {
        ink(&glyph, resolved);
      }
    }
    drop(table);

    self.text_items.push(run);
  }

  /// The characters shaped to `.notdef`, which no available font can draw.
  pub fn uncovered_characters(&self) -> impl Iterator<Item = char> + '_ {
    self.text_items.iter().flat_map(|item| {
      self
        .glyphs
        .glyphs(&item.glyphs)
        .zip(self.glyphs.clusters(&item.glyphs))
        .filter(|(glyph, _)| glyph.id == 0)
        .flat_map(|(_, cluster)| self.text.get(cluster).unwrap_or_default().chars())
    })
  }

  /// The text layout shaped.
  pub fn text(&self) -> &str {
    &self.text
  }

  /// Each line box's top and bottom, below the content box's top.
  pub fn line_boxes(&self) -> &[(f32, f32)] {
    &self.line_boxes
  }

  /// The in-flow and out-of-flow inline boxes, sorted by id.
  pub fn inline_boxes(&self) -> &[VisualInlineBox] {
    &self.inline_boxes
  }

  #[cfg(feature = "paint-tree")]
  /// The baseline of each line its runs sit on, top first, below the content box's top.
  pub(crate) fn run_baselines(&self) -> Vec<f32> {
    let mut baselines: Vec<f32> = self.text_items.iter().map(|item| item.baseline).collect();

    sort_by(&mut baselines, f32::total_cmp);
    baselines.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    baselines
  }

  /// The outline rects of the outlined elements on these lines whose outlines the layer of the
  /// span `layer` paints, or the block for `None`, grouped by element in the order Blink paints
  /// them.
  pub(crate) fn outline_rects_in(&self, layer: Option<usize>) -> &[InlineOutlineRect] {
    let start = self
      .outline_rects
      .partition_point(|rect| rect.layer < layer);
    let end = self
      .outline_rects
      .partition_point(|rect| rect.layer <= layer);

    &self.outline_rects[start..end]
  }

  /// Each block-in-inline on these lines, with where Blink's outline phase paints its outline
  /// among those of the outlined elements.
  pub(crate) fn block_in_inline_outlines(&self) -> &[(usize, OutlineOrder)] {
    &self.block_in_inline_outlines
  }

  /// The spans on these lines painting as layers of their own, in the order they open.
  pub(crate) fn inline_layers(&self) -> &[InlineLayerRect] {
    &self.layers
  }

  /// Named fragments and their lines in the coordinates of the box that paints them.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn named_rects(
    &self,
    content: &OwnContent<'_>,
  ) -> impl Iterator<Item = (&str, Point<f32>, Size<f32>, LineItem)> {
    let (layer, offset) = content.layer_placement();
    let start = self.named_rects.partition_point(|rect| rect.layer < layer);
    self.named_rects[start..]
      .iter()
      .take_while(move |rect| rect.layer == layer)
      .map(move |rect| {
        (
          rect.id.as_ref(),
          rect.origin + offset,
          rect.size,
          rect.line.below(offset.y),
        )
      })
  }

  /// Each run's text, link, and box, and each inline box's border box, all in the content box of
  /// `node`, whose inline content these are.
  pub fn measure_runs(
    &self,
    node: &RenderNode,
  ) -> (Vec<MeasuredInlineRun<'_>>, Vec<MeasuredInlineBox>) {
    let mut runs = Vec::with_capacity(self.text_items.len());

    for item in &self.text_items {
      let face = &item.face;
      let text = slice_text_at_char_boundaries(&self.text, item.text_range.clone());

      if text.is_empty() {
        continue;
      }

      let line_scale = item.line_scale;
      let scale = line_scale.scale;
      let origin = line_scale.layout_origin - self.content_box.offset;
      let top = item.baseline - face.metrics.ascent;
      let link = if item.has_text_owner {
        node
          .box_path(item.owner)
          .filter_map(|ancestor| ancestor.node.as_ref().and_then(Node::href))
          .last()
          .map(Arc::from)
      } else {
        None
      };

      runs.push(MeasuredInlineRun {
        text,
        x: origin.x + (item.offset - origin.x) * scale,
        y: origin.y + (top - origin.y) * scale,
        width: item.advance * scale,
        height: (face.metrics.ascent + face.metrics.descent) * scale,
        link,
      });
    }

    // An atomic inline container measures as a box of the layout tree.
    let inline_boxes = self
      .inline_boxes
      .iter()
      .filter(|inline_box| {
        !node
          .box_at(inline_box.id)
          .is_some_and(RenderNode::is_inline_content_box)
      })
      .map(|inline_box| MeasuredInlineBox {
        x: inline_box.x,
        y: inline_box.y,
        width: inline_box.width,
        height: inline_box.height,
      })
      .collect();

    (runs, inline_boxes)
  }

  pub(crate) fn validate_fonts(&self) -> Result<(), FontError> {
    for item in &self.text_items {
      FontRef::from_index(item.font_data(), item.font_index)
        .map_err(|_| FontError::InvalidFontIndex)?;
    }
    Ok(())
  }

  pub(crate) fn runs<'a>(
    &'a self,
    block: &'a RenderNode,
    paint_offset: Point<f32>,
  ) -> impl Iterator<Item = TextFragment<'a>> {
    self
      .text_items
      .iter()
      .enumerate()
      .filter_map(move |(index, item)| {
        #[cfg(not(feature = "paint-tree"))]
        let _ = index;
        let node = block.box_at(item.owner)?;
        Some(TextFragment {
          node,
          block,
          style: SizedFontStyle::from_style(&node.context.style, &node.context),
          item,
          items: self,
          resolved: item.glyph_table.borrow(),
          paint_offset,
          #[cfg(feature = "paint-tree")]
          index,
        })
      })
  }

  pub(crate) fn backgrounds<'c>(&self, block: &'c RenderNode) -> Vec<InlineBackgroundFragment<'c>> {
    self
      .backgrounds
      .iter()
      .filter_map(|item| Some(item.resolve(block.box_at(item.span)?)))
      .collect()
  }
}

#[cfg(test)]
mod tests {
  use std::{collections::BTreeMap, rc::Rc};

  use crate::{
    geometry::{AvailableSpace, NodeId, Point, Size},
    layout::{
      inline::testing::{render_tree, span},
      node::Node,
      tree::LayoutResults,
    },
  };

  #[test]
  fn engine_regression_absolute_descendant_has_one_parent() {
    let badge = span("3").with_class_name("badge");
    let button = Node::container([span("Inbox"), badge]).with_class_name("button");
    let block = render_tree(
      [button],
      ".container {position:relative} .button {display:inline-block} .badge {position:absolute;top:0;right:0}",
    );
    let results = LayoutResults::compute_document(&block, Size::all(AvailableSpace::MaxContent));
    let children = results.box_children(NodeId::ROOT).unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(results.box_children(children[0].node_id).unwrap().len(), 1);
  }

  #[test]
  fn engine_regression_ellipsis_uses_line_style() {
    let block = render_tree(
      [
        Node::container([span("a")]).with_class_name("first"),
        Node::container([span("b")]).with_class_name("second"),
      ],
      ".container {width:80px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis;text-shadow:3px 3px lime}
       .first {display:inline-block;width:40px;visibility:hidden;text-shadow:none}
       .second {display:inline-block;width:60px}",
    );
    let results = LayoutResults::compute_document(&block, Size::all(AvailableSpace::MaxContent));
    let items = results.view().fragment_items(NodeId::ROOT, 0).unwrap();
    let run = items.runs(&block, Point::ZERO).next().unwrap();
    assert_eq!(run.node.order, block.order);
  }

  #[test]
  fn a_shared_face_preserves_colors_and_links() {
    let link = Node::container([span("inside")])
      .with_class_name("span")
      .with_attributes(BTreeMap::from([(
        "href".into(),
        "https://example.com".into(),
      )]));
    let block = render_tree(
      [link, span("outside").with_class_name("other")],
      ".span {color: red} .other { display: inline; color: blue }",
    );
    let results = LayoutResults::compute_document(&block, Size::all(AvailableSpace::MaxContent));
    let items = results.view().fragment_items(NodeId::ROOT, 0).unwrap();
    let runs: Vec<_> = items.runs(&block, Point::ZERO).collect();
    assert_eq!(runs.len(), 2);
    assert!(Rc::ptr_eq(&runs[0].face, &runs[1].face));
    assert_ne!(runs[0].style.color, runs[1].style.color);
    let (measured, _) = items.measure_runs(&block);
    assert_eq!(measured[0].link.as_deref(), Some("https://example.com"));
    assert_eq!(measured[1].link, None);
  }

  #[test]
  fn items_with_different_owners_share_the_same_face() {
    let mut spans: Vec<_> = (0..40).map(|_| span("a ")).collect();

    spans.push(span("aa bb cc dd ee ff"));

    let block = render_tree(spans, ".container { width: 60px }");
    let results = LayoutResults::compute_document(
      &block,
      Size {
        width: AvailableSpace::Definite(60.0),
        height: AvailableSpace::MaxContent,
      },
    );
    let items = results
      .view()
      .fragment_items(NodeId::ROOT, 0)
      .expect("the root's lines");

    let mut faces = Vec::new();

    for item in &items.text_items {
      if !faces.iter().any(|&face| Rc::ptr_eq(face, &item.face)) {
        assert!(!faces.iter().any(|face: &&Rc<_>| face.same_face(&item.face)));
        faces.push(&item.face);
      }
    }
    assert_eq!(faces.len(), 1);
    assert!(items.text_items.len() > 41);
  }
}
