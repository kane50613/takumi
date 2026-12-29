//! What a replaced inline box paints where its line put it.

use crate::{
  geometry::{ComputedLayout, Point},
  layout::{
    inline::{InlineBoxKind, VisualInlineBox},
    tree::RenderNode,
  },
  painter::PaintedInline,
};

/// A replaced inline box, which paints its own chrome and content into `layout`.
pub struct ReplacedInlineBox<'n> {
  /// The node the box wraps.
  pub node: &'n RenderNode,
  /// The origin in the container's border box.
  pub offset: Point<f32>,
  /// The box's layout in the container's snapping space.
  pub layout: ComputedLayout,
}

impl PaintedInline<'_> {
  /// The in-flow replaced boxes that paint, paired with their positions on the line.
  pub fn replaced_boxes(&self) -> impl Iterator<Item = (&VisualInlineBox, ReplacedInlineBox<'_>)> {
    self
      .inline_boxes()
      .iter()
      .filter(|item| item.kind == InlineBoxKind::InFlow)
      .filter_map(|item| {
        let node = self.node.box_at(item.id)?;
        if node.context.style.svg_data.opacity.0 == 0.0 || node.is_inline_content_box() {
          return None;
        }
        let mut layout = item.placed_border_box(node, self.layout);
        let offset = layout.location;
        layout.location = self.layout.location + offset;
        Some((
          item,
          ReplacedInlineBox {
            node,
            layout,
            offset,
          },
        ))
      })
  }
}
