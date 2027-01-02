use takumi_core::{
  geometry::{ComputedLayout as Layout, Point},
  layout::tree::BoxRef,
  paint_chunk::OutlineRange,
};

use crate::{
  BoxStyle, Canvas, CanvasDevice, Result,
  node_paint::draw_image_node_content,
  painter::{BoxPainter, OwnContent},
  style::Affine,
};
use takumi_core::scene::PageWindow;

impl Canvas {
  pub(crate) fn translated<T>(&mut self, at: Point<f32>, draw: impl FnOnce(&mut Self) -> T) -> T {
    let parent = self.transform;
    self.transform = parent * Affine::translation(at.x, at.y);
    let result = draw(self);
    self.transform = parent;
    result
  }

  pub(crate) fn draw_outline(&mut self, painter: &BoxPainter<'_>) -> Result<()> {
    let Some(outline) = painter.pending_outline(Point::ZERO) else {
      return Ok(());
    };
    CanvasDevice::paint(self, painter.context(), |device| outline.paint(device))
  }

  pub(crate) fn draw_own_content(
    &mut self,
    node: BoxRef<'_>,
    content: OwnContent<'_>,
    layout: Layout,
    transform: Affine,
    window: PageWindow,
  ) -> Result<()> {
    let style = &node.context;
    if let OwnContent::Image(image) = content {
      return draw_image_node_content(image, &node.image_context(style), self, layout);
    }

    let font = content.font_style(style);
    let Some(line) = content.lay_out_inline(&font, layout) else {
      return Ok(());
    };
    let line = line?;
    let (block_transform, block_frame) = line.block_placement(transform);
    let keep = window
      .expanded_y(line.ink_reach())
      .line_filter(block_transform, block_frame.layout.size.width);
    CanvasDevice::paint(self, style, |device| {
      line.paint_filtered(Point::ZERO, keep, device)
    })
  }

  pub(crate) fn draw_inline_outlines(
    &mut self,
    style: &BoxStyle,
    content: OwnContent<'_>,
    range: OutlineRange,
    transform: Affine,
    width: f32,
    window: PageWindow,
  ) -> Result<()> {
    let font = content.font_style(style);
    let Some(outlines) = content.inline_outlines(&font, range) else {
      return Ok(());
    };
    let keep = window.line_filter(outlines.block_transform(transform), width);
    CanvasDevice::paint(self, style, |device| {
      outlines.paint(Point::ZERO, keep, device)
    })
  }
}
