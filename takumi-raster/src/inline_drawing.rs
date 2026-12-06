use takumi_core::{
  geometry::{ComputedLayout as Layout, Point},
  layout::{
    inline_box::{ReplacedInlineBox, resolve_inline_box},
    outline::{InlineFocusRing, OutlineRects},
  },
  paint_chunk::OutlineRange,
};

use crate::{
  Canvas, CanvasDevice, DeferredOutline, RenderContext, Result, SizedFontStyle, draw_box_shell,
  layout::inline::{InlineBoxItem, InlineBoxKind, ProcessedInlineSpan, VisualInlineBox},
  node_paint::draw_image_node_content,
  painter::{OwnContent, PaintedInline},
  style::Affine,
};

pub(crate) fn draw_inline_box(
  inline_box: &VisualInlineBox,
  item: &InlineBoxItem<'_>,
  container: Layout,
  canvas: &mut Canvas,
  transform: Affine,
) -> Result<()> {
  let Some(ReplacedInlineBox { node, layout }) = resolve_inline_box(inline_box, item, container)
  else {
    return Ok(());
  };

  if !node.paints_own_box() {
    return Ok(());
  }

  let mut context = node.context.clone();

  context.transform = transform * Affine::translation(layout.location.x, layout.location.y);
  draw_box_shell(&context, canvas, layout, None, true)?;
  draw_own_content(
    OwnContent::of(node),
    &node.image_context(&context),
    canvas,
    layout,
  )?;
  if let Some(outline) =
    DeferredOutline::of(&context, layout, &OutlineRects::border_box(layout.size))
  {
    outline.paint(canvas)?;
  }
  Ok(())
}

/// Draws `content`, a node's own image or inline content, in `context`, then the inline boxes the
/// content places.
pub(crate) fn draw_own_content(
  content: OwnContent<'_>,
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  if let OwnContent::Image(image) = content {
    return draw_image_node_content(image, context, canvas, layout);
  }

  let font_style = content.font_style(context);
  let Some(painted) = content.lay_out_inline(&font_style, layout) else {
    return Ok(());
  };
  let painted = painted?;

  draw_inline_layout(context, canvas, &painted, &font_style)?;

  if !matches!(content, OwnContent::Inline(_)) {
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
/// at `layout`, in `context`, their focus rings taking in `focus_rings` too.
pub(crate) fn draw_inline_outlines(
  (content, range, focus_rings): (OwnContent<'_>, OutlineRange, &[InlineFocusRing]),
  context: &RenderContext,
  canvas: &mut Canvas,
  layout: Layout,
) -> Result<()> {
  let font_style = content.font_style(context);
  let Some(outlines) = content.inline_outlines(&font_style, layout, range, focus_rings) else {
    return Ok(());
  };

  CanvasDevice::paint(canvas, context, |device| {
    outlines.paint(Point::ZERO, |_| true, device);
  })
}

pub(crate) fn draw_inline_layout(
  context: &RenderContext,
  canvas: &mut Canvas,
  painted: &PaintedInline<'_>,
  font_style: &SizedFontStyle,
) -> Result<()> {
  let mut device = CanvasDevice::of(canvas, context);

  painted.paint(font_style, Point::ZERO, &mut device);
  device.finish()
}
