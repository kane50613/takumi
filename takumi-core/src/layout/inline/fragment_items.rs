//! An inline formatting context's content once shaped and broken into lines, after Blink's
//! `FragmentItems`: glyph runs, inline boxes and span fragments, with nothing left to shape or
//! break. A run reads its glyphs from the shaping result its line took them from.

mod builder;

pub(crate) use builder::InlineContent;

#[cfg(feature = "paint-tree")]
use std::cell::OnceCell;
use std::{
  cell::Ref,
  ops::{Deref, Range},
  rc::Rc,
  sync::Arc,
};

use rustc_hash::FxHashMap;
use skrifa::FontRef;
use smallvec::SmallVec;

use super::{
  ImageGlyph,
  background::{InlineBackgroundFragment, SpanFragment, resolve_span_fragments},
  decorations::DecorationPlacement,
  outline::{InlineOutlineRect, OutlineOrder},
  runs::{MeasuredInlineRun, PositionedGlyph, TextFace},
  text_fit::LineScaleState,
};
#[cfg(feature = "fragmentation")]
use crate::painter::{LineItem, OwnContent};
#[cfg(feature = "paint-tree")]
use crate::sort_key::sort_by;
use crate::{
  context::RenderResources,
  font_style::SizedFontStyle,
  fonts::{
    shaping::shape_result::{FontSpan, ShapeResult},
    simple_font_data::SimpleFontData,
  },
  geometry::{ComputedLayout, Point, Size},
  layout::{
    list_marker::SymbolMarker,
    tree::{BoxId, BoxRef},
  },
  resources::glyph::{GlyphTable, ResolvedGlyph},
};

/// The laid-out content of an inline formatting context.
pub struct FragmentItems {
  /// The content box it laid out in.
  pub(crate) content_box: ContentBox,
  text: Rc<str>,
  /// Each line box's top and bottom, below the content box's top.
  line_boxes: SmallVec<[(f32, f32); 1]>,
  /// What its ink covers.
  pub(crate) ink: Ink,
  /// How far its spans' decorations, shadows and strokes reach past the glyphs.
  pub(crate) span_ink_reach: f32,
  text_items: SmallVec<[TextItem; 1]>,
  /// The indices of `text_items`, grouped by the span whose layer paints each, the block's own
  /// first, and in item order within a group.
  layered_runs: SmallVec<[usize; 1]>,
  /// The baseline of each line its runs sit on, filled when first read.
  #[cfg(feature = "paint-tree")]
  run_baselines: OnceCell<Vec<f32>>,
  outline_rects: Vec<InlineOutlineRect>,
  /// Each block-in-inline, with where the outline phase paints its outline among the
  /// outline rects' elements.
  block_in_inline_outlines: Vec<(BoxId, OutlineOrder)>,
  /// The line fragments of the spans that paint, grouped by the span whose layer paints them,
  /// the block's own first, then by span in line order.
  spans: Vec<SpanFragment>,
  layers: Vec<InlineLayerRect>,
  #[cfg(feature = "fragmentation")]
  named_rects: Vec<NamedRect>,
}

#[cfg(feature = "fragmentation")]
struct NamedRect {
  layer: Option<BoxId>,
  id: Box<str>,
  origin: Point<f32>,
  size: Size<f32>,
  line: LineItem,
}

fn uncovered_chars_of<'a>(
  items: &'a FragmentItems,
  item: &'a TextItem,
) -> impl Iterator<Item = char> + 'a {
  let text = item.text_in(items);

  item
    .glyphs()
    .zip(item.clusters())
    .filter(|(glyph, _)| glyph.id == 0)
    .flat_map(move |(_, cluster)| text.get(cluster).unwrap_or_default().chars())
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
  pub(crate) span: BoxId,
  pub(crate) origin: Point<f32>,
  pub(crate) size: Size<f32>,
}

