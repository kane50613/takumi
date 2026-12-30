use takumi_core::{
  geometry::{ComputedLayout as Layout, Point},
  layout::tree::RenderNode,
  paint_chunk::OutlineRange,
};

use crate::{
  BoxStyle, Canvas, CanvasDevice, Result, draw_box_shell,
  node_paint::draw_image_node_content,
  painter::{BoxPainter, OwnContent},
  style::Affine,
};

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
    node: &RenderNode,
    content: OwnContent<'_>,
    layout: Layout,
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
    CanvasDevice::paint(self, style, |device| line.paint(Point::ZERO, device))?;
    if matches!(content, OwnContent::Inline(..)) {
      for (_, child) in line.replaced_boxes() {
        if child.node.paints_own_box() {
          self.translated(child.offset, |canvas| {
            let painter = BoxPainter::new(&child.node.context, child.layout);
            draw_box_shell(&painter, canvas, None, true)?;
            canvas.draw_own_content(child.node, OwnContent::of(child.node), child.layout)?;
            canvas.draw_outline(&painter)
          })?;
        }
      }
    }
    Ok(())
  }

  pub(crate) fn draw_inline_outlines(
    &mut self,
    style: &BoxStyle,
    content: OwnContent<'_>,
    range: OutlineRange,
  ) -> Result<()> {
    let font = content.font_style(style);
    let Some(outlines) = content.inline_outlines(&font, range) else {
      return Ok(());
    };
    CanvasDevice::paint(self, style, |device| {
      outlines.paint(Point::ZERO, |_| true, device)
    })
  }
}
