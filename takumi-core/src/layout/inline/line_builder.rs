//! Places the items of a broken line: against the baseline first, then along the line.
//!
//! The leaves of a line (texts, atomic boxes, floats) are one list in logical order, and each names
//! the innermost inline box around it. Bidi orders the leaves, and a box covers the neighbouring
//! leaves inside it, so nothing has to follow a box while its content moves.

use std::{iter::successors, mem, ops::Range, ptr, rc::Rc};

use smallvec::SmallVec;

use super::{
  inline_box_state::{
    InlineBoxState, LineSpan, PendingBox, TextLineHeight, computed_line_height_as_fixed,
  },
  inline_item::{InlineItem, InlineItemType, LayoutObject},
  inline_item_result::{
    HyphenResult, InlineItemResult, LayoutResult, LineBoxStrut, find_text_scale,
  },
  inline_item_text_index::InlineItemTextIndex,
  line_info::LineInfo,
  text_fit_scale::TextFitScale,
};
use crate::{
  context::BoxStyle,
  fonts::{
    font::Font,
    font_height::{FontHeight, calculate_leading_space},
    shaping::shape_result::ShapeResult,
  },
  layout::{
    constraint_space::ConstraintSpace,
    floats_utils::PositionedFloat,
    layout_result::LayoutResult as BoxLayoutResult,
    logical_rect::{LogicalOffset, LogicalSize},
    tree::BoxRef,
  },
  layout_unit::LayoutUnit,
  style::{
    Direction as TextDirection, TextFitMode, TextFitTarget, VerticalAlign, VerticalAlignKeyword,
  },
  text::bidi_paragraph::BidiParagraph,
};

pub(crate) struct LineText<'a, 'c> {
  pub(crate) item: Option<&'a InlineItem<'c>>,
  pub(crate) object: Option<LayoutObject<'c>>,
  pub(crate) shape_result: Option<Rc<ShapeResult>>,
  pub(crate) text_fit_scale: Option<TextFitScale>,
  pub(crate) range: Range<usize>,
  pub(crate) generated: Option<Rc<str>>,
  pub(crate) line_height: TextLineHeight,
}

impl LineText<'_, '_> {
  pub(crate) fn slice<'t>(&'t self, paragraph: &'t str) -> &'t str {
    &self.generated.as_deref().unwrap_or(paragraph)[self.range.clone()]
  }
  pub(crate) fn scale(&self) -> f32 {
    self.text_fit_scale.as_ref().map_or(1.0, |fit| fit.scale)
  }
  pub(crate) fn font(&self, object: LayoutObject<'_>) -> Rc<Font> {
    self
      .text_fit_scale
      .as_ref()
      .and_then(|fit| fit.font.clone())
      .unwrap_or_else(|| object.context().inline_font())
  }
}

pub(crate) struct SpanBox<'c> {
  pub(crate) node: BoxRef<'c>,
  pub(crate) size: LogicalSize,
  pub(crate) line_over_edge: LayoutUnit,
  pub(crate) has_line_left_edge: bool,
  pub(crate) has_line_right_edge: bool,
  pub(crate) has_visible_start: bool,
  pub(crate) is_opaque: bool,
  pub(crate) descendants: usize,
}

pub(crate) enum LineEntryKind<'a, 'c> {
  Text(LineText<'a, 'c>),
  Atomic {
    node: BoxRef<'c>,
    layout_result: LayoutResult,
  },
  Block {
    node: BoxRef<'c>,
    layout_result: LayoutResult,
    result: Rc<BoxLayoutResult>,
  },
  Float {
    node: BoxRef<'c>,
    positioned_float: PositionedFloat,
  },
  UnpositionedFloat {
    node: BoxRef<'c>,
    start: InlineItemTextIndex,
  },
  OutOfFlow {
    node: BoxRef<'c>,
    container_direction: TextDirection,
  },
  BidiControl,
  Box(SpanBox<'c>),
}

pub(crate) struct LineEntry<'a, 'c> {
  pub(crate) content: LineEntryKind<'a, 'c>,
  pub(crate) offset: LogicalOffset,
  pub(crate) inline_size: LayoutUnit,
  pub(super) parent: Option<usize>,
  pub(crate) bidi_level: u8,
  pub(crate) is_hidden: bool,
}

impl<'a, 'c> LineEntry<'a, 'c> {
  pub(crate) fn new(content: LineEntryKind<'a, 'c>) -> Self {
    Self::at(LogicalOffset::default(), LayoutUnit::ZERO, content)
  }
  pub(crate) fn at(
    offset: LogicalOffset,
    inline_size: LayoutUnit,
    content: LineEntryKind<'a, 'c>,
  ) -> Self {
    Self {
      content,
      offset,
      inline_size,
      parent: None,
      bidi_level: 0,
      is_hidden: false,
    }
  }
  pub(crate) fn text(&self) -> Option<&LineText<'a, 'c>> {
    match &self.content {
      LineEntryKind::Text(text) => Some(text),
      _ => None,
    }
  }
  pub(crate) fn inline_box(&self) -> Option<&SpanBox<'c>> {
    match &self.content {
      LineEntryKind::Box(fragment) => Some(fragment),
      _ => None,
    }
  }
  pub(crate) fn is_in_flow(&self) -> bool {
    match &self.content {
      LineEntryKind::Text(text) => text.item.is_some(),
      LineEntryKind::Atomic { .. } | LineEntryKind::Block { .. } => true,
      LineEntryKind::Box(fragment) => fragment.descendants == 0,
      _ => false,
    }
  }
}

