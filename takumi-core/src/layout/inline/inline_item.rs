//! Blink's [`InlineItem`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/inline_item.cc).

use std::{
  fmt::{self, Debug, Formatter},
  iter::Peekable,
  rc::Rc,
  vec,
};

use icu_properties::props::Script;

use crate::{
  context::BoxStyle,
  fonts::{
    font_fallback_priority::FontFallbackPriority,
    shaping::{run_segmenter::RunSegmenterRange, shape_result::ShapeResult},
  },
  layout::{node::Node, tree::BoxRef},
  style::{ComputedStyle, Direction as TextDirection},
  text::bidi_paragraph::direction_from_level,
};

/// The box an inline item comes from: Blink's `LayoutObject`.
#[derive(Clone, Copy)]
pub(crate) enum LayoutObject<'c> {
  /// A node's text: Blink's `LayoutText`.
  Text(BoxRef<'c>),
  /// An inline box: Blink's `LayoutInline`.
  Inline(BoxRef<'c>),
  /// An atomic inline, a block-in-inline, a float, an out-of-flow box, or a list marker: Blink's
  /// `LayoutBox`.
  Box(BoxRef<'c>),
}

impl<'c> LayoutObject<'c> {
  pub(crate) fn node(self) -> BoxRef<'c> {
    match self {
      Self::Text(node) | Self::Inline(node) | Self::Box(node) => node,
    }
  }

  pub(crate) fn context(self) -> &'c BoxStyle {
    &self.node().get().context
  }

  /// Blink's `Style`.
  pub(crate) fn style(self) -> &'c ComputedStyle {
    &self.node().get().context.style
  }

  /// Blink's `IsBR`.
  pub(crate) fn is_br(self) -> bool {
    matches!(self, Self::Text(node) if node.node.as_ref().is_some_and(Node::is_br))
  }
}

impl Debug for LayoutObject<'_> {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    let kind = match self {
      Self::Text(_) => "Text",
      Self::Inline(_) => "Inline",
      Self::Box(_) => "Box",
    };
    let tag = self
      .node()
      .get()
      .node
      .as_ref()
      .and_then(|node| node.tag_name());

    write!(f, "{kind}({tag:?})")
  }
}

/// Blink's `InlineItemType`, without ruby and initial letters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineItemType {
  Text,
  Control,
  AtomicInline,
  OpenTag,
  CloseTag,
  BlockInInline,
  Floating,
  OutOfFlowPositioned,
  ListMarker,
  BidiControl,
}

/// Blink's `CollapseType`: how white space collapses at the end of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CollapseType {
  #[default]
  NotCollapsible,
  OpaqueToCollapsing,
  Collapsible,
  Collapsed,
}

/// Blink's `TextItemType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TextItemType {
  #[default]
  Normal,
  ForcedLineBreak,
  FlowControl,
  SymbolMarker,
  /// A grapheme cluster the render draws as an image.
  ImageGlyph,
}

/// Blink's `InlineItem`.
#[derive(Debug, Clone)]
pub(crate) struct InlineItem<'c> {
  start_offset: usize,
  end_offset: usize,
  pub(crate) shape_result: Option<Rc<ShapeResult>>,
  pub(crate) layout_object: Option<LayoutObject<'c>>,
  pub(crate) index: usize,
  pub(crate) item_type: InlineItemType,
  pub(crate) text_type: TextItemType,
  pub(crate) end_collapse_type: CollapseType,
  bidi_level: u8,
  /// The script and fallback priority `RunSegmenter` found, for text items.
  pub(crate) segment_data: Option<(Script, FontFallbackPriority)>,
  pub(crate) is_empty_item: bool,
  pub(crate) is_end_collapsible_newline: bool,
  pub(crate) is_generated_for_line_break: bool,
  /// Blink keeps this on `LayoutInline`, shared by its open and close tags.
  pub(crate) should_create_box_fragment: bool,
}