/// What an inline formatting context's ink covers.
#[derive(Clone, Copy, Default)]
pub(crate) struct Ink {
  /// Its runs, glyph ink, span backgrounds and outlines, in content-box space.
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
  pub(crate) owner: BoxId,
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
  text_end: usize,
  generated: Option<Rc<str>>,
  /// The shaping result it reads its glyphs from, and which of them are its.
  shape_result: Rc<ShapeResult>,
  span: FontSpan,
  /// Where the shaping result starts on the line.
  shape_origin: f32,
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

impl TextItem {
  /// Positioned glyphs in visual order.
  pub fn glyphs(&self) -> impl ExactSizeIterator<Item = PositionedGlyph> {
    let (x, y) = (self.shape_origin, self.baseline);

    self
      .shape_result
      .span_glyphs(&self.span)
      .map(move |glyph| PositionedGlyph {
        id: u32::from(glyph.glyph),
        x: x + (glyph.advance + glyph.offset.x),
        y: y + glyph.offset.y,
      })
  }

  fn text_in<'a>(&'a self, items: &'a FragmentItems) -> &'a str {
    &self.generated.as_deref().unwrap_or(&items.text)[self.span.character as usize..self.text_end]
  }

  /// Byte range of each glyph in the run text, in visual order.
  pub fn clusters(&self) -> impl ExactSizeIterator<Item = Range<usize>> {
    let base = self.span.character as usize;
    let end = self.text_end - base;
    let is_rtl = self.shape_result.is_rtl();
    let starts = self
      .shape_result
      .span_glyphs(&self.span)
      .map(move |glyph| (glyph.character as usize).saturating_sub(base).min(end));
    let mut after = starts.clone();
    let mut cluster = end..end;

    // A cluster ends where the next one in the text starts, and all its glyphs share its bytes.
    starts.map(move |start| {
      after.next();
      if start != cluster.start {
        let next_end = if is_rtl {
          cluster.start
        } else {
          after.clone().find(|next| *next != start).unwrap_or(end)
        };

        cluster = start..next_end;
      }

      cluster.clone()
    })
  }

  /// The font that shaped its glyphs.
  pub(super) fn shaped_font(&self) -> Option<&SimpleFontData> {
    self.shape_result.span_font(&self.span)
  }
}

/// A text item and its glyphs borrowed for one paint pass.
pub struct TextFragment<'a> {
  /// The box whose style paints this fragment.
  pub node: BoxRef<'a>,
  /// The resolved text style of the box.
  pub style: SizedFontStyle<'a>,
  pub(crate) block: BoxRef<'a>,
  item: &'a TextItem,
  items: &'a FragmentItems,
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

impl<'a> TextFragment<'a> {
  /// The text node, absent for an ellipsis.
  pub fn text_node(&self) -> Option<BoxRef<'a>> {
    self.has_text_owner.then_some(self.node)
  }

