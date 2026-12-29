//! What a replaced inline box paints where its line put it.

use crate::{
  geometry::{ComputedLayout, Point},
  layout::{
    inline::{InlineBoxItem, VisualInlineBox},
    tree::RenderNode,
  },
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

/// The replaced box `positioned` paints, or nothing at zero opacity or for an inline content box.
pub fn resolve_inline_box<'n>(
  positioned: &VisualInlineBox,
  item: &InlineBoxItem<'n>,
  container: ComputedLayout,
) -> Option<ReplacedInlineBox<'n>> {
  let node = item.render_node;

  if node.context.style.svg_data.opacity.0 == 0.0 || node.is_inline_content_box() {
    return None;
  }

  let mut layout = item.placed_border_box(positioned, container);
  let offset = layout.location;
  layout.location = container.location + offset;
  Some(ReplacedInlineBox {
    node,
    offset,
    layout,
  })
}
