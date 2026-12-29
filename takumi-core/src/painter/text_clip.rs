//! The text a box's `background-clip: text` background shows through: the inline content of the
//! box and of every box inside it, as Blink's `kTextClip` paint phase walks them.

use super::{
  BoxFrame, BoxPainter, FillShape, GlyphDevice, OwnContent, PaintedInline, StripBackground,
};
use crate::{
  context::RenderContext,
  error::{Error, Result},
  font_style::SizedFontStyle,
  geometry::{NodeId, Point},
  layout::{
    layout_view::LayoutView,
    tree::{ContainingBlocks, RenderNode, StitchedFragment},
  },
  scene::NodePaint,
  style::{Affine, BackgroundClip, Display},
};

/// A box whose background shows only through the text inside it, and that text.
pub struct TextClip<'s> {
  node: &'s RenderNode,
  context: &'s RenderContext,
  node_id: NodeId,
  fragment_index: usize,
  fragment: StitchedFragment,
  results: LayoutView<'s>,
}

impl<'s> TextClip<'s> {
  /// The text clip of the box `owner` paints in `root` under `context`, laid out in `results`,
  /// when its `background-clip` is `text`.
  pub fn of(
    root: &'s RenderNode,
    results: LayoutView<'s>,
    owner: &NodePaint,
    context: &'s RenderContext,
  ) -> Result<Option<Self>> {
    let Some(node) = root.node_at_path(&owner.path) else {
      return Ok(None);
    };

    if node.context.style.background_data.background_clip != BackgroundClip::Text
      || !node.paints_own_box()
    {
      return Ok(None);
    }

    Ok(Some(Self {
      node,
      context,
      node_id: owner.node_id,
      fragment: owner.stitched_fragment(results)?,
      fragment_index: owner.fragment_index,
      results,
    }))
  }

  /// Fills the box's border box, at `origin`, with its background through the glyphs and
  /// decorations of its text.
  pub fn paint_background(&self, origin: Point<f32>, device: &mut dyn GlyphDevice) -> Result<()> {
    let context = self.context;
    let frame = BoxFrame::new(self.fragment.layout, origin);
    let background = BoxPainter::of_fragment(context, self.fragment).background();
    let at = origin + background.offset;
    let clip = FillShape::Rect(background.size);
    let background = StripBackground {
      node: self.node,
      context,
      background,
      strip: frame,
    };
    let mut result = Ok(());

    device.fill_text_clip(
      &background,
      &clip,
      Affine::translation(at.x, at.y),
      &mut |mask| {
        if result.is_ok() {
          result = TextMask::new(self.results).paint(
            self.node,
            self.context,
            self.node_id,
            Some((frame, self.fragment_index)),
            mask,
          );
        }
      },
    );

    result
  }
}

/// The frame and index of a box's fragment.
type PlacedFragment = (BoxFrame, usize);

/// The boxes drawing their text into a text clip, as Blink's `kTextClip` reaches them.
struct TextMask<'r> {
  results: LayoutView<'r>,
  /// Where each box whose children may be hoisted to it is on this page.
  containing_blocks: ContainingBlocks<Option<PlacedFragment>>,
}

impl<'r> TextMask<'r> {
  fn new(results: LayoutView<'r>) -> Self {
    Self {
      results,
      containing_blocks: ContainingBlocks::default(),
    }
  }

  /// Paints the text of `node`, laid out as `node_id` and `placed` on this page, and of the boxes
  /// inside it, in black. A box this page does not hold may still have one hoisted to it.
  fn paint(
    &mut self,
    node: &RenderNode,
    context: &RenderContext,
    node_id: NodeId,
    placed: Option<PlacedFragment>,
    device: &mut dyn GlyphDevice,
  ) -> Result<()> {
    if let Some((frame, index)) = placed {
      self.paint_inline_content(node, context, index, frame, device)?;
    }

    if node.children.is_none() {
      return Ok(());
    }

    let is_inline_formatting_context = node.should_create_inline_layout();

    self.containing_blocks.record_placement(node_id, placed);

    let is_flex_or_grid_item = node
      .context
      .style
      .base_data
      .display
      .should_blockify_children();

    for child in self.results.box_children(node_id)? {
      let mut path = Vec::new();

      child.extend_path(&mut path);

      let Some(child_node) = node.node_at_path(&path) else {
        return Err(Error::InvalidLayoutNode(child.node_id.into()));
      };

      // Of an inline formatting context's boxes, only its inline content boxes draw text in.
      if is_inline_formatting_context && !child_node.is_inline_content_box() {
        continue;
      }

      let child_context = &child_node.context;

      if child_context.style.base_data.display == Display::None
        || child_context
          .style
          .floats_in_own_layer(is_flex_or_grid_item)
      {
        continue;
      }

      let child_placed = self
        .containing_blocks
        .recorded_placement_for(self.results.hoisted_cb(node_id, child), placed)
        .flatten()
        .and_then(|(base, index)| Some((base, self.results.fragment_in(child.node_id, index)?)))
        .map(|(base, index)| {
          let layout = self.results.fragment_layout(child.node_id, index)?;
          let frame = BoxFrame::new(
            child_node.paint_layout(base.layout.location, layout),
            base.origin + layout.location,
          );

          Ok::<_, Error>((frame, index))
        })
        .transpose()?;

      self.paint(
        child_node,
        child_context,
        child.node_id,
        child_placed,
        device,
      )?;
    }

    Ok(())
  }

  /// Paints `node`'s inline content, laid out as `node_id` with its border box at `origin`.
  fn paint_inline_content(
    &self,
    node: &RenderNode,
    context: &RenderContext,
    index: usize,
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) -> Result<()> {
    let layout = frame.layout;
    let font_style = SizedFontStyle::from_style(&context.style, context);
    let Some(painted) = OwnContent::of_fragment(node, index).lay_out_inline(&font_style, layout)
    else {
      return Ok(());
    };
    let PaintedInline { spans, runs, .. } = painted?;

    runs
      .lines(layout, |_| true)
      .paint_mask(&spans, &font_style, frame, device);

    Ok(())
  }
}
