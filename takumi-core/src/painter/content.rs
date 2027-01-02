//! What a node paints inside its box, besides its children.

use super::{BoxFrame, GlyphDevice, InlineLines, InlineOutlines, LineItem};
use crate::style::Affine;
use crate::{
  context::BoxStyle,
  font_style::SizedFontStyle,
  geometry::{ComputedLayout, Point},
  layout::{
    inline::{FragmentItems, InlineBackgroundFragment},
    node::{ImageData, NodeKind},
    tree::{BoxId, BoxRef},
  },
  paint_chunk::OutlineRange,
  resources::font::FontError,
  scene::{InlineLayer, NodePaint, PageWindow, SceneView},
};

/// A block's inline content in its content box, and the part of it one box paints: the
/// block's own, or an inline layer's.
pub struct PaintedInline<'c> {
  pub(super) backgrounds: Vec<InlineBackgroundFragment<'c>>,
  pub(crate) node: BoxRef<'c>,
  pub(super) items: &'c FragmentItems,
  /// The block's layout, which the content lays out in.
  pub(crate) layout: ComputedLayout,
  /// The inline layer the box paints, none for the block itself.
  pub(super) layer: Option<BoxId>,
  /// Where the block's border box sits in the box that paints the content.
  origin: Point<f32>,
}

impl PaintedInline<'_> {
  /// The block the content lays out in, its border box placed for the painting box at `origin`.
  pub fn frame(&self, origin: Point<f32>) -> BoxFrame {
    BoxFrame::new(self.layout, origin + self.origin)
  }

  /// The transform placing the block's border box, given the painting box's `transform`, and the
  /// frame of the block at that origin.
  pub fn block_placement(&self, transform: Affine) -> (Affine, BoxFrame) {
    (
      transform * Affine::translation(self.origin.x, self.origin.y),
      BoxFrame::new(self.layout, Point::ZERO),
    )
  }

  /// How far text shadows or strokes on this block or its spans can reach past glyph ink, in px.
  fn ink_reach(&self) -> f32 {
    self
      .items
      .span_ink_reach
      .max(crate::scene::text_ink_reach(&self.node.context))
  }

  /// Predicate for the runs of this block that `window` keeps when the painting box sits at
  /// `transform`, widened by this inline content's text shadow and stroke reach.
  pub fn line_filter(&self, window: PageWindow, transform: Affine) -> impl Fn(LineItem) -> bool {
    let (block_transform, block_frame) = self.block_placement(transform);
    window.line_filter(
      block_transform,
      block_frame.layout.size.width,
      self.ink_reach(),
    )
  }

  /// Characters of the runs `keep` accepts that shaped to `.notdef`, in run order.
  pub(crate) fn uncovered_characters<'a>(
    &'a self,
    keep: impl Fn(LineItem) -> bool + 'a,
  ) -> impl Iterator<Item = char> + 'a {
    self
      .items
      .uncovered_characters_in(self.node, self.layer, self.layout, keep)
  }

  #[cfg(feature = "paint-tree")]
  /// The baseline of each line of the block, top first, which numbers its lines.
  pub(crate) fn line_baselines(&self) -> &[f32] {
    self.items.run_baselines()
  }

  /// The lines whose items the box paints.
  pub fn lines(&self, keep: impl Fn(LineItem) -> bool) -> InlineLines<'_> {
    let runs = self
      .items
      .runs_in(self.node, self.layer, self.layout.location);

    self.lines_of(runs, keep)
  }

  /// Paints what the box paints of the content, the box at `origin`.
  pub fn paint(&self, origin: Point<f32>, device: &mut dyn GlyphDevice) {
    self.paint_filtered(origin, |_| true, device);
  }
}

/// What a node paints inside its box decorations.
#[derive(Clone, Copy)]
pub enum OwnContent<'n> {
  /// Lines of inline content: the node's inline formatting context, or a text node's own text.
  Inline(BoxRef<'n>, Option<&'n FragmentItems>),
  /// The part of the inline content of the block `0` a `display: inline` element painting as a
  /// layer of its own paints.
  InlineLayer(BoxRef<'n>, InlineLayer, Option<&'n FragmentItems>),
  /// A replaced image.
  Image(&'n ImageData),
  /// Nothing, including a box whose text an anonymous child box lays out.
  None,
}

impl<'n> OwnContent<'n> {
  /// What `node` paints inside its box.
  pub fn of(node: BoxRef<'n>) -> Self {
    Self::of_fragment(node, None)
  }