pub(crate) fn apply_relative_positions(items: &mut [LineEntry<'_, '_>], space: &ConstraintSpace) {
  for index in 0..items.len() {
    let (node, descendants) = match &items[index].content {
      LineEntryKind::Box(fragment) => (fragment.node, fragment.descendants),
      LineEntryKind::Atomic { node, .. } | LineEntryKind::Float { node, .. } => (*node, 0),
      _ => continue,
    };
    if node.context.style.base_data.position.is_relative() {
      let offset = space.compute_relative_offset_for_inline(node);
      for item in &mut items[index..=index + descendants] {
        item.offset += offset;
      }
    }
  }
}

/// One end of a box on a line.
#[derive(Clone, Copy, Default)]
struct BoxEdge {
  is_present: bool,
  margin: LayoutUnit,
  /// The margin, border and padding.
  size: LayoutUnit,
}

impl BoxEdge {
  fn new(is_present: bool, margin: LayoutUnit, border: LayoutUnit, padding: LayoutUnit) -> Self {
    if !is_present {
      return Self::default();
    }

    Self {
      is_present,
      margin,
      size: margin + border + padding,
    }
  }
}

/// An inline box with content on the line.
struct LineBox<'c> {
  node: BoxRef<'c>,
  parent: Option<usize>,
  block_offset: LayoutUnit,
  block_size: LayoutUnit,
  padding: LineBoxStrut,
  line_over_edge: LayoutUnit,
  left: BoxEdge,
  right: BoxEdge,
  is_closed: bool,
  /// Whether it starts on this line with an edge that takes room.
  has_visible_start: bool,
  /// Whether one of its parts is placed already.
  is_placed: bool,
  leaves_to_place: usize,
}

pub(crate) struct LineBuilder<'s, 'a, 'c> {
  constraint_space: &'s ConstraintSpace,
  line_info: &'s LineInfo<'a, 'c>,
  /// The root of the line and the boxes that are open, which the next line goes on with.
  open: &'s mut Vec<InlineBoxState<'c>>,
  scales_line_height: bool,
  leaves: Vec<LineEntry<'a, 'c>>,
  boxes: Vec<LineBox<'c>>,
  /// Set once a block gives the line its height.
  has_block_in_inline: bool,
}

impl<'s, 'a, 'c> LineBuilder<'s, 'a, 'c> {
  pub(crate) fn new(
    constraint_space: &'s ConstraintSpace,
    line_info: &'s LineInfo<'a, 'c>,
    open: &'s mut Vec<InlineBoxState<'c>>,
    scales_line_height: bool,
  ) -> Self {
    let mut builder = Self {
      constraint_space,
      line_info,
      open,
      scales_line_height,
      leaves: Vec::with_capacity(line_info.results.len()),
      boxes: Vec::new(),
      has_block_in_inline: false,
    };

    builder.start_line();
    builder
  }

  /// Opens the boxes that are open before `end_item_index`.
  pub(crate) fn open_boxes_before(mut self, end_item_index: usize) {
    let items = self
      .line_info
      .items_data
      .open_tag_items_before(end_item_index);
    let count = items.len();

    for (index, item) in items.into_iter().enumerate() {
      let mut item_result = InlineItemResult::new(item, item.start_offset()..item.end_offset());

      item_result.compute_open_tag(self.constraint_space.percentage_basis());

      let scale = find_text_scale(
        self.scales_line_height,
        &self.line_info.results,
        0,
        count - index - 1,
      );

      self.open_box(item, &item_result, &scale);
    }
  }

  /// Places the line's items, the first of them at `position`.
  pub(crate) fn place(
    mut self,
    position: LayoutUnit,
  ) -> (Vec<LineEntry<'a, 'c>>, LayoutUnit, bool, bool) {
    for (index, item_result) in self.line_info.results.iter().enumerate() {
      self.place_result(index, item_result);
    }

    for index in (0..self.open.len()).rev() {
      let state = &mut self.open[index];

      state.has_end_edge |= state.clones_edges();
      self.end_box(index);
    }

    let has = |wanted: fn(&LineEntryKind<'a, 'c>) -> bool| {
      self.leaves.iter().any(|leaf| wanted(&leaf.content))
    };
    let has_out_of_flow = has(|content| matches!(content, LineEntryKind::OutOfFlow { .. }));
    let has_floats = has(|content| {
      matches!(
        content,
        LineEntryKind::Float { .. } | LineEntryKind::UnpositionedFloat { .. }
      )
    });

    if self.line_info.items_data.is_bidi_enabled {
      reorder(&mut self.leaves, self.line_info.base_direction);
    }

    let (items, inline_size) = place_along_line(
      self.leaves,
      self.boxes,
      position,
      self.line_info.is_block_in_inline,
    );

    (items, inline_size, has_out_of_flow, has_floats)
  }

