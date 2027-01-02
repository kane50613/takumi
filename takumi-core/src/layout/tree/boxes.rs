//! The boxes layout reads, Blink's `LayoutObject` tree as one list in document order.

use std::{
  borrow::Cow,
  iter::{from_fn, once, successors},
  ops::{BitOr, BitOrAssign, Deref, Range},
  rc::Rc,
};

#[cfg(feature = "svg")]
use crate::layout::node::HtmlTag;
use crate::{
  context::BoxStyle,
  geometry::Rect,
  layout::{
    floats_utils::Float as LayoutFloat,
    layout_style::LayoutStyle,
    node::{Node, NodeKind},
    table::TableStructure,
    text_control::TextControlBox,
    widget::default_checkable_size,
  },
  painter::OwnContent,
  style::{Display, Float, Length, WhiteSpaceCollapse},
  timeline::TimedSchedule,
};

#[cfg(test)]
thread_local! {
  /// How often this thread asked a box whether it holds another.
  pub(crate) static HOLDS_ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A box's place in its [`Boxes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BoxId(u32);

impl BoxId {
  /// The box the others are in.
  pub const ROOT: Self = Self(0);

  pub(crate) const fn new(index: usize) -> Self {
    Self(index as u32)
  }
}

impl From<BoxId> for usize {
  fn from(id: BoxId) -> Self {
    id.0 as Self
  }
}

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

/// What is true or false of a box.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct BoxFlags(u16);

impl BoxFlags {
  /// Its content lays out in lines whatever its children are.
  pub(crate) const FORCES_INLINE_LAYOUT: Self = Self(1);
  /// Blink's `IsBlockInInline`: the anonymous block holding block-level children of an inline box.
  pub(crate) const BLOCK_IN_INLINE: Self = Self(1 << 1);
  /// The root element, whose box always establishes an independent formatting context, as Blink's
  /// `CreatesNewFormattingContext` reads `IsDocumentElement`.
  pub(crate) const ROOT_ELEMENT: Self = Self(1 << 2);
  /// A flex or grid item, which does not float whatever its `float`, as Blink's
  /// `IsInsideDisplayIgnoringFloatingChildren` has it.
  pub(crate) const FLEX_OR_GRID_ITEM: Self = Self(1 << 3);
  /// A run of text and no element's box, so a flex or grid container wraps it and the runs beside
  /// it in one anonymous item.
  pub(crate) const TEXT_RUN: Self = Self(1 << 4);
  /// Its layout style was given when it was made, and does not follow from its computed style.
  pub(crate) const OWN_LAYOUT_STYLE: Self = Self(1 << 5);
  /// Text of a `display: contents` element, which opens an inline box of its own style, as Blink's
  /// `CreateInlineWrapperForDisplayContentsIfNeeded` wraps it: a line reads the style of a text
  /// from the box around it.
  pub(crate) const OPENS_INLINE: Self = Self(1 << 6);
  /// An anonymous inline run after an earlier in-flow child, so its first line is not its parent's
  /// first formatted line for `text-indent`.
  pub(crate) const TEXT_INDENT_CONTINUATION: Self = Self(1 << 7);
  /// Its children form an inline formatting context.
  pub(crate) const INLINE_CHILDREN: Self = Self(1 << 8);
  /// Text or an inline span: lines hold its content, and it has no layout of its own.
  pub(crate) const IN_LINES: Self = Self(1 << 9);
  /// An inline formatting context lays it out as an atomic inline, float, list marker, or
  /// block-in-inline.
  pub(crate) const ATOMIC_INLINE: Self = Self(1 << 10);
  /// A child's block size or position resolves a percentage of the box's block size, as the styles
  /// have it before a table adjusts them.
  pub(crate) const HOLDS_PERCENTAGE_BLOCK_SIZE: Self = Self(1 << 11);

  /// The ones set while the tree is built, which do not follow from a box's place in it.
  pub(super) const fn of_construction(self) -> Self {
    Self(self.0 & (Self::INLINE_CHILDREN.0 - 1))
  }

  pub(crate) const fn contains(self, flag: Self) -> bool {
    self.0 & flag.0 == flag.0
  }
}

impl BitOr for BoxFlags {
  type Output = Self;

  fn bitor(self, other: Self) -> Self {
    Self(self.0 | other.0)
  }
}

impl BitOrAssign for BoxFlags {
  fn bitor_assign(&mut self, other: Self) {
    self.0 |= other.0;
  }
}

/// What is fixed about a box once the tree is built.
#[derive(Clone)]
pub struct LayoutBox {
  /// Resolved style and rendering context.
  pub context: BoxStyle,
  /// Source node, absent for anonymous wrappers.
  pub node: Option<Node>,
  /// Who created this box.
  pub origin: NodeOrigin,
  /// Text for an anonymous inline-text wrapper.
  pub anonymous_text_content: Option<String>,
  /// The alternative text of the generated content this box belongs to, read in place of what its
  /// boxes draw, which all share the one string. Empty reads nothing, `None` reads what it draws.
  pub alternative_text: Option<Rc<str>>,
  /// The part it plays in a text control, if any.
  pub(crate) text_control: Option<TextControlBox>,
  pub(crate) flags: BoxFlags,
  /// The rows, cells and borders of a table.
  pub(super) table: Option<Rc<TableStructure>>,
  /// Its style in `Boxes::layout_styles`.
  pub(super) layout_style: u32,
  pub(super) parent: Option<BoxId>,
  /// How many of its parent's children are before it.
  pub(in crate::layout) position: u32,
  /// The box after its subtree.
  pub(super) end: u32,
  /// Its range of `Boxes::layout_children`.
  pub(super) layout_children: Range<u32>,
  /// The box that lays it out: its parent, or the block whose lines hold it.
  pub(super) layout_parent: Option<BoxId>,
  /// The inline box that is the containing block of an out-of-flow box in inline content.
  pub(super) inline_container: Option<BoxId>,
}

/// The boxes of a document, or of a part laid out alone, in document order.
#[derive(Clone)]
pub struct Boxes {
  pub(super) query_exhausted: bool,
  pub(crate) has_text_box_trim: bool,
  pub(super) boxes: Vec<LayoutBox>,
  /// The children each box lays out, in layout order, one range per box.
  pub(super) layout_children: Vec<BoxId>,
  /// The styles boxes lay out with, which equal neighbours share.
  pub(super) layout_styles: Vec<LayoutStyle>,
  /// The box past the root's subtree that holds the background of the root element, or of its
  /// `<body>` when it has none, which paints over the whole canvas.
  pub(super) canvas_background: Option<BoxId>,
  /// Resolved document-clock timed windows of every `data-start` / `data-duration` element.
  pub(super) timed_windows: TimedSchedule,
}

impl Boxes {
  /// Whether the source document contained any timed (`data-start` / `data-duration`) elements.
  #[inline]
  pub fn has_timed_elements(&self) -> bool {
    !self.timed_windows.is_empty()
  }

  /// Resolved document-clock `[start_ms, end_ms)` windows of every timed element in source order.
  #[doc(hidden)]
  #[inline]
  pub fn timed_windows(&self) -> impl Iterator<Item = (u64, Option<u64>)> + '_ {
    self.timed_windows.windows()
  }

  /// The box the others are in.
  pub fn root(&self) -> BoxRef<'_> {
    self.get(BoxId::ROOT)
  }

  /// The box `id` numbers.
  pub fn get(&self, id: BoxId) -> BoxRef<'_> {
    BoxRef { boxes: self, id }
  }

  /// How many boxes the root's subtree has, itself included.
  pub(super) fn len(&self) -> usize {
    self.root().subtree().len()
  }
}

