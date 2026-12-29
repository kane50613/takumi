//! What a node paints inside its box, besides its children.

use std::rc::Rc;

use super::{BoxFrame, GlyphDevice, InlineLines, InlineOutlines, LineItem};
#[cfg(feature = "paint-tree")]
use crate::style::Affine;
use crate::{
  context::RenderContext,
  font_style::SizedFontStyle,
  geometry::{ComputedLayout, Point},
  layout::{
    inline::{FragmentItems, InlineBackgroundFragment, ProcessedInlineSpan, VisualInlineBox},
    node::{ImageData, NodeKind},
    tree::RenderNode,
  },
  paint_chunk::OutlineRange,
  resources::font::FontError,
  scene::{InlineLayer, NodePaint},
};

/// A block's inline content laid out in its content box, and the part of it one box paints: the
/// block's own, or an inline layer's.
pub struct PaintedInline<'c> {
  /// The spans its items process into.
  pub spans: Vec<ProcessedInlineSpan<'c>>,
  pub(super) backgrounds: Vec<InlineBackgroundFragment<'c>>,
  pub(super) node: &'c RenderNode,
  pub(super) items: Rc<FragmentItems>,
  /// The block's layout, which the content lays out in.
  pub(super) layout: ComputedLayout,
  /// The inline layer the box paints, none for the block itself.
  layer: Option<usize>,
  /// Where the block's border box sits in the box that paints the content.
  origin: Point<f32>,
}

impl PaintedInline<'_> {
  /// The text it laid out.
  pub fn text(&self) -> &str {
    &self.items.text
  }

  /// The block the content lays out in, its border box placed for the painting box at `origin`.
  pub fn frame(&self, origin: Point<f32>) -> BoxFrame {
    BoxFrame::new(self.layout, origin + self.origin)
  }

  #[cfg(feature = "paint-tree")]
  /// The transform placing the block's border box, given the painting box's `transform`, and the
  /// frame of the block at that origin.
  pub(crate) fn block_placement(&self, transform: Affine) -> (Affine, BoxFrame) {
    (
      transform * Affine::translation(self.origin.x, self.origin.y),
      BoxFrame::new(self.layout, Point::ZERO),
    )
  }

  #[cfg(feature = "paint-tree")]
  /// The baseline of each line of the block, top first, which numbers its lines.
  pub(crate) fn line_baselines(&self) -> Vec<f32> {
    self.items.run_baselines()
  }

  /// The boxes placed by the block, in source order.
  pub fn inline_boxes(&self) -> &[VisualInlineBox] {
    if self.layer.is_some() {
      &[]
    } else {
      self.items.inline_boxes()
    }
  }

  /// The lines whose items the box paints.
  pub fn lines(&self, keep: impl Fn(LineItem) -> bool) -> InlineLines<'_> {
    self.all_lines(keep).in_layer(&self.spans, self.layer)
  }

  /// Paints what the box paints of the content, the box at `origin`, in the block's `style`.
  pub fn paint(&self, style: &SizedFontStyle, origin: Point<f32>, device: &mut dyn GlyphDevice) {
    self
      .lines(|_| true)
      .paint(&self.spans, style, self.frame(origin), device);
  }
}