  /// The text this run draws.
  pub fn text(&self) -> &'a str {
    self.item.text_in(self.items)
  }

  /// Whether layout generated this run's text, such as an ellipsis or a soft hyphen.
  #[cfg(feature = "paint-tree")]
  pub(crate) fn is_generated(&self) -> bool {
    self.item.generated.is_some()
  }

  /// The glyph outline or bitmap resolved during layout.
  pub fn resolved_glyph(&self, id: u32) -> Option<&Arc<ResolvedGlyph>> {
    self.resolved.get(&id)?.as_ref()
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
    self.line_boxes.shrink_to_fit();
    self.text_items.shrink_to_fit();
    self.layered_runs.shrink_to_fit();
    self.outline_rects.shrink_to_fit();
    self.block_in_inline_outlines.shrink_to_fit();
    self.spans.shrink_to_fit();
    self.layers.shrink_to_fit();
  }

  /// Adds `run` as a text item, passing `ink` each glyph that draws with what it resolves to.
  fn push_run(
    &mut self,
    resources: &RenderResources,
    run: TextItem,
    mut ink: impl FnMut(&PositionedGlyph, &ResolvedGlyph),
  ) {
    let mut table = run.glyph_table.borrow_mut();

    let mut is_resolved = false;

    for glyph in run.glyphs() {
      if !is_resolved && !table.contains_key(&glyph.id) {
        is_resolved = true;
        if let Ok(font) = FontRef::from_index(run.font_data(), run.font_index) {
          resources.cache().glyphs().resolve_into(
            &mut table,
            run.run_face(),
            font,
            run.glyphs().map(|glyph| glyph.id),
            resources.warnings(),
          );
        }
      }
      if let Some(Some(resolved)) = table.get(&glyph.id) {
        ink(&glyph, resolved);
      }
    }
    drop(table);

    self.text_items.push(run);
  }

  /// The characters shaped to `.notdef`, which no available font can draw.
  pub fn uncovered_characters(&self) -> impl Iterator<Item = char> + '_ {
    self
      .text_items
      .iter()
      .flat_map(|item| uncovered_chars_of(self, item))
  }

  /// Like [`Self::uncovered_characters`], restricted to `layer`'s runs whose [`LineItem`] passes
  /// `keep`.
  pub(crate) fn uncovered_characters_in<'a>(
    &'a self,
    block: BoxRef<'a>,
    layer: Option<BoxId>,
    layout: ComputedLayout,
    keep: impl Fn(crate::painter::LineItem) -> bool + 'a,
  ) -> impl Iterator<Item = char> + 'a {
    let offset = layout.content_box_offset().y;

    self
      .runs_of_layer(block, layer)
      .iter()
      .map(|&index| &self.text_items[index])
      .filter(move |item| {
        let Some(first) = item.glyphs().next() else {
          return false;
        };
        let baseline = offset + first.y;
        let (line_top, line_bottom) = item.line_box;

        keep(crate::painter::LineItem {
          baseline,
          top: baseline - item.face.metrics.ascent,
          bottom: baseline + item.face.metrics.descent,
          line: (offset + line_top, offset + line_bottom),
        })
      })
      .flat_map(|item| uncovered_chars_of(self, item))
  }

  /// Each line box's top and bottom, below the content box's top.
  pub fn line_boxes(&self) -> &[(f32, f32)] {
    &self.line_boxes
  }

  #[cfg(feature = "paint-tree")]
  /// The baseline of each line its runs sit on, top first, below the content box's top.
  pub(crate) fn run_baselines(&self) -> &[f32] {
    self.run_baselines.get_or_init(|| {
      let mut baselines: Vec<f32> = self.text_items.iter().map(|item| item.baseline).collect();

      sort_by(&mut baselines, f32::total_cmp);
      baselines.dedup_by(|a, b| (*a - *b).abs() < 0.01);
      baselines
    })
  }

  /// The outline rects of the outlined elements on these lines whose outlines the layer of the
  /// span `layer` paints, or the block for `None`, grouped by element in the order Blink paints
  /// them.
  pub(crate) fn outline_rects_in(&self, layer: Option<BoxId>) -> &[InlineOutlineRect] {
    layer_group(&self.outline_rects, layer, |rect| rect.layer)
  }

  /// Each block-in-inline on these lines, with where Blink's outline phase paints its outline
  /// among those of the outlined elements.
  pub(crate) fn block_in_inline_outlines(&self) -> &[(BoxId, OutlineOrder)] {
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

    layer_group(&self.named_rects, layer, |rect| rect.layer)
      .iter()
      .map(move |rect| {
        (
          rect.id.as_ref(),
          rect.origin + offset,
          rect.size,
          rect.line.below(offset.y),
        )
      })
  }

  /// Each run's text, link, and box, in the content box of `node`, whose inline content these are.
  pub fn measure_runs(&self, node: BoxRef<'_>) -> Vec<MeasuredInlineRun<'_>> {
    let mut runs = Vec::with_capacity(self.text_items.len());
    let mut links = FxHashMap::default();

    for item in &self.text_items {
      let face = &item.face;
      let text = item.text_in(self);

      if text.is_empty() {
        continue;
      }

      let line_scale = item.line_scale;
      let scale = line_scale.scale;
      let origin = line_scale.layout_origin - self.content_box.offset;
      let top = item.baseline - face.metrics.ascent;
      let link = if item.has_text_owner {
        node.box_path_up(item.owner).find_map(|ancestor| {
          let href = ancestor.get().node.as_ref()?.href()?;
          Some(Arc::clone(
            links.entry(ancestor.id).or_insert_with(|| Arc::from(href)),
          ))
        })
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

    runs
  }

  /// The indices of the runs of `block`, whose content these are, that the layer of the span
  /// `layer` paints, or the block for `None`.
  fn runs_of_layer(&self, block: BoxRef<'_>, layer: Option<BoxId>) -> &[usize] {
    layer_group(&self.layered_runs, layer, |&index| {
      block.inline_layer(self.text_items[index].owner)
    })
  }

  /// The single run of `block` that `layer` paints, when it paints exactly one.
  pub(crate) fn single_run<'a>(
    &'a self,
    block: BoxRef<'a>,
    layer: Option<BoxId>,
    paint_offset: Point<f32>,
  ) -> Option<TextFragment<'a>> {
    match self.runs_of_layer(block, layer) {
      [index] => Some(self.run(*index, block, paint_offset)),
      _ => None,
    }
  }

  /// Every run of `block`, whose content these are.
  pub(crate) fn runs<'a>(
    &'a self,
    block: BoxRef<'a>,
    paint_offset: Point<f32>,
  ) -> impl Iterator<Item = TextFragment<'a>> {
    (0..self.text_items.len()).map(move |index| self.run(index, block, paint_offset))
  }

  /// The runs of `block` that the layer of the span `layer` paints, or the block for `None`.
  pub(crate) fn runs_in<'a>(
    &'a self,
    block: BoxRef<'a>,
    layer: Option<BoxId>,
    paint_offset: Point<f32>,
  ) -> impl Iterator<Item = TextFragment<'a>> {
    self
      .runs_of_layer(block, layer)
      .iter()
      .map(move |&index| self.run(index, block, paint_offset))
  }

  fn run<'a>(
    &'a self,
    index: usize,
    block: BoxRef<'a>,
    paint_offset: Point<f32>,
  ) -> TextFragment<'a> {
    let item = &self.text_items[index];
    let node = block.boxes().get(item.owner);
    let context = &node.get().context;

    TextFragment {
      node,
      block,
      style: SizedFontStyle::from_style(&context.style, context),
      item,
      items: self,
      resolved: item.glyph_table.borrow(),
      paint_offset,
      #[cfg(feature = "paint-tree")]
      index,
    }
  }

  /// The backgrounds and borders of the spans of `block`, whose content these are, that the layer
  /// of the span `layer` paints, or the block for `None`.
  pub(crate) fn backgrounds_in<'c>(
    &self,
    block: BoxRef<'c>,
    layer: Option<BoxId>,
  ) -> Vec<InlineBackgroundFragment<'c>> {
    let fragments: Vec<_> = layer_group(&self.spans, layer, |span| block.inline_layer(span.id))
      .iter()
      .map(|span| {
        let owner = block.boxes().get(span.id);

        (owner.inline_decoration(self.content_box.width()), *span)
      })
      .collect();

    resolve_span_fragments(&fragments)
  }
}