  fn position(&self) -> LineSpan {
    LineSpan {
      leaf: self.leaves.len(),
      line_box: self.boxes.len(),
    }
  }

  fn current(&mut self) -> &mut InlineBoxState<'c> {
    let last = self.open.len() - 1;

    &mut self.open[last]
  }

  fn start_line(&mut self) {
    let style = self.line_info.line_style;
    let scale = TextFitScale {
      scale: self.line_info.text_fit_scale,
      font: None,
    };
    let is_first_line = self.open.is_empty();

    if is_first_line {
      self.open.push(InlineBoxState::new(style));
    }

    for index in 0..self.open.len() {
      self.enter_box(index, &scale, false);
      self.open[index].restart();
    }

    let text_fit = style.style.misc_inherited1_data.text_fit;
    let root = &mut self.open[0];

    if is_first_line
      || !ptr::eq(root.style, style)
      || (text_fit.mode != TextFitMode::None && text_fit.target != TextFitTarget::Consistent)
    {
      root.reset_style(style);
      root.text_fit_scale = scale.total_scale(&root.font);
      root.compute_text_metrics(Some(&scale));
    }
  }

  /// Starts the part of an open box that is on this line.
  fn enter_box(&mut self, index: usize, scale: &TextFitScale, has_visible_start: bool) {
    let parent = index
      .checked_sub(1)
      .and_then(|parent| self.open[parent].line_box);
    let start = self.position();
    let state = &mut self.open[index];

    state.start = start;
    state.line_box = parent;

    let Some(node) = state.node else {
      return;
    };
    let (block_offset, block_size) = if self.line_info.is_empty_line {
      (LayoutUnit::ZERO, LayoutUnit::ZERO)
    } else {
      state.block_extent(scale)
    };

    state.line_box = Some(self.boxes.len());
    self.boxes.push(LineBox {
      node,
      parent,
      block_offset,
      block_size,
      padding: state.padding,
      line_over_edge: state.borders.line_over + state.padding.line_over,
      left: BoxEdge::default(),
      right: BoxEdge::default(),
      is_closed: false,
      has_visible_start,
      is_placed: false,
      leaves_to_place: 0,
    });
  }

  fn push_state(
    &mut self,
    node: Option<BoxRef<'c>>,
    style: &'c BoxStyle,
    item_result: &InlineItemResult<'a, 'c>,
  ) {
    let text_fit_scale = self.current().text_fit_scale;

    self.open.push(InlineBoxState {
      node,
      has_start_edge: true,
      margins: item_result.margins,
      borders: item_result.borders,
      padding: item_result.padding,
      text_fit_scale,
      ..InlineBoxState::new(style)
    });
  }

  fn open_box(
    &mut self,
    item: &InlineItem<'c>,
    item_result: &InlineItemResult<'a, 'c>,
    scale: &TextFitScale,
  ) {
    let Some(object) = item.layout_object else {
      return;
    };
    let node = item.should_create_box_fragment.then(|| object.node());

    self.push_state(node, object.context(), item_result);

    let state = self.current();

    state.text_fit_scale = scale.total_scale(&state.font);
    self.enter_box(self.open.len() - 1, scale, !item.is_empty_item);
    self.current().compute_text_metrics(Some(scale));
  }

  fn close_box(&mut self) {
    self.current().has_end_edge = true;
    self.end_box(self.open.len() - 1);
    self.open.pop();
  }

  fn add_leaf(&mut self, leaf: LineEntry<'a, 'c>, bidi_level: u8) {
    let parent = self.current().line_box;

    self.leaves.push(LineEntry {
      parent,
      bidi_level,
      ..leaf
    });
  }

  fn add_text(
    &mut self,
    item: &'a InlineItem<'c>,
    item_result: &InlineItemResult<'a, 'c>,
    inline_size: LayoutUnit,
    generated: Option<(Rc<ShapeResult>, String)>,
  ) {
    let base_level = self.line_info.base_direction.bidi_level();
    let bidi_level = if generated.is_none() && item_result.has_only_bidi_trailing_spaces {
      base_level
    } else {
      item.bidi_level()
    };
    let (shape_result, range, generated) = match generated {
      Some((shape_result, text)) => {
        let range = shape_result.range.clone();

        (Some(shape_result), range, Some(Rc::from(text)))
      }
      None => (
        item_result.shape_result.clone(),
        item_result.text_offset.clone(),
        None,
      ),
    };
    let state = self.current();
    let leaf = LineEntry::at(
      LogicalOffset::new(LayoutUnit::ZERO, state.text_top),
      inline_size,
      LineEntryKind::Text(LineText {
        item: Some(item),
        object: item.layout_object,
        shape_result,
        text_fit_scale: item_result.text_fit_scale.clone(),
        range,
        generated,
        line_height: state.text_line_height(),
      }),
    );

    self.add_leaf(leaf, bidi_level);
  }

  fn place_result(&mut self, index: usize, item_result: &InlineItemResult<'a, 'c>) {
    let item = item_result.item;

    match item.item_type {
      InlineItemType::Text => self.place_text(item, item_result),
      InlineItemType::Control => {
        if !item.is_generated_for_line_break && item_result.length() != 0 {
          self.add_text(item, item_result, item_result.inline_size, None);
        }
      }
      InlineItemType::OpenTag => {
        let scale = find_text_scale(
          self.scales_line_height,
          &self.line_info.results,
          index + 1,
          0,
        );

        self.open_box(item, item_result, &scale);
      }
      InlineItemType::CloseTag => {
        if item.layout_object.is_some() {
          self.close_box();
        }
      }
      InlineItemType::AtomicInline => self.place_atomic_inline(item, item_result),
      InlineItemType::BlockInInline => self.place_block_in_inline(item, item_result),
      InlineItemType::ListMarker => {}
      InlineItemType::OutOfFlowPositioned => {
        if let Some(object) = item.layout_object {
          let is_inline_level = item
            .style()
            .is_some_and(|style| style.original_display.is_inline_level());
          let container_direction = if is_inline_level {
            item.direction()
          } else {
            self.constraint_space.direction
          };

          self.add_leaf(
            LineEntry::new(LineEntryKind::OutOfFlow {
              node: object.node(),
              container_direction,
            }),
            item.bidi_level(),
          );
        }
      }
      InlineItemType::Floating => self.place_float(item, item_result),
      InlineItemType::BidiControl => {
        self.add_leaf(
          LineEntry::new(LineEntryKind::BidiControl),
          item.bidi_level(),
        );
      }
    }
  }

  fn place_text(&mut self, item: &'a InlineItem<'c>, item_result: &InlineItemResult<'a, 'c>) {
    if item_result.length() == 0 {
      return;
    }
    let Some(shape_result) = &item_result.shape_result else {
      return;
    };
    let scale = item_result
      .text_fit_scale
      .as_ref()
      .map_or(1.0, |fit| fit.scale);
    let state = self.current();

    if state.include_used_fonts {
      state.accumulate_used_fonts(shape_result.run_fonts(), scale);
    }

    let hyphen = item_result
      .hyphen
      .as_ref()
      .filter(|_| item_result.is_hyphenated);
    let hyphen_size = hyphen.map_or(LayoutUnit::ZERO, HyphenResult::inline_size);
    let text_size = (item_result.inline_size - hyphen_size).to_float() * scale;

    self.add_text(item, item_result, LayoutUnit::from_float(text_size), None);

    if let Some(hyphen) = hyphen {
      let mut inline_size = hyphen_size;

      if item_result.text_fit_scale.is_some() {
        inline_size *= scale;
      }

      let shape_result = Rc::clone(&hyphen.shape_result);

      self.add_text(
        item,
        item_result,
        inline_size,
        Some((shape_result, hyphen.text.clone())),
      );
    }
  }

  fn place_atomic_inline(
    &mut self,
    item: &'a InlineItem<'c>,
    item_result: &InlineItemResult<'a, 'c>,
  ) {
    let Some(object) = item.layout_object else {
      return;
    };

    self.push_state(None, object.context(), item_result);

    let index = self.open.len() - 1;

    self.enter_box(index, &TextFitScale::default(), false);

    if let Some(layout_result) = item_result.layout_result {
      let margins = &item_result.margins;
      let metrics = layout_result.baseline_metrics(margins);

      self.open[index].metrics.unite(&metrics);
      self.add_leaf(
        LineEntry::at(
          LogicalOffset::new(
            margins.inline_start + item_result.spacing_before,
            margins.line_over - metrics.ascent,
          ),
          item_result.inline_size,
          LineEntryKind::Atomic {
            node: object.node(),
            layout_result,
          },
        ),
        item.bidi_level(),
      );
    }

    self.close_box();
  }

  fn place_block_in_inline(
    &mut self,
    item: &'a InlineItem<'c>,
    item_result: &InlineItemResult<'a, 'c>,
  ) {
    debug_assert!(self.line_info.is_block_in_inline);

    let (Some(object), Some(layout_result), Some(result)) = (
      item.layout_object,
      item_result.layout_result,
      item_result.block_in_inline_result.clone(),
    ) else {
      return;
    };

    if item_result.should_create_line_box {
      let metrics = layout_result.baseline_metrics(&LineBoxStrut::default());

      self.has_block_in_inline = true;

      for state in &mut *self.open {
        state.metrics = metrics;
      }

      for line_box in &mut self.boxes {
        line_box.block_offset = LayoutUnit::ZERO;
        line_box.block_size = metrics.line_height();
      }
    }

    self.add_leaf(
      LineEntry {
        inline_size: item_result.inline_size,
        ..LineEntry::new(LineEntryKind::Block {
          node: object.node(),
          layout_result,
          result,
        })
      },
      item.bidi_level(),
    );
  }

  fn place_float(&mut self, item: &'a InlineItem<'c>, item_result: &InlineItemResult<'a, 'c>) {
    let Some(node) = item.layout_object.map(LayoutObject::node) else {
      return;
    };
    let content = match &item_result.positioned_float {
      Some(positioned_float) if positioned_float.is_pushed_to_next_page() => return,
      Some(positioned_float) => LineEntryKind::Float {
        node,
        positioned_float: positioned_float.clone(),
      },
      None => LineEntryKind::UnpositionedFloat {
        node,
        start: item_result.start(),
      },
    };

    self.add_leaf(LineEntry::new(content), item.bidi_level());
  }

  /// Ends the box at `index` on this line: fixes its edges, and aligns it in its parent.
  fn end_box(&mut self, index: usize) {
    if self.open[index].node.is_some() {
      self.close_edges(index);
    }

    if self.align_box(index)
      && let Some(parent) = index.checked_sub(1)
    {
      let metrics = self.open[index].metrics;

      self.open[parent].metrics.unite(&metrics);
    }
  }

  fn close_edges(&mut self, index: usize) {
    let state = &self.open[index];
    let mut left = BoxEdge::new(
      state.has_start_edge,
      state.margins.inline_start,
      state.borders.inline_start,
      state.padding.inline_start,
    );
    let mut right = BoxEdge::new(
      state.has_end_edge,
      state.margins.inline_end,
      state.borders.inline_end,
      state.padding.inline_end,
    );

    if state.style.style.inherited_data.direction == TextDirection::Rtl {
      mem::swap(&mut left, &mut right);
    }

    let Some(line_box) = state.line_box else {
      return;
    };

    if self.leaves.len() > state.start.leaf {
      let line_box = &mut self.boxes[line_box];

      line_box.left = left;
      line_box.right = right;
      line_box.is_closed = true;
      return;
    }

    // A box without content is a leaf of its parent.
    let line_over_edge = state.borders.line_over + state.padding.line_over;

    debug_assert_eq!(line_box + 1, self.boxes.len());

    let Some(line_box) = self.boxes.pop() else {
      return;
    };
    let inline_size = left.size + right.size;

    self.leaves.push(LineEntry {
      offset: LogicalOffset::new(left.margin, line_box.block_offset),
      inline_size,
      parent: line_box.parent,
      ..LineEntry::new(LineEntryKind::Box(SpanBox {
        node: line_box.node,
        size: LogicalSize::new(
          (inline_size - left.margin - right.margin).clamp_negative_to_zero(),
          line_box.block_size,
        ),
        line_over_edge,
        has_line_left_edge: left.is_present,
        has_line_right_edge: right.is_present,
        has_visible_start: line_box.has_visible_start,
        is_opaque: false,
        descendants: 0,
      }))
    });
  }

  fn move_in_block_direction(&mut self, delta: LayoutUnit, start: LineSpan, end: LineSpan) {
    for leaf in &mut self.leaves[start.leaf..end.leaf] {
      leaf.offset.block_offset += delta;
    }

    for line_box in &mut self.boxes[start.line_box..end.line_box] {
      line_box.block_offset += delta;
    }
  }

  /// Applies `vertical-align` to the box at `index`, and to the boxes that waited for its height.
  /// Returns whether its own place is known.
  fn align_box(&mut self, index: usize) -> bool {
    if self.has_block_in_inline {
      return true;
    }

    self.align_pending(index);

    let end = self.position();
    let state = &self.open[index];
    let is_empty = state.start.leaf == end.leaf && state.start.line_box == end.line_box;
    let vertical_align = &state.style.style.base_data.vertical_align;

    if is_empty || index == 0 || *vertical_align == VerticalAlign::default() {
      return true;
    }

    let parent = &self.open[index - 1];
    let shift = match vertical_align {
      VerticalAlign::Keyword(VerticalAlignKeyword::Sub) => parent.sub_shift(),
      VerticalAlign::Keyword(VerticalAlignKeyword::Super) => parent.super_shift(),
      VerticalAlign::Keyword(VerticalAlignKeyword::Middle) => {
        (state.metrics.ascent - state.metrics.descent) / 2 - parent.half_x_height()
      }
      VerticalAlign::Length(length) => {
        let line_height = state.aligned_line_height(length.has_percentage());

        -length.value_for(state.style.zoom(), line_height)
      }
      VerticalAlign::Keyword(keyword) => {
        // `top` and `bottom` wait for the line, or for the nearest box that does the same.
        let waits_for = if is_top_or_bottom(vertical_align) {
          (1..index)
            .rev()
            .find(|&ancestor| {
              is_top_or_bottom(&self.open[ancestor].style.style.base_data.vertical_align)
            })
            .unwrap_or(0)
        } else {
          index - 1
        };
        let pending = PendingBox {
          start: state.start,
          end,
          metrics: state.metrics,
          vertical_align: *keyword,
        };

        self.open[waits_for].pending.push(pending);
        return false;
      }
    };
    let state = &mut self.open[index];

    if !state.metrics.is_empty() {
      state.metrics.move_by(shift);
    }

    let start = state.start;

    self.move_in_block_direction(shift, start, end);
    true
  }

  fn align_pending(&mut self, index: usize) {
    let mut pending = mem::take(&mut self.open[index].pending);

    for child in &mut pending {
      if child.metrics.is_empty() {
        child.metrics = FontHeight::default();
      }

      let state = &self.open[index];
      let shift = match child.vertical_align {
        VerticalAlignKeyword::TextTop => child.metrics.ascent + state.aligned_text_top(),
        VerticalAlignKeyword::TextBottom => state
          .font
          .primary_font_metrics()
          .map_or(LayoutUnit::ZERO, |metrics| {
            metrics.float_font_height().descent - child.metrics.descent
          }),
        _ => continue,
      };

      self.align_child(index, child, shift);
    }

    pending.retain(|child| {
      matches!(
        child.vertical_align,
        VerticalAlignKeyword::Top | VerticalAlignKeyword::Bottom
      )
    });

    if pending.is_empty() {
      return;
    }

    let max = self.height_with(index, &pending);

    for child in &mut pending {
      let shift = if child.vertical_align == VerticalAlignKeyword::Top {
        child.metrics.ascent - max.ascent
      } else {
        max.descent - child.metrics.descent
      };

      self.align_child(index, child, shift);
    }
  }

  fn align_child(&mut self, index: usize, child: &mut PendingBox, shift: LayoutUnit) {
    child.metrics.move_by(shift);
    self.open[index].metrics.unite(&child.metrics);
    self.move_in_block_direction(shift, child.start, child.end);
  }

  /// The height the box at `index` needs for boxes at its top and bottom.
  fn height_with(&self, index: usize, pending: &[PendingBox]) -> FontHeight {
    let mut metrics = self.open[index].metrics;

    for line_box in self.boxes.iter().filter(|line_box| line_box.is_closed) {
      let context = &line_box.node.context;

      if is_top_or_bottom(&context.style.base_data.vertical_align) {
        continue;
      }

      let ascent = -line_box.block_offset;
      let mut box_metrics = FontHeight::new(ascent, line_box.block_size - ascent);

      box_metrics.ascent -= line_box.padding.line_over;
      box_metrics.descent -= line_box.padding.line_under;

      let line_height = computed_line_height_as_fixed(context, &context.inline_font());

      box_metrics.add_leading(calculate_leading_space(line_height, &box_metrics));
      metrics.unite(&box_metrics);
    }

    if metrics.is_empty() {
      metrics = FontHeight::default();
    }

    let mut max = metrics;

    for child in pending {
      let line_height = child.metrics.line_height();

      if line_height > max.line_height() {
        max = if child.vertical_align == VerticalAlignKeyword::Top {
          FontHeight::new(metrics.ascent, line_height - metrics.ascent)
        } else {
          FontHeight::new(line_height - metrics.descent, metrics.descent)
        };
      }
    }

    max
  }
}

