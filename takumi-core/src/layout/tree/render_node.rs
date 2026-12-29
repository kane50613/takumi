//! The styled box tree layout reads, Blink's `LayoutObject` tree.

use std::{borrow::Cow, rc::Rc};

#[cfg(feature = "svg")]
use crate::layout::node::HtmlTag;
use crate::layout::widget::default_checkable_size;
use crate::{
  context::BoxStyle,
  font_style::SizedFontStyle,
  geometry::{NodeId, Rect},
  layout::{
    floats_utils::Float as LayoutFloat,
    layout_style::LayoutStyle,
    node::{Node, NodeKind},
    text_control::TextControlBox,
  },
  painter::OwnContent,
  style::{Display, Float, Length, Position, SizingContext, WhiteSpaceCollapse},
};

/// Who created a box: the author's node tree, or a layout-generated construct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeOrigin {
  /// An authored node, at its document-order position in the source tree.
  Authored {
    /// Position in the source tree, counted in document order.
    source_order: usize,
  },
  /// A generated `::marker` box.
  Marker,
  /// A generated `::before`/`::after` box.
  Pseudo,
  /// An anonymous box layout invented, such as an inline-text wrapper.
  Anonymous,
}

/// A styled node plus its children, ready for layout.
#[derive(Clone)]
pub struct RenderNode {
  /// Resolved style and rendering context.
  pub context: BoxStyle,
  /// Source node, absent for anonymous wrappers.
  pub node: Option<Node>,
  /// Who created this box.
  pub origin: NodeOrigin,
  /// Child render nodes.
  pub children: Option<Box<[RenderNode]>>,
  pub(in crate::layout) layout_style: Option<Rc<LayoutStyle>>,
  pub(in crate::layout) table: Option<Rc<crate::layout::table::TableStructure>>,
  pub(crate) layout_style_override: Option<Rc<LayoutStyle>>,
  /// Text for an anonymous inline-text wrapper.
  pub anonymous_text_content: Option<String>,
  /// The alternative text of the generated content this box belongs to, read in place of what its
  /// boxes draw, which all share the one string. Empty reads nothing, `None` reads what it draws.
  pub alternative_text: Option<Rc<str>>,
  pub(crate) force_inline_layout: bool,
  /// Blink's `IsBlockInInline`: the anonymous block holding block-level children of an inline box.
  pub(crate) is_block_in_inline: bool,
  /// Whether it is the root element, whose box always establishes an independent formatting
  /// context, as Blink's `CreatesNewFormattingContext` reads `IsDocumentElement`.
  pub(crate) is_root_element: bool,
  /// Whether it is a flex or grid item, which does not float whatever its `float`, as Blink's
  /// `IsInsideDisplayIgnoringFloatingChildren` has it.
  pub(crate) is_flex_or_grid_item: bool,
  /// Whether it is a run of text and no element's box, so a flex or grid container wraps it and
  /// the runs beside it in one anonymous item.
  pub(crate) is_text_run: bool,
  /// The part it plays in a text control, if any.
  pub(crate) text_control: Option<TextControlBox>,
  /// The background of the root element, or of its `<body>` when it has none, which paints over the
  /// whole canvas: a box without children that holds the style.
  pub canvas_background: Option<Box<RenderNode>>,
  /// Preorder position in the finished box tree, including anonymous and generated boxes.
  pub order: usize,
  pub(super) subtree_end: usize,
}

/// Drops the render tree iteratively; recursive drop glue overflows the stack
/// on deep user trees, same reason `Node` has an iterative `Drop`.
impl Drop for RenderNode {
  fn drop(&mut self) {
    let mut stack: Vec<RenderNode> = Vec::new();
    let collect = |node: &mut RenderNode, stack: &mut Vec<RenderNode>| {
      if let Some(children) = node.children.take() {
        stack.extend(children.into_vec());
      }
    };

    collect(self, &mut stack);
    while let Some(mut node) = stack.pop() {
      collect(&mut node, &mut stack);
    }
  }
}

