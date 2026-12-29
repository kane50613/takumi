use takumi_core::{
  geometry::{ComputedLayout as Layout, Point},
  layout::{
    inline_box::{ReplacedInlineBox, resolve_inline_box},
    tree::RenderNode,
  },
  paint_chunk::OutlineRange,
};

use crate::{
  Canvas, CanvasDevice, RasterContext, Result, draw_box_shell,
  layout::inline::{InlineBoxItem, InlineBoxKind, ProcessedInlineSpan, VisualInlineBox},
  node_paint::draw_image_node_content,
  painter::{BoxPainter, OwnContent},
  style::Affine,
};

fn draw_inline_box(
  inline_box: &VisualInlineBox,
  item: &InlineBoxItem<'_>,
  container: Layout,
  canvas: &mut Canvas,
  transform: Affine,
) -> Result<()> {
  let Some(ReplacedInlineBox {
    node,
    layout,
    offset,
  }) = resolve_inline_box(inline_box, item, container)
  else {
    return Ok(());
  };

  if !node.paints_own_box() {
    return Ok(());
  }

  let context = RasterContext {
    render: &node.context,
    transform,
  }
  .translated(offset);

  draw_box_shell(
    &BoxPainter::new(context.render, layout),
    context,
    canvas,
    None,
    true,
  )?;
  draw_own_content(node, OwnContent::of(node), context, canvas, layout)?;
  context.draw_outline(layout, canvas)
}

/// Draws `content`, a node's own image or inline content, in `context`, then the inline boxes the
/// content places.
pub(crate) fn draw_own_content(
  node: &RenderNode,
  content: OwnContent<'_>,
  context: RasterContext<'_>,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  if let OwnContent::Image(image) = content {
    let render = node.image_context(context.render);
    return draw_image_node_content(
      image,
      RasterContext {
        render: &render,
        ..context
      },
      canvas,
      layout,
    );
  }

  let font_style = content.font_style(context.render);
  let Some(painted) = content.lay_out_inline(&font_style, layout) else {
    return Ok(());
  };
  let painted = painted?;

  CanvasDevice::paint(canvas, context, |device| {
    painted.paint(&font_style, Point::ZERO, device);
  })?;

  if !matches!(content, OwnContent::Inline(..)) {
    return Ok(());
  }

  for positioned in painted
    .runs
    .inline_boxes
    .iter()
    .filter(|positioned| positioned.kind == InlineBoxKind::InFlow)
  {
    if let Some(ProcessedInlineSpan::Box(item)) = painted.spans.get(positioned.id as usize) {
      draw_inline_box(positioned, item, layout, canvas, context.transform)?;
    }
  }
  Ok(())
}

/// Draws the outlines in `range` of the elements in `content`, a node's inline content laid out
/// at `layout`, in `context`.
pub(crate) fn draw_inline_outlines(
  (content, range): (OwnContent<'_>, OutlineRange),
  context: RasterContext<'_>,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  let font_style = content.font_style(context.render);
  let Some(outlines) = content.inline_outlines(&font_style, layout, range) else {
    return Ok(());
  };

  CanvasDevice::paint(canvas, context, |device| {
    outlines.paint(Point::ZERO, |_| true, device);
  })
}