fn is_top_or_bottom(vertical_align: &VerticalAlign) -> bool {
  matches!(
    vertical_align,
    VerticalAlign::Keyword(VerticalAlignKeyword::Top | VerticalAlignKeyword::Bottom)
  )
}

/// Puts leaves in visual order. A box without content goes with what follows it.
fn reorder(leaves: &mut Vec<LineEntry<'_, '_>>, base_direction: TextDirection) {
  let mut last_level = base_direction.bidi_level();
  let mut levels: Vec<u8> = leaves
    .iter()
    .rev()
    .map(|leaf| {
      if leaf.inline_box().is_none() {
        last_level = leaf.bidi_level;
      }

      last_level
    })
    .collect();

  levels.reverse();

  let mut logical: Vec<_> = mem::take(leaves).into_iter().map(Some).collect();

  leaves.extend(
    BidiParagraph::indices_in_visual_order(&levels)
      .into_iter()
      .filter_map(|index| logical[index].take()),
  );
}

/// The boxes from `innermost` outwards.
fn enclosing(boxes: &[LineBox<'_>], innermost: Option<usize>) -> impl Iterator<Item = usize> {
  successors(innermost, |&index| boxes[index].parent)
}

/// Places leaves in visual order one after another from `position`, and opens and closes the boxes
/// around them. Returns the items and where the line ends.
fn place_along_line<'a, 'c>(
  mut leaves: Vec<LineEntry<'a, 'c>>,
  mut boxes: Vec<LineBox<'c>>,
  mut position: LayoutUnit,
  is_block_in_inline: bool,
) -> (Vec<LineEntry<'a, 'c>>, LayoutUnit) {
  if boxes.is_empty() {
    for leaf in &mut leaves {
      leaf.offset.inline_offset += position;
      position += leaf.inline_size;
    }

    return (leaves, position);
  }

  for leaf in &leaves {
    let mut next = leaf.parent;

    while let Some(index) = next {
      boxes[index].leaves_to_place += 1;
      next = boxes[index].parent;
    }
  }

  if is_block_in_inline {
    for line_box in &mut boxes {
      for edge in [&mut line_box.left, &mut line_box.right] {
        edge.margin = LayoutUnit::ZERO;
        edge.size = LayoutUnit::ZERO;
      }
    }
  }

  let mut items = Vec::with_capacity(leaves.len() + boxes.len());
  // The open boxes, each with its item.
  let mut open: SmallVec<[(usize, usize); 4]> = SmallVec::new();

  for mut leaf in leaves {
    while let Some(&(index, item)) = open.last()
      && !enclosing(&boxes, leaf.parent).any(|ancestor| ancestor == index)
    {
      open.pop();
      position = close_fragment(&mut items, item, &boxes[index], position);
    }

    let innermost_open = open.last().map(|&(index, _)| index);
    let entered: SmallVec<[usize; 4]> = enclosing(&boxes, leaf.parent)
      .take_while(|&index| Some(index) != innermost_open)
      .collect();

    for index in entered.into_iter().rev() {
      let line_box = &mut boxes[index];
      // Only the first part of a box that bidi splits has its left edge.
      let is_first = !mem::replace(&mut line_box.is_placed, true);
      let left = if is_first {
        line_box.left
      } else {
        BoxEdge::default()
      };

      open.push((index, items.len()));
      items.push(LineEntry {
        offset: LogicalOffset::new(position + left.margin, line_box.block_offset),
        ..LineEntry::new(LineEntryKind::Box(SpanBox {
          node: line_box.node,
          size: LogicalSize::new(LayoutUnit::ZERO, line_box.block_size),
          line_over_edge: if is_first {
            line_box.line_over_edge
          } else {
            LayoutUnit::ZERO
          },
          has_line_left_edge: left.is_present,
          has_line_right_edge: false,
          has_visible_start: line_box.has_visible_start,
          is_opaque: is_block_in_inline,
          descendants: 0,
        }))
      });
      position += left.size;
    }

    for &(index, _) in &open {
      boxes[index].leaves_to_place -= 1;
    }

    leaf.offset.inline_offset += position;
    position += leaf.inline_size;
    items.push(leaf);
  }

  while let Some((index, item)) = open.pop() {
    position = close_fragment(&mut items, item, &boxes[index], position);
  }

  (items, position)
}

/// Ends the part of `line_box` that starts at `item`, and returns where the line goes on.
fn close_fragment(
  items: &mut [LineEntry<'_, '_>],
  item: usize,
  line_box: &LineBox<'_>,
  position: LayoutUnit,
) -> LayoutUnit {
  // Only the last part has the right edge.
  let right = if line_box.leaves_to_place == 0 {
    line_box.right
  } else {
    BoxEdge::default()
  };
  let descendants = items.len() - item - 1;
  let start = items[item].offset.inline_offset;

  if let LineEntryKind::Box(fragment) = &mut items[item].content {
    fragment.size.inline_size =
      (position + right.size - right.margin - start).clamp_negative_to_zero();
    fragment.has_line_right_edge = right.is_present;
    fragment.descendants = descendants;
  }

  position + right.size
}

#[cfg(test)]
mod tests {
  use super::LineBuilder;
  use crate::{
    layout::{
      constraint_space::ConstraintSpace,
      exclusions::layout_opportunity::LineLayoutOpportunity,
      inline::{
        inline_node::InlineNode,
        line_breaker::{LineBreaker, LineBreakerMode},
        line_builder::{LineEntryKind, apply_relative_positions},
        testing::{TestAtomicInline, render_tree, span},
      },
      node::Node,
      tree::BoxRef,
    },
    layout_unit::LayoutUnit,
  };

  /// The first line of `block`, as Blink's `InlineLayoutAlgorithm::CreateLine` places it.
  fn place_first_line(block: BoxRef<'_>, available_width: f32) -> (Vec<String>, (f32, f32)) {
    let node = InlineNode::new(block);
    let data = node.prepare_layout();
    let available_width = LayoutUnit::from_float(available_width);
    let space = ConstraintSpace::new(
      Some(available_width),
      block.context.style.inherited_data.direction,
    );
    let mut atomic_inline = TestAtomicInline;
    let line_info = LineBreaker::new(
      node,
      &data,
      LineBreakerMode::Content,
      &space,
      LineLayoutOpportunity::new(available_width),
      None,
      &mut atomic_inline,
    )
    .next_line();

    let mut open = Vec::new();
    let mut items = LineBuilder::new(&space, &line_info, &mut open, false)
      .place(LayoutUnit::ZERO)
      .0;
    let metrics = open[0].metrics;

    apply_relative_positions(&mut items, &space);

    let items = items
      .iter()
      .map(|item| {
        let label = match &item.content {
          LineEntryKind::Box(fragment) => format!(
            "box{}{}",
            if fragment.has_line_left_edge { "[" } else { "" },
            if fragment.has_line_right_edge {
              "]"
            } else {
              ""
            },
          ),
          LineEntryKind::Atomic { .. } => "atomic".to_owned(),
          LineEntryKind::Block { .. } => "block".to_owned(),
          LineEntryKind::Float { .. } => "float".to_owned(),
          LineEntryKind::Text(text) => format!("{:?}", text.slice(&data.text_content)),
          _ => "other".to_owned(),
        };
        let inline_size = item
          .inline_box()
          .map_or(item.inline_size, |fragment| fragment.size.inline_size);

        format!(
          "{label} {}+{} @{}",
          item.offset.inline_offset.to_float(),
          inline_size.to_float(),
          item.offset.block_offset.to_float(),
        )
      })
      .collect();

    (
      items,
      (metrics.ascent.to_float(), metrics.descent.to_float()),
    )
  }

  /// Text sits on the baseline, its top the font's ascent above; the line box starts from the
  /// strut, Geist Mono's 10px ascent and 3px descent with `line-height: 1` taking 3px of leading.
  #[test]
  fn an_inline_box_adds_its_edges() {
    let block = render_tree(
      [
        Node::text("abc"),
        span("de").with_class_name("span edged"),
        Node::text("f"),
      ],
      ".edged { padding-left: 2px; padding-right: 2px; border-left-width: 1px; \
        border-left-style: solid; margin-left: 3px }",
    );

    assert_eq!(
      place_first_line(block.root(), 200.0),
      (
        vec![
          "\"abc\" 0+18 @-10".to_owned(),
          "box[] 21+17 @-10".to_owned(),
          "\"de\" 24+12 @-10".to_owned(),
          "\"f\" 38+6 @-10".to_owned(),
        ],
        (8.0, 2.0)
      )
    );
  }

  /// `super` raises the box by a third of its parent's font size, plus one pixel.
  #[test]
  fn vertical_align_super_raises_the_box() {
    let block = render_tree(
      [Node::text("a"), span("b").with_class_name("span raised")],
      ".raised { vertical-align: super }",
    );

    assert_eq!(
      place_first_line(block.root(), 200.0),
      (
        vec![
          "\"a\" 0+6 @-10".to_owned(),
          "\"b\" 6+6 @-14.328125".to_owned(),
        ],
        (12.328125, 2.0)
      )
    );
  }

  /// `top` and `bottom` wait for the line box's size. The taller `top` box keeps the line's top
  /// and extends its bottom, where the `bottom` box then sits.
  #[test]
  fn vertical_align_top_and_bottom_align_to_the_line_box() {
    let block = render_tree(
      [
        Node::text("a"),
        span("b").with_class_name("span tall"),
        span("c").with_class_name("span low"),
      ],
      ".tall { vertical-align: top; line-height: 30px } .low { vertical-align: bottom }",
    );

    assert_eq!(
      place_first_line(block.root(), 200.0),
      (
        vec![
          "\"a\" 0+6 @-10".to_owned(),
          "\"b\" 6+6 @0".to_owned(),
          "\"c\" 12+6 @10".to_owned(),
        ],
        (8.0, 22.0)
      )
    );
  }

  /// `position: relative` moves the box and what it holds.
  #[test]
  fn a_relative_box_moves_with_its_children() {
    let block = render_tree(
      [Node::text("a"), span("b").with_class_name("span shifted")],
      ".shifted { position: relative; left: 5px; top: 3px }",
    );

    assert_eq!(
      place_first_line(block.root(), 200.0),
      (
        vec![
          "\"a\" 0+6 @-10".to_owned(),
          "box[] 11+6 @-7".to_owned(),
          "\"b\" 11+6 @-7".to_owned(),
        ],
        (8.0, 2.0)
      )
    );
  }

  /// An atomic inline without a baseline sits on its margin box's bottom edge.
  #[test]
  fn an_atomic_inline_without_a_baseline_sits_on_its_bottom() {
    let block = render_tree(
      [
        Node::text("abc"),
        Node::container([]).with_class_name("atomic"),
      ],
      "",
    );

    assert_eq!(
      place_first_line(block.root(), 200.0),
      (
        vec![
          "\"abc\" 0+18 @-10".to_owned(),
          "atomic 18+18 @-10".to_owned()
        ],
        (10.0, 2.0)
      )
    );
  }

  /// The span's RTL text reorders before the text ahead of it, splitting the span in two: its
  /// line-left edge stays on the first part, and its line-right edge moves to the last.
  #[test]
  fn bidi_reordering_splits_a_box() {
    let block = render_tree(
      [
        Node::text("\u{5D0}\u{5D1} "),
        span("\u{5D2}\u{5D3} ef").with_class_name("span edged"),
      ],
      ".edged { padding-left: 1px; padding-right: 2px }",
    );

    assert_eq!(
      place_first_line(block.root(), 200.0),
      (
        vec![
          "box[ 0+11 @-10".to_owned(),
          "\"\u{5D2}\u{5D3}\" 1+10 @-10".to_owned(),
          "\"\u{5D0}\u{5D1} \" 11+16 @-10".to_owned(),
          "box] 27+20 @-10".to_owned(),
          "\" ef\" 27+18 @-10".to_owned(),
        ],
        (8.0, 2.0)
      )
    );
  }
}