/// What a node paints inside its box decorations.
#[derive(Clone, Copy)]
pub enum OwnContent<'n> {
  /// Lines of inline content: the node's inline formatting context, or a text node's own text.
  Inline(&'n RenderNode, usize),
  /// The part of the inline content of the block `0` a `display: inline` element painting as a
  /// layer of its own paints.
  InlineLayer(&'n RenderNode, InlineLayer, usize),
  /// A replaced image.
  Image(&'n ImageData),
  /// Nothing, including a box whose text an anonymous child box lays out.
  None,
}

impl<'n> OwnContent<'n> {
  /// What `node` paints inside its box.
  pub fn of(node: &'n RenderNode) -> Self {
    Self::of_fragment(node, 0)
  }

  /// What fragment `index` of `node` paints inside its box.
  pub(super) fn of_fragment(node: &'n RenderNode, index: usize) -> Self {
    if node.should_create_inline_layout() {
      return Self::Inline(node, index);
    }

    match node.node.as_ref().map(|input| &input.kind) {
      Some(NodeKind::Text(_) | NodeKind::Image(_)) if node.has_anonymous_text_item_child() => {
        Self::None
      }
      Some(NodeKind::Text(_)) => Self::Inline(node, index),
      Some(NodeKind::Image(image)) if node.context.style.is_visible() => Self::Image(image),
      _ => Self::None,
    }
  }

  /// What the box `paint` paints inside its box decorations, its node being `node` under `root`.
  pub fn of_paint(root: &'n RenderNode, node: &'n RenderNode, paint: &NodePaint) -> Self {
    let Some(layer) = paint.inline_layer else {
      return Self::of_fragment(node, paint.fragment_index);
    };

    root
      .node_at_path(&paint.path[..paint.path.len() - layer.span_depth])
      .map_or(Self::None, |block| {
        Self::InlineLayer(block, layer, paint.fragment_index)
      })
  }

  /// The style its inline content lays out in: the node's, its context being `context`, or the
  /// block's for an inline layer.
  pub fn font_style<'c>(&self, context: &'c RenderContext) -> SizedFontStyle<'c>
  where
    'n: 'c,
  {
    let context = match *self {
      Self::InlineLayer(block, ..) => &block.context,
      _ => context,
    };

    SizedFontStyle::from_style(&context.style, context)
  }

  /// Whether the inline content lays anything out in the node's own `font_style`.
  pub(crate) fn has_inline_content(&self, font_style: &SizedFontStyle) -> bool {
    let node = match *self {
      Self::Inline(node, _) => node,
      Self::InlineLayer(..) => return true,
      Self::Image(_) | Self::None => return false,
    };

    node.should_create_inline_layout()
      || matches!(
        node.node.as_ref().map(|input| &input.kind),
        Some(NodeKind::Text(_)) if font_style.sizing.font_size != 0.0
      )
  }

  /// The fragment items the inline content lays out to in the content box of `layout`, styled
  /// by `font_style`, its node's own, without resolving a glyph; `None` when it has none. An
  /// inline layer's are its block's.
  pub fn fragment_items(
    &self,
    font_style: &SizedFontStyle<'_>,
    layout: ComputedLayout,
  ) -> Option<Rc<FragmentItems>> {
    let (node, layout, index) = self.block(layout)?;

    if !self.has_inline_content(font_style) {
      return None;
    }

    node.fragment_items_of(index, layout)
  }

  /// The span whose layer it paints, none for the block's own content, and where the block's
  /// border box sits in the box that paints it.
  fn layer_placement(&self) -> (Option<usize>, Point<f32>) {
    match self {
      Self::InlineLayer(_, layer, _) => (
        Some(layer.span),
        Point::new(-layer.layout.location.x, -layer.layout.location.y),
      ),
      _ => (None, Point::ZERO),
    }
  }

  /// The outlines in `range` of the elements in the inline content laid out in `layout`'s content
  /// box, styled by `font_style`, the node's own; `None` when it has none.
  pub fn inline_outlines(
    &self,
    font_style: &SizedFontStyle<'_>,
    layout: ComputedLayout,
    range: OutlineRange,
  ) -> Option<InlineOutlines> {
    let items = self.fragment_items(font_style, layout)?;
    let (layer, origin) = self.layer_placement();

    InlineOutlines::new(range.of(items.outline_rects_in(layer)).to_vec(), origin)
  }

  /// The block whose inline content it paints, and the block's layout given the box's `layout`.
  fn block(&self, layout: ComputedLayout) -> Option<(&'n RenderNode, ComputedLayout, usize)> {
    match *self {
      Self::Inline(node, index) => Some((node, layout, index)),
      Self::InlineLayer(block, layer, index) => Some((block, layer.block, index)),
      Self::Image(_) | Self::None => None,
    }
  }

  /// The inline content laid out in `layout`'s content box, `None` when it has none.
  pub fn lay_out_inline<'c>(
    &self,
    font_style: &'c SizedFontStyle<'c>,
    layout: ComputedLayout,
  ) -> Option<Result<PaintedInline<'c>, FontError>>
  where
    'n: 'c,
  {
    let (node, block_layout, _) = self.block(layout)?;
    let items = self.fragment_items(font_style, layout)?;
    let spans = node.inline_spans(&items);
    let (layer, origin) = self.layer_placement();

    Some(items.validate_fonts().map(|()| PaintedInline {
      backgrounds: items.backgrounds(&spans),
      node,
      spans: spans.spans,
      items,
      layout: block_layout,
      layer,
      origin,
    }))
  }
}