/// A box and the list it is in, through which its relatives are found.
#[derive(Clone, Copy)]
pub struct BoxRef<'r> {
  boxes: &'r Boxes,
  /// Its place in document order.
  pub id: BoxId,
}

impl Deref for BoxRef<'_> {
  type Target = LayoutBox;

  fn deref(&self) -> &LayoutBox {
    self.get()
  }
}

impl PartialEq for BoxRef<'_> {
  fn eq(&self, other: &Self) -> bool {
    std::ptr::eq(self.boxes, other.boxes) && self.id == other.id
  }
}

impl<'r> BoxRef<'r> {
  /// The box itself, borrowed for as long as the list is.
  pub fn get(self) -> &'r LayoutBox {
    &self.boxes.boxes[usize::from(self.id)]
  }

  /// The list it is in.
  pub fn boxes(self) -> &'r Boxes {
    self.boxes
  }

  /// The box holding it.
  pub fn parent(self) -> Option<Self> {
    self.get().parent.map(|id| self.boxes.get(id))
  }

  /// The box that holds the background it gives the canvas, which has no children.
  pub fn canvas_background(self) -> Option<Self> {
    self
      .boxes
      .canvas_background
      .map(|id| self.boxes.get(id))
      .filter(|background| background.parent == Some(self.id))
  }

  /// Its positions in document order, its descendants' after its own.
  pub(crate) fn subtree(self) -> Range<usize> {
    usize::from(self.id)..self.get().end as usize
  }

  /// It and its descendants, in document order.
  pub fn descendants(self) -> impl DoubleEndedIterator<Item = Self> {
    self
      .subtree()
      .map(move |index| self.boxes.get(BoxId::new(index)))
  }

  /// Its children, in document order.
  pub fn children(self) -> impl Iterator<Item = Self> + Clone {
    let first = self
      .has_children()
      .then(|| self.boxes.get(BoxId::new(usize::from(self.id) + 1)));

    successors(first, |child| child.next_sibling())
  }

  /// The child after it of the box holding it.
  pub(crate) fn next_sibling(self) -> Option<Self> {
    let next = self.subtree().end;

    (next < self.parent()?.subtree().end).then(|| self.boxes.get(BoxId::new(next)))
  }

  /// The child before it of the box holding it.
  pub(crate) fn previous_sibling(self) -> Option<Self> {
    let parent = self.parent()?;
    let before = self.boxes.get(BoxId::new(usize::from(self.id) - 1));

    (before != parent)
      .then(|| successors(Some(before), |node| node.parent()))?
      .find(|node| node.parent() == Some(parent))
  }

  /// The boxes around it, innermost first.
  pub fn ancestors(self) -> impl Iterator<Item = Self> {
    successors(self.parent(), |node| node.parent())
  }

  /// The child indices that lead to it from the root.
  pub fn child_path(self) -> Vec<usize> {
    let mut path: Vec<usize> = once(self)
      .chain(self.ancestors())
      .take_while(|node| node.get().parent.is_some())
      .map(|node| node.position as usize)
      .collect();

    path.reverse();
    path
  }

  /// Whether it has a child.
  pub fn has_children(self) -> bool {
    self.subtree().len() > 1
  }

  /// The boxes it lays out, in layout order: its children, or for an inline formatting context the
  /// out-of-flow boxes in its inline content.
  pub(crate) fn layout_children(self) -> &'r [BoxId] {
    let Range { start, end } = self.get().layout_children;

    &self.boxes.layout_children[start as usize..end as usize]
  }

  /// Every box it lays out, in document order: its children, or for an inline formatting context the
  /// atomic and out-of-flow boxes in its inline content. Text or a span lays out none, the block
  /// whose lines hold it does.
  pub(crate) fn laid_out_children(self) -> impl Iterator<Item = Self> {
    let mut next = self.subtree().start + 1;
    let end = if self.flags.contains(BoxFlags::IN_LINES) {
      next
    } else {
      self.subtree().end
    };

    from_fn(move || {
      while next < end {
        let child = self.boxes.get(BoxId::new(next));

        if child.flags.contains(BoxFlags::IN_LINES) {
          next += 1;
        } else {
          next = child.subtree().end;
          return Some(child);
        }
      }
      None
    })
  }

  /// The style it lays out with.
  pub(crate) fn layout_style(self) -> &'r LayoutStyle {
    &self.boxes.layout_styles[self.get().layout_style as usize]
  }

  pub(in crate::layout) fn table(self) -> Option<&'r Rc<TableStructure>> {
    self.get().table.as_ref()
  }

  /// The box that lays it out.
  pub(crate) fn layout_parent(self) -> Option<Self> {
    self.get().layout_parent.map(|id| self.boxes.get(id))
  }

  /// The inline box that is the containing block of this out-of-flow box, if one is.
  pub(crate) fn inline_container(self) -> Option<Self> {
    self.get().inline_container.map(|id| self.boxes.get(id))
  }

  /// Whether the box `id` is it or in it.
  pub(crate) fn contains(self, id: BoxId) -> bool {
    self.subtree().contains(&usize::from(id))
  }

  /// Whether the box `id` is in it, and not the box itself.
  pub(crate) fn holds(self, id: BoxId) -> bool {
    #[cfg(test)]
    HOLDS_ASKED.set(HOLDS_ASKED.get() + 1);

    self.id != id && self.contains(id)
  }

  /// Its child at `position`.
  #[cfg(test)]
  pub(crate) fn child(self, position: usize) -> Self {
    self.children().nth(position).expect("a child")
  }

  /// The boxes from `id` in its subtree up to this one, both included.
  pub fn box_path_up(self, id: BoxId) -> impl Iterator<Item = Self> {
    successors(self.contains(id).then(|| self.boxes.get(id)), move |node| {
      (node.id != self.id).then(|| node.parent()).flatten()
    })
  }

  /// The inline boxes enclosing the box `id` in its subtree, itself included, innermost first.
  pub(crate) fn inline_ancestors_up(self, id: BoxId) -> impl Iterator<Item = Self> {
    self
      .box_path_up(id)
      .take_while(move |node| node.id != self.id)
      .filter(|node| node.opens_inline())
  }

  pub(crate) fn inline_layer(self, id: BoxId) -> Option<BoxId> {
    self
      .inline_ancestors_up(id)
      .find(|node| node.context.style.paints_inline_layer())
      .map(|node| node.id)
  }

  /// Whether its children form an inline formatting context.
  pub fn should_create_inline_layout(self) -> bool {
    self.flags.contains(BoxFlags::INLINE_CHILDREN)
  }

  /// The generated `::marker` box, its first child as Blink's `::marker` pseudo-element is.
  pub(crate) fn marker(self) -> Option<Self> {
    self
      .children()
      .next()
      .filter(|child| child.origin == NodeOrigin::Marker)
  }

  /// Its children after the marker, which its own text comes between.
  pub(crate) fn children_after_marker(self) -> impl Iterator<Item = Self> + Clone {
    self.children().skip(usize::from(self.marker().is_some()))
  }

  /// Whether any direct child is an anonymous text item.
  pub fn has_anonymous_text_item_child(self) -> bool {
    self.children().any(|child| child.is_anonymous_text_item())
  }

  /// Whether it has inline content of its own to lay out.
  pub(crate) fn has_own_inline_content(self) -> bool {
    OwnContent::of(self).has_inline_content_for_size(self.context.font_size())
  }
}