impl RenderNode {
  /// Blink's `HasDescendantThatDependsOnPercentageBlockSize`.
  pub(crate) fn has_descendant_that_depends_on_percentage_block_size(&self) -> bool {
    self.children.iter().flatten().any(|child| {
      let style = child.layout_box_style(&child.context.sizing);

      !style.is_out_of_flow()
        && (child.depends_on_percentage_block_size(&style)
          || (style.position == Position::Relative
            && (style.inset.top.has_percent() || style.inset.bottom.has_percent())))
    })
  }

  /// Blink's `DependsOnPercentageBlockSize` of the box's fragment laid out with `style`: its block
  /// size resolves a percentage, or the content of an inline or anonymous box does.
  pub(crate) fn depends_on_percentage_block_size(&self, style: &LayoutStyle) -> bool {
    if self.is_inline_span() {
      return self.has_descendant_that_depends_on_percentage_block_size();
    }

    style.size.height.may_have_percent_dependence()
      || style.min_size.height.may_have_percent_dependence()
      || style.max_size.height.may_have_percent_dependence()
      || (self.origin == NodeOrigin::Anonymous
        && self.has_descendant_that_depends_on_percentage_block_size())
  }
}

impl RenderNode {
  /// The style the native layout lays this node out with: its own override when it has one,
  /// otherwise its computed style.
  pub(crate) fn layout_box_style(&self, sizing: &SizingContext) -> LayoutStyle {
    let mut style = match self.layout_style_override.as_deref() {
      Some(style) => LayoutStyle {
        is_replaced: self.is_replaced(),
        ..style.clone()
      },
      None => LayoutStyle::from_computed(&self.context.style, sizing, self.is_replaced()),
    };

    style.ignores_overflow_for_inline_block_baseline =
      matches!(self.text_control, Some(TextControlBox::InnerEditor(_)));
    style.takes_border_box_baseline = default_checkable_size(&self.context).is_some();
    if self.is_flex_or_grid_item {
      style.float = LayoutFloat::None;
    }
    style
  }

  fn is_replaced(&self) -> bool {
    self.node.as_ref().is_some_and(Node::is_replaced_element)
  }