  /// The box's own content with the lines of the selected fragment.
  pub(crate) fn of_fragment(node: BoxRef<'n>, items: Option<&'n FragmentItems>) -> Self {
    if node.should_create_inline_layout() {
      return Self::Inline(node, items);
    }

    match node.get().node.as_ref().map(|input| &input.kind) {
      Some(NodeKind::Text(_) | NodeKind::Image(_)) if node.has_anonymous_text_item_child() => {
        Self::None
      }
      Some(NodeKind::Text(_)) => Self::Inline(node, items),
      Some(NodeKind::Image(image)) if node.context.style.is_visible() => Self::Image(image),
      _ => Self::None,
    }
  }

  /// The content of the fragment selected for this paint.
  pub fn of_paint(scene: SceneView<'n>, node: BoxRef<'n>, paint: &NodePaint) -> Self {
    let items = scene
      .results
      .fragment_items(paint.node_id, paint.fragment_index);
    let Some(layer) = paint.inline_layer else {
      return Self::of_fragment(node, items);
    };

    Self::InlineLayer(scene.boxes.get(paint.node_id), layer, items)
  }

  /// The style its inline content lays out in: the node's, its context being `context`, or the
  /// block's for an inline layer.
  pub fn font_style<'c>(&self, context: &'c BoxStyle) -> SizedFontStyle<'c>
  where
    'n: 'c,
  {
    let context = match *self {
      Self::InlineLayer(block, ..) => &block.get().context,
      _ => context,
    };

    SizedFontStyle::from_style(&context.style, context)
  }

  /// Whether the inline content lays anything out at `font_size`.
  pub(crate) fn has_inline_content_for_size(&self, font_size: f32) -> bool {
    let node = match *self {
      Self::Inline(node, _) => node,
      Self::InlineLayer(..) => return true,
      Self::Image(_) | Self::None => return false,
    };

    node.should_create_inline_layout()
      || matches!(
        node.node.as_ref().map(|input| &input.kind),
        Some(NodeKind::Text(_)) if font_size != 0.0
      )
  }

  /// Whether the inline content lays anything out in the node's own `font_style`.
  pub(crate) fn has_inline_content(&self, font_style: &SizedFontStyle) -> bool {
    self.has_inline_content_for_size(font_style.font_size)
  }

  /// The committed lines this box or inline layer paints at `font_size`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn fragment_items_for_size(&self, font_size: f32) -> Option<&'n FragmentItems> {
    match *self {
      Self::Inline(_, items) | Self::InlineLayer(_, _, items)
        if self.has_inline_content_for_size(font_size) =>
      {
        items
      }
      _ => None,
    }
  }

  /// The committed lines this box or inline layer paints.
  pub fn fragment_items(&self, font_style: &SizedFontStyle<'_>) -> Option<&'n FragmentItems> {
    match *self {
      Self::Inline(_, items) | Self::InlineLayer(_, _, items)
        if self.has_inline_content(font_style) =>
      {
        items
      }
      _ => None,
    }
  }

  /// The span whose layer it paints, none for the block's own content, and where the block's
  /// border box sits in the box that paints it.
  pub(crate) fn layer_placement(&self) -> (Option<BoxId>, Point<f32>) {
    match self {
      Self::InlineLayer(_, layer, _) => (
        Some(layer.span),
        Point::new(-layer.layout.location.x, -layer.layout.location.y),
      ),
      _ => (None, Point::ZERO),
    }
  }

  /// The outlines in `range` of the elements in the inline content in its content
  /// box, styled by `font_style`, the node's own; `None` when it has none.
  pub fn inline_outlines(
    &self,
    font_style: &SizedFontStyle<'_>,
    range: OutlineRange,
  ) -> Option<InlineOutlines> {
    let items = self.fragment_items(font_style)?;
    let (layer, origin) = self.layer_placement();

    InlineOutlines::new(range.of(items.outline_rects_in(layer)).to_vec(), origin)
  }

  /// The block whose inline content it paints, and the block's layout given the box's `layout`.
  fn block(&self, layout: ComputedLayout) -> Option<(BoxRef<'n>, ComputedLayout)> {
    match *self {
      Self::Inline(node, _) => Some((node, layout)),
      Self::InlineLayer(block, layer, _) => Some((block, layer.block)),
      Self::Image(_) | Self::None => None,
    }
  }

  /// The inline content in its content box, `None` when it has none.
  pub fn lay_out_inline<'c>(
    &self,
    font_style: &'c SizedFontStyle<'c>,
    layout: ComputedLayout,
  ) -> Option<Result<PaintedInline<'c>, FontError>>
  where
    'n: 'c,
  {
    let (node, block_layout) = self.block(layout)?;
    let items = self.fragment_items(font_style)?;
    let (layer, origin) = self.layer_placement();

    Some(Ok(PaintedInline {
      backgrounds: items.backgrounds_in(node, layer),
      node,
      items,
      layout: block_layout,
      layer,
      origin,
    }))
  }
}