impl LayoutBox {
  /// Blink's `HasDescendantThatDependsOnPercentageBlockSize`.
  pub(crate) fn has_descendant_that_depends_on_percentage_block_size(&self) -> bool {
    self.flags.contains(BoxFlags::HOLDS_PERCENTAGE_BLOCK_SIZE)
  }

  /// Blink's `DependsOnPercentageBlockSize` of the box's fragment laid out with `style`: its block
  /// size resolves a percentage, or the content of an inline or anonymous box does.
  pub(crate) fn depends_on_percentage_block_size(&self, style: &LayoutStyle) -> bool {
    let holds = self.has_descendant_that_depends_on_percentage_block_size();

    if self.is_inline_span() {
      return holds;
    }

    style.size.height.may_have_percent_dependence()
      || style.min_size.height.may_have_percent_dependence()
      || style.max_size.height.may_have_percent_dependence()
      || (self.origin == NodeOrigin::Anonymous && holds)
  }

  /// The style it lays out with, its lengths resolved against `sizing`: `own` when it has one,
  /// otherwise its computed style.
  pub(super) fn layout_style_in(&self, own: Option<&LayoutStyle>, zoom: f32) -> LayoutStyle {
    let mut style = match own {
      Some(style) => LayoutStyle {
        is_replaced: self.is_replaced(),
        ..style.clone()
      },
      None => LayoutStyle::from_computed(&self.context.style, zoom, self.is_replaced()),
    };

    style.ignores_overflow_for_inline_block_baseline =
      matches!(self.text_control, Some(TextControlBox::InnerEditor(_)));
    style.takes_border_box_baseline = default_checkable_size(&self.context).is_some();
    if self.flags.contains(BoxFlags::FLEX_OR_GRID_ITEM) {
      style.float = LayoutFloat::None;
    }
    style
  }