/// The items of `layer` in `items`, which come grouped by the layer `of` reads, in layer order.
fn layer_group<T>(items: &[T], layer: Option<BoxId>, of: impl Fn(&T) -> Option<BoxId>) -> &[T] {
  let start = items.partition_point(|item| of(item) < layer);
  let end = start + items[start..].partition_point(|item| of(item) == layer);

  &items[start..end]
}

#[cfg(test)]
mod tests {
  use std::{collections::BTreeMap, rc::Rc, sync::Arc};

  use crate::{
    geometry::{AvailableSpace, Point, Size},
    layout::{
      inline::testing::{render_tree, span},
      node::Node,
      tree::{BoxId, LayoutResults},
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
    let children: Vec<_> = results.children_of(block.root()).collect();
    assert_eq!(children.len(), 1);
    assert_eq!(results.children_of(children[0]).count(), 1);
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
    let items = results.fragment_items(BoxId::ROOT, 0).unwrap();
    let run = items.runs(block.root(), Point::ZERO).next().unwrap();
    assert_eq!(run.node.id, BoxId::ROOT);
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
    let items = results.fragment_items(BoxId::ROOT, 0).unwrap();
    let runs: Vec<_> = items.runs(block.root(), Point::ZERO).collect();
    assert_eq!(runs.len(), 2);
    assert!(Rc::ptr_eq(&runs[0].face, &runs[1].face));
    assert_ne!(runs[0].style.color, runs[1].style.color);
    let measured = items.measure_runs(block.root());
    assert_eq!(measured[0].link.as_deref(), Some("https://example.com"));
    assert_eq!(measured[1].link, None);
  }

  #[test]
  fn text_runs_in_one_anchor_share_the_href_allocation() {
    let link = Node::container([span("red").with_class_name("red"), span("blue")])
      .with_class_name("span")
      .with_attributes(BTreeMap::from([("href".into(), "#section%201".into())]));
    let block = render_tree([link], ".red {color: red}");
    let results = LayoutResults::compute_document(&block, Size::all(AvailableSpace::MaxContent));
    let items = results
      .fragment_items(BoxId::ROOT, 0)
      .expect("inline items");
    let runs = items.measure_runs(block.root());
    let first = runs[0].link.as_ref().expect("first link");
    let second = runs[1].link.as_ref().expect("second link");

    assert_eq!(first.as_ref(), "#section%201");
    assert!(Arc::ptr_eq(first, second));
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
      .fragment_items(BoxId::ROOT, 0)
      .expect("the root's lines");

    let face = &items.text_items[0].face;

    assert!(
      items
        .text_items
        .iter()
        .all(|item| Rc::ptr_eq(face, &item.face))
    );
    assert!(items.text_items.len() > 41);
  }

  #[test]
  fn generated_ellipsis_and_hyphen_runs_hand_out_their_own_text() {
    let ellipsis_block = render_tree(
      [Node::text("Hello world long text")],
      ".container { width: 65px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis }",
    );
    let ellipsis_results =
      LayoutResults::compute_document(&ellipsis_block, Size::all(AvailableSpace::MaxContent));
    let ellipsis_items = ellipsis_results.fragment_items(BoxId::ROOT, 0).unwrap();
    let ellipsis_run = ellipsis_items
      .runs(ellipsis_block.root(), Point::ZERO)
      .find(|run| run.text_node().is_none())
      .expect("generated ellipsis run");
    let ellipsis_clusters: Vec<_> = ellipsis_run.clusters().collect();

    assert_eq!(ellipsis_run.text(), "\u{2026}");
    assert_eq!(ellipsis_clusters.len(), 1);
    assert_eq!(ellipsis_clusters[0], 0.."\u{2026}".len());
    assert_eq!(
      &ellipsis_run.text()[ellipsis_clusters[0].clone()],
      "\u{2026}"
    );

    let hyphen_block = render_tree(
      [Node::text("ab\u{ad}cdef")],
      ".container { width: 18px; hyphenate-character: '-' }",
    );
    let hyphen_results =
      LayoutResults::compute_document(&hyphen_block, Size::all(AvailableSpace::MaxContent));
    let hyphen_items = hyphen_results.fragment_items(BoxId::ROOT, 0).unwrap();
    let hyphen_run = hyphen_items
      .runs(hyphen_block.root(), Point::ZERO)
      .find(|run| run.text() == "-")
      .expect("generated hyphen run");
    let hyphen_clusters: Vec<_> = hyphen_run.clusters().collect();

    assert_eq!(hyphen_clusters.len(), 1);
    assert_eq!(hyphen_clusters[0], 0..1);
    assert_eq!(&hyphen_run.text()[hyphen_clusters[0].clone()], "-");
  }

  #[test]
  fn decoration_inset_applies_to_text_without_an_open_tag() {
    let width_for = |display_contents: bool, inset_px: u32| {
      let extra = if display_contents {
        "display: contents;"
      } else {
        ""
      };
      let css = format!(
        ".u {{ {extra} text-decoration-line: underline; text-decoration-inset: {inset_px}px }}"
      );
      let block = render_tree(
        [Node::container([Node::text("hello")]).with_class_name("u")],
        &css,
      );
      let results = LayoutResults::compute_document(&block, Size::all(AvailableSpace::MaxContent));
      let layout = results.fragment_layout(BoxId::ROOT, 0).unwrap();
      let items = results.fragment_items(BoxId::ROOT, 0).unwrap();
      let root = block.root();
      let run = items.runs(root, Point::ZERO).next().unwrap();
      let cache = root.context.resources.cache();

      run
        .decorations(
          cache,
          layout,
          crate::style::Affine::IDENTITY,
          crate::style::Affine::IDENTITY,
        )
        .first()
        .expect("underline")
        .width
    };

    let full = width_for(true, 0);
    let with_tag = width_for(false, 6);
    let without_tag = width_for(true, 6);

    assert!((full - without_tag - 12.0).abs() < 0.01);
    assert!((with_tag - without_tag).abs() < 0.01);
  }
}