impl<'c> InlineItem<'c> {
  pub(crate) fn new(
    item_type: InlineItemType,
    start: usize,
    end: usize,
    layout_object: Option<LayoutObject<'c>>,
  ) -> Self {
    debug_assert!(end >= start);

    let mut item = Self {
      start_offset: start,
      end_offset: end,
      shape_result: None,
      layout_object,
      index: 0,
      item_type,
      text_type: TextItemType::Normal,
      end_collapse_type: CollapseType::NotCollapsible,
      bidi_level: 0,
      segment_data: None,
      is_empty_item: false,
      is_end_collapsible_newline: false,
      is_generated_for_line_break: false,
      should_create_box_fragment: false,
    };

    item.compute_box_properties();
    item
  }

  /// Blink's `ComputeBoxProperties`.
  fn compute_box_properties(&mut self) {
    debug_assert!(!self.is_empty_item);

    match self.item_type {
      // A block-in-inline's emptiness is known only once it is laid out.
      InlineItemType::Text
      | InlineItemType::AtomicInline
      | InlineItemType::Control
      | InlineItemType::BlockInInline => {}
      InlineItemType::OpenTag => {
        self.is_empty_item = self
          .layout_object
          .is_some_and(|object| inline_box_edges_empty(object.node()).0);
      }
      InlineItemType::CloseTag => {
        self.is_empty_item = self
          .layout_object
          .is_some_and(|object| inline_box_edges_empty(object.node()).1);
      }
      _ => {
        self.is_empty_item = true;
      }
    }
  }

  /// Blink's `IsForcedLineBreak`.
  pub(crate) fn is_forced_line_break(&self) -> bool {
    self.text_type == TextItemType::ForcedLineBreak
  }

  /// Blink's `IsFloatingOrOutOfFlowPositioned`.
  pub(crate) fn is_floating_or_out_of_flow_positioned(&self) -> bool {
    matches!(
      self.item_type,
      InlineItemType::Floating | InlineItemType::OutOfFlowPositioned
    )
  }

  pub(crate) fn is_symbol_marker(&self) -> bool {
    self.text_type == TextItemType::SymbolMarker
  }

  pub(crate) fn is_image_glyph(&self) -> bool {
    self.text_type == TextItemType::ImageGlyph
  }

  pub(crate) fn is_normal_text(&self) -> bool {
    self.text_type == TextItemType::Normal
  }

  pub(crate) fn set_is_image_glyph(&mut self) {
    debug_assert_eq!(self.text_type, TextItemType::Normal);

    self.text_type = TextItemType::ImageGlyph;
  }

  pub(crate) fn set_is_symbol_marker(&mut self) {
    debug_assert!(matches!(
      self.text_type,
      TextItemType::Normal | TextItemType::SymbolMarker
    ));

    self.text_type = TextItemType::SymbolMarker;
  }

  pub(crate) fn start_offset(&self) -> usize {
    self.start_offset
  }

  pub(crate) fn end_offset(&self) -> usize {
    self.end_offset
  }

  pub(crate) fn length(&self) -> usize {
    self.end_offset - self.start_offset
  }

  /// Blink's `Direction`.
  pub(crate) fn direction(&self) -> TextDirection {
    direction_from_level(self.bidi_level)
  }

  pub(crate) fn bidi_level(&self) -> u8 {
    self.bidi_level
  }

  /// Blink's `SetOffset`, dropping the shape result.
  pub(crate) fn set_offset(&mut self, start: usize, end: usize) {
    debug_assert!(end >= start);

    self.start_offset = start;
    self.end_offset = end;
    self.shape_result = None;
  }

  /// Blink's `Split` at `offset`: returns the part before it and keeps the rest, both without a
  /// shape result.
  pub(crate) fn split_before(&mut self, offset: usize) -> Self {
    debug_assert!(offset > self.start_offset);
    debug_assert!(offset < self.end_offset);

    self.shape_result = None;

    let mut head = self.clone();

    head.end_offset = offset;
    self.start_offset = offset;

    head
  }

  /// Blink's `SetEndOffset`, dropping the shape result.
  pub(crate) fn set_end_offset(&mut self, end_offset: usize) {
    debug_assert!(end_offset >= self.start_offset);

    self.end_offset = end_offset;
    self.shape_result = None;
  }

