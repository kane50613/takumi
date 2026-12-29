//! The text a box's `background-clip: text` background shows through: the inline content of the
//! box and of every box inside it, as Blink's `kTextClip` paint phase walks them.

use super::{BoxFrame, BoxPainter, FillShape, GlyphDevice, OwnContent, StripBackground};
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
    let Some(node) = owner.resolve(root) else {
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
            (self.node_id, self.fragment_index),
            frame,
            mask,
          );
        }
      },
    );

    result
  }
}

/// The boxes drawing their text into a text clip, as Blink's `kTextClip` reaches them.
struct TextMask<'r> {
  results: LayoutView<'r>,
  /// The frame and fragment index of each box whose children may be hoisted to it.
  containing_blocks: ContainingBlocks<(BoxFrame, usize)>,
}

impl<'r> TextMask<'r> {
  fn new(results: LayoutView<'r>) -> Self {
    Self {
      results,
      containing_blocks: ContainingBlocks::default(),
    }
  }

  /// Paints the text of `node` under `context`, laid out as `node_id` with its border box at
  /// `origin`, and of the boxes inside it, in black.
  fn paint(
    &mut self,
    node: &RenderNode,
    context: &RenderContext,
    (node_id, index): (NodeId, usize),
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) -> Result<()> {
    self.paint_inline_content(node, context, (node_id, index), frame, device)?;

    if node.children.is_none() {
      return Ok(());
    }

    let is_inline_formatting_context = node.should_create_inline_layout();

    self
      .containing_blocks
      .record_placement(node_id, (frame, index));

    let is_flex_or_grid_item = node
      .context
      .style
      .base_data
      .display
      .should_blockify_children();

    for child in self.results.box_children(node_id)? {
      let Some((base, container_index)) = self
        .containing_blocks
        .recorded_placement_for(self.results.hoisted_cb(node_id, child), (frame, index))
      else {
        continue;
      };
      let child_order = node.order + (usize::from(child.node_id) - usize::from(node_id));
      let Some(child_node) = node.box_at(child_order) else {
        return Err(Error::InvalidLayoutNode(child.node_id.into()));
      };

      // Of an inline formatting context's boxes, only its inline content boxes draw text in.
      if is_inline_formatting_context && !child_node.is_inline_content_box() {
        continue;
      }

      let Some(fragment) = self.results.fragment_in(child.node_id, container_index) else {
        continue;
      };
      let child_layout = self.results.fragment_layout(child.node_id, fragment)?;
      let child_context = &child_node.context;

      if child_context.style.base_data.display == Display::None
        || child_context
          .style
          .floats_in_own_layer(is_flex_or_grid_item)
      {
        continue;
      }

      self.paint(
        child_node,
        child_context,
        (child.node_id, fragment),
        BoxFrame::new(
          child_node.paint_layout(base.layout.location, child_layout),
          base.origin + child_layout.location,
        ),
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
    (node_id, index): (NodeId, usize),
    frame: BoxFrame,
    device: &mut dyn GlyphDevice,
  ) -> Result<()> {
    let layout = frame.layout;
    let font_style = SizedFontStyle::from_style(&context.style, context);
    let Some(painted) = OwnContent::of_fragment(node, self.results.fragment_items(node_id, index))
      .lay_out_inline(&font_style, layout)
    else {
      return Ok(());
    };
    let painted = painted?;

    painted.all_lines(|_| true).paint_mask(frame, device);

    Ok(())
  }
}
