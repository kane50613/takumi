//! Text boxes' inline layout, read from the fragment items layout left on each box.

use takumi_core::{
  font_style::SizedFontStyle,
  geometry::ComputedLayout as Layout,
  layout::tree::RenderNode,
  painter::{OwnContent, PaintedInline},
};

use crate::options::PdfError;

/// Lays out `content`, the text the box of `node` at `layout` paints, and visits it. `None` when the
/// box lays out no runs.
pub(crate) fn visit_inline_layout<R>(
  (node, content): (&RenderNode, OwnContent<'_>),
  layout: Layout,
  visit: impl FnOnce(&PaintedInline<'_>, &SizedFontStyle<'_>) -> R,
) -> Result<Option<R>, PdfError> {
  let font_style = content.font_style(&node.context);

  content
    .lay_out_inline(&font_style, layout)
    .map(|painted| Ok(visit(&painted.map_err(PdfError::Font)?, &font_style)))
    .transpose()
}