  /// Blink's `Style`, from the layout object.
  pub(crate) fn style(&self) -> Option<&'c ComputedStyle> {
    self.layout_object.map(LayoutObject::style)
  }

  /// Blink's `IsCollapsibleSpaceOnly`.
  pub(crate) fn is_collapsible_space_only(&self) -> bool {
    self.item_type == InlineItemType::Text
      && self.end_collapse_type == CollapseType::Collapsible
      && self.length() == 1
  }

  /// Blink's `CreateRunSegmenterRange`.
  pub(crate) fn create_run_segmenter_range(&self) -> RunSegmenterRange {
    debug_assert_eq!(self.item_type, InlineItemType::Text);

    let (script, font_fallback_priority) = self
      .segment_data
      .unwrap_or((Script::Common, FontFallbackPriority::Text));

    RunSegmenterRange {
      start: self.start_offset,
      end: self.end_offset,
      script,
      font_fallback_priority,
    }
  }

  /// Blink's `EqualsRunSegment`.
  pub(crate) fn equals_run_segment(&self, other: &Self) -> bool {
    self.segment_data == other.segment_data
  }

  /// Blink's `SetBidiLevel`, dropping the shape result when the direction changes.
  pub(crate) fn set_bidi_level(&mut self, level: u8) {
    if (level & 1) != (self.bidi_level & 1) {
      self.shape_result = None;
    }

    self.bidi_level = level;
  }
}

/// Blink's `InlineItems`.
pub(crate) type InlineItems<'c> = Vec<InlineItem<'c>>;

/// Blink's `SetSegmentData`: gives every text item `range`'s script and fallback priority.
pub(crate) fn set_segment_data(range: &RunSegmenterRange, items: &mut InlineItems<'_>) {
  for item in items {
    if item.item_type == InlineItemType::Text {
      item.segment_data = Some((range.script, range.font_fallback_priority));
    }
  }
}

/// Blink's `SetBidiLevel`: moves the items of `source` up to `end_offset` to `items` with bidi
/// `level`, splitting the item `end_offset` falls in.
pub(crate) fn set_bidi_level<'c>(
  source: &mut Peekable<vec::IntoIter<InlineItem<'c>>>,
  items: &mut InlineItems<'c>,
  end_offset: usize,
  level: u8,
  mut num_out_of_flow: usize,
) {
  let set = |item: &mut InlineItem<'c>, num_out_of_flow: &mut usize| {
    item.set_bidi_level(level);

    if *num_out_of_flow != 0 && item.is_floating_or_out_of_flow_positioned() {
      *num_out_of_flow -= 1;
    }
  };

  while let Some(item) = source.peek_mut() {
    set(item, &mut num_out_of_flow);

    if item.end_offset > end_offset {
      items.push(item.split_before(end_offset));

      return;
    }

    let is_last = item.end_offset == end_offset;

    items.extend(source.next());

    if is_last {
      break;
    }
  }

  // Trailing empty close tags and out-of-flow boxes take the level of the item before.
  while let Some(mut item) = source.next_if(|item| {
    item.length() == 0 && (item.item_type == InlineItemType::CloseTag || num_out_of_flow != 0)
  }) {
    set(&mut item, &mut num_out_of_flow);
    items.push(item);
  }

  debug_assert_eq!(num_out_of_flow, 0);
}

/// Blink's `UpdateIndex`.
pub(crate) fn update_index(items: &mut InlineItems<'_>) {
  for (index, item) in items.iter_mut().enumerate() {
    item.index = index;
  }
}

/// Blink's `IsInlineBoxStartEmpty` and `IsInlineBoxEndEmpty`: whether each inline edge of `node`
/// has no border, padding, or margin.
pub(crate) fn inline_box_edges_empty(node: BoxRef<'_>) -> (bool, bool) {
  let direction = node.context.style.inherited_data.direction;
  let border = node.border_px().map(|width| width != 0.0);
  let sides = [border, node.may_have_padding(), node.may_have_margin()]
    .map(|edges| direction.inline_sides(edges.left, edges.right));

  (
    !sides.iter().any(|&(start, _)| start),
    !sides.iter().any(|&(_, end)| end),
  )
}