  /// A box of its own, not yet in a list.
  pub(crate) fn new(context: BoxStyle, origin: NodeOrigin, node: Option<Node>) -> Self {
    Self {
      context,
      node,
      origin,
      anonymous_text_content: None,
      alternative_text: None,
      text_control: None,
      flags: BoxFlags::default(),
      table: None,
      layout_style: 0,
      parent: None,
      position: 0,
      end: 0,
      layout_children: 0..0,
      layout_parent: None,
      inline_container: None,
    }
  }

  pub(super) fn is_replaced(&self) -> bool {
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

  pub(super) fn is_br(&self) -> bool {
    self.node.as_ref().is_some_and(Node::is_br)
  }

  pub(super) fn is_anonymous_text_item(&self) -> bool {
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

  /// Whether its children form an inline formatting context, by its display and by `children`.
  pub(super) fn lays_out_inline<'c>(
    &self,
    mut children: impl Iterator<Item = &'c Self> + Clone,
  ) -> bool {
    self.flags.contains(BoxFlags::FORCES_INLINE_LAYOUT)
      || (matches!(
        self.context.style.base_data.display,
        Display::Block
          | Display::FlowRoot
          | Display::InlineBlock
          | Display::ListItem
          | Display::TableCell
          | Display::TableCaption
      ) && {
        // `all` first: it stops at a block child, so a block container answers at once.
        children
          .clone()
          .all(Self::participates_in_inline_formatting_context)
          && children.any(Self::participates_in_inflow_inline_formatting_context)
      })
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

  /// The padding, its percentages of `containing_block_width`.
  pub(crate) fn padding_px(&self, containing_block_width: f32) -> Rect<f32> {
    self
      .padding()
      // Blink's `MinimumValueForLength`.
      .map(|length| {
        length
          .used_px(self.context.zoom(), containing_block_width)
          .max(0.0)
      })
  }

  /// Used border widths in pixels.
  pub(crate) fn border_px(&self) -> Rect<f32> {
    let style = &self.context.style;

    Rect {
      top: &style.box_data.border_top_width,
      right: &style.box_data.border_right_width,
      bottom: &style.box_data.border_bottom_width,
      left: &style.box_data.border_left_width,
    }
    .map(|width| width.to_used_px(self.context.zoom()))
  }

  /// The margins, their percentages of `containing_block_width`.
  pub(in crate::layout) fn margin_px(&self, containing_block_width: f32) -> Rect<f32> {
    self
      .margin()
      .map(|length| length.used_px(self.context.zoom(), containing_block_width))
  }

  /// The sides Blink's `MayHavePadding` finds a padding on.
  pub(in crate::layout) fn may_have_padding(&self) -> Rect<bool> {
    self.padding().map(Length::may_be_nonzero)
  }

  /// The sides Blink's `MayHaveMargin` finds a margin on.
  pub(in crate::layout) fn may_have_margin(&self) -> Rect<bool> {
    self.margin().map(Length::may_be_nonzero)
  }

  /// The specified padding.
  fn padding(&self) -> Rect<&Length> {
    let style = &self.context.style;

    Rect {
      top: &style.box_data.padding_top,
      right: &style.box_data.padding_right,
      bottom: &style.box_data.padding_bottom,
      left: &style.box_data.padding_left,
    }
  }

  /// The specified margins.
  pub(super) fn margin(&self) -> Rect<&Length> {
    let style = &self.context.style;

    Rect {
      top: &style.box_data.margin_top,
      right: &style.box_data.margin_right,
      bottom: &style.box_data.margin_bottom,
      left: &style.box_data.margin_left,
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