  /// `context`, the node's own or one derived from it, as the node's image content draws in it: an
  /// `svg` element's inherits the box's `color`, and any other image is a document isolated from
  /// it, as Blink's `SVGImage` is.
  #[doc(hidden)]
  pub fn image_context<'c>(&self, context: &'c BoxStyle) -> Cow<'c, BoxStyle> {
    #[cfg(feature = "svg")]
    if self
      .node
      .as_ref()
      .is_some_and(|node| node.is_element(HtmlTag::Svg))
    {
      return Cow::Owned(context.for_svg_element());
    }

    Cow::Borrowed(context)
  }

  /// A box with no layout override.
  pub(crate) fn new(
    context: BoxStyle,
    origin: NodeOrigin,
    node: Option<Node>,
    children: Option<Box<[RenderNode]>>,
  ) -> Self {
    Self {
      context,
      node,
      origin,
      children,
      layout_style_override: None,
      layout_style: None,
      table: None,
      anonymous_text_content: None,
      alternative_text: None,
      force_inline_layout: false,
      is_block_in_inline: false,
      is_root_element: false,
      is_flex_or_grid_item: false,
      is_text_run: false,
      text_control: None,
      canvas_background: None,
      order: 0,
      subtree_end: 0,
    }
  }

  /// Whether it has inline content of its own to lay out.
  pub(crate) fn has_own_inline_content(&self) -> bool {
    let font_style = SizedFontStyle::from_style(&self.context.style, &self.context);

    OwnContent::of(self).has_inline_content(&font_style)
  }

  /// About how many layout nodes its subtree builds, positioned inline spans included.
  pub(super) fn layout_node_estimate(&self) -> usize {
    let mut count = 0;
    let mut boxes = vec![self];
    let mut inline = Vec::new();

    while let Some(node) = boxes.pop() {
      count += 1;

      let children = node.children.iter().flatten();

      if node.should_create_inline_layout() {
        inline.extend(children);
      } else {
        boxes.extend(children);
      }

      while let Some(item) = inline.pop() {
        if item.is_out_of_flow() {
          boxes.push(item);
        } else if item.is_inline_span() {
          count += usize::from(item.context.style.base_data.position.is_positioned());
          inline.extend(item.children.iter().flatten());
        }
      }
    }

    count
  }

  /// The generated `::marker` box, its first child as Blink's `::marker` pseudo-element is.
  pub(crate) fn marker(&self) -> Option<&RenderNode> {
    self
      .children
      .as_deref()?
      .first()
      .filter(|child| child.origin == NodeOrigin::Marker)
  }

  /// Its children after the marker, which its own text comes between.
  pub(crate) fn children_after_marker(&self) -> &[RenderNode] {
    let children = self.children.as_deref().unwrap_or_default();

    &children[usize::from(self.marker().is_some())..]
  }

  pub(super) fn is_br(&self) -> bool {
    self.node.as_ref().is_some_and(Node::is_br)
  }

  fn is_anonymous_text_item(&self) -> bool {
    self.anonymous_text_content.is_some() && self.node.is_none()
  }

  fn is_whitespace_only_text_node(&self) -> bool {
    self
      .node
      .as_ref()
      .is_some_and(Node::is_whitespace_only_text)
  }

  // Only fully collapsible white space may be dropped.
  pub(in crate::layout) fn is_collapsible_whitespace_only_text_node(&self) -> bool {
    self.context.style.inherited_data.white_space_collapse == WhiteSpaceCollapse::Collapse
      && self.is_whitespace_only_text_node()
  }

  /// Whether the node paints its own shadows, background, and border, unlike a hidden or anonymous box.
  pub fn paints_own_box(&self) -> bool {
    self.node.is_some() && self.context.style.is_visible()
  }

  /// True if any direct child is an anonymous text item.
  pub fn has_anonymous_text_item_child(&self) -> bool {
    self
      .children
      .as_ref()
      .is_some_and(|children| children.iter().any(RenderNode::is_anonymous_text_item))
  }

  /// Whether it is a text node without a tag, whose text belongs to its parent element.
  #[cfg(feature = "paint-tree")]
  pub(crate) fn is_untagged_text(&self) -> bool {
    self
      .node
      .as_ref()
      .is_some_and(|node| matches!(node.kind, NodeKind::Text(_)) && node.tag_name().is_none())
  }

  /// The authored node's document-order position, absent for generated boxes.
  pub fn source_order(&self) -> Option<usize> {
    match self.origin {
      NodeOrigin::Authored { source_order } => Some(source_order),
      _ => None,
    }
  }

  /// The box's preorder id in the layout rooted here, including a subtree laid out on its own.
  pub(in crate::layout) fn id_of(&self, node: &RenderNode) -> NodeId {
    NodeId::new(node.order - self.order)
  }

  pub(crate) fn subtree(&self) -> std::ops::Range<usize> {
    self.order..self.subtree_end
  }

  /// Resolves the descendant at `path` (child indices from this node).
  pub fn node_at_path(&self, path: &[usize]) -> Option<&RenderNode> {
    let mut current = self;
    for &index in path {
      current = current.children.as_deref()?.get(index)?;
    }
    Some(current)
  }

  pub(crate) fn is_inline_level(&self) -> bool {
    self.context.style.base_data.display.is_inline_level()
  }

  /// Blink's `IsAtomicInlineLevel` for an inline-level box: an inline replaced element, or an
  /// inline-level container whose content lays out as a box of its own.
  pub(crate) fn is_inline_atomic_container(&self) -> bool {
    match self.context.style.base_data.display {
      Display::InlineBlock
      | Display::InlineFlex
      | Display::InlineGrid
      | Display::InlineTable
      | Display::WebkitInlineBox => true,
      Display::Inline => self.is_replaced(),
      _ => false,
    }
  }

  /// True if this node is laid out as an inline-level box (atomic inline or float).
  pub(crate) fn participates_as_inline_box(&self) -> bool {
    self.is_inline_atomic_container() || self.context.style.base_data.float != Float::None
  }

  pub(super) fn participates_in_inflow_inline_formatting_context(&self) -> bool {
    self.is_inline_level()
      || self.is_inline_atomic_container()
      || self.anonymous_text_content.is_some()
  }

  /// Blink's `IsOriginalDisplayInlineType`: whether the box was inline-level before positioning or
  /// floating blockified it.
  pub(crate) fn is_original_display_inline_type(&self) -> bool {
    self.context.style.original_display.is_inline_level()
  }

  pub(crate) fn participates_in_inline_formatting_context(&self) -> bool {
    self.participates_in_inflow_inline_formatting_context()
      || self.is_out_of_flow()
      || self.context.style.base_data.float != Float::None
  }

  pub(crate) fn is_out_of_flow(&self) -> bool {
    self.context.style.base_data.position.is_out_of_flow()
  }

  /// True if this node's children form an inline formatting context.
  pub fn should_create_inline_layout(&self) -> bool {
    self.force_inline_layout
      || (matches!(
        self.context.style.base_data.display,
        Display::Block
          | Display::FlowRoot
          | Display::InlineBlock
          | Display::ListItem
          | Display::TableCell
          | Display::TableCaption
      ) && self.children.as_ref().is_some_and(|children| {
        // `all` first: it stops at a block child, so a block container answers at once.
        children
          .iter()
          .all(RenderNode::participates_in_inline_formatting_context)
          && children
            .iter()
            .any(RenderNode::participates_in_inflow_inline_formatting_context)
      }))
  }

  /// The padding, its percentages of `containing_block_width`.
  pub(crate) fn padding_px(&self, containing_block_width: f32) -> Rect<f32> {
    self
      .padding()
      // Blink's `MinimumValueForLength`.
      .map(|length| {
        length
          .to_px(&self.context.sizing, containing_block_width)
          .max(0.0)
      })
  }

  /// The child-index path to `node` in this tree, `self` included.
  pub fn path_to(&self, node: &RenderNode) -> Option<Vec<usize>> {
    let path = self.inline_child_path(node.order)?;
    std::ptr::eq(self.node_at_path(&path)?, node).then(|| path.into_vec())
  }

  /// Used border widths in pixels.
  pub(crate) fn border_px(&self) -> Rect<f32> {
    let style = &self.context.style;

    Rect {
      top: style.box_data.border_top_width.clone(),
      right: style.box_data.border_right_width.clone(),
      bottom: style.box_data.border_bottom_width.clone(),
      left: style.box_data.border_left_width.clone(),
    }
    .map(|width| width.to_used_px(&self.context.sizing))
  }

  /// The margins, their percentages of `containing_block_width`.
  pub(in crate::layout) fn margin_px(&self, containing_block_width: f32) -> Rect<f32> {
    self
      .margin()
      .map(|length| length.to_px(&self.context.sizing, containing_block_width))
  }

  /// The sides Blink's `MayHavePadding` finds a padding on.
  pub(in crate::layout) fn may_have_padding(&self) -> Rect<bool> {
    self
      .padding()
      .map(|length| length.may_be_nonzero(&self.context.sizing))
  }

  /// The sides Blink's `MayHaveMargin` finds a margin on.
  pub(in crate::layout) fn may_have_margin(&self) -> Rect<bool> {
    self
      .margin()
      .map(|length| length.may_be_nonzero(&self.context.sizing))
  }

  /// The specified padding.
  fn padding(&self) -> Rect<Length> {
    let style = &self.context.style;

    Rect {
      top: style.box_data.padding_top.clone(),
      right: style.box_data.padding_right.clone(),
      bottom: style.box_data.padding_bottom.clone(),
      left: style.box_data.padding_left.clone(),
    }
  }

  /// The specified margins.
  pub(super) fn margin(&self) -> Rect<Length> {
    let style = &self.context.style;

    Rect {
      top: style.box_data.margin_top.clone(),
      right: style.box_data.margin_right.clone(),
      bottom: style.box_data.margin_bottom.clone(),
      left: style.box_data.margin_left.clone(),
    }
  }

  /// Whether it measures as its inline content, as CSS 2.2 §9.2.1.1's anonymous block would.
  pub(crate) fn measures_as_inline_content(&self) -> bool {
    self.node.as_ref().is_some_and(|node| {
      matches!(node.kind, NodeKind::Text(_))
        || self.context.style.base_data.display == Display::Inline
    })
  }
}
