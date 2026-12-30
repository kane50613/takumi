//! Blink's [`InlineNodeData`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/inline_node_data.h),
//! with `InlineItemsData` folded in.

use std::{cell::RefCell, ops::Range, ptr, rc::Rc};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::{
  inline_break_token::BreakTokenStyle,
  inline_item::{InlineItem, InlineItemType, InlineItems, LayoutObject},
  inline_item_result::HyphenResult,
  inline_item_segment::InlineItemSegments,
  inline_node::InlineNode,
};
use crate::{
  context::BoxStyle,
  fonts::{font_height::FontHeight, shaping::shape_result::ShapeResult},
  layout_unit::LayoutUnit,
  style::Direction as TextDirection,
  text::{
    bidi_paragraph::BidiParagraph,
    character::LINE_FEED,
    line_break_iterator::{BreakOptions, LineBreakIterator},
  },
};

/// What a box keeps of its inline content between layouts.
#[derive(Default)]
pub(crate) struct InlineData<'c> {
  data: Option<Rc<InlineNodeData<'c>>>,
  line: Option<(LayoutUnit, FontHeight)>,
}

impl<'c> InlineData<'c> {
  /// Keep the measured line with the items that supplied its metrics until the cell is laid out.
  pub(crate) fn measure_line(&mut self, node: InlineNode<'c>) {
    self.line = self
      .data
      .as_deref()
      .and_then(|data| node.unbroken_line(data));
  }

  /// The width and height of the text on one line, when it is all the box holds.
  pub(crate) fn unbroken_line(&self) -> Option<(LayoutUnit, FontHeight)> {
    self.line
  }

  /// A measured cell still needs its items until layout takes the line.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn can_release(&self) -> bool {
    self.data.is_some() && self.line.is_none()
  }

  /// The prepared items of `node`, kept for its next layout.
  pub(crate) fn prepare(&mut self, node: InlineNode<'c>) -> Rc<InlineNodeData<'c>> {
    self.line = None;
    Rc::clone(
      self
        .data
        .get_or_insert_with(|| Rc::new(node.prepare_layout())),
    )
  }
}

type BreakOpportunities = SmallVec<[(BreakOptions, Rc<[bool]>); 1]>;

/// Blink's `InlineNodeData`, without first-line items, SVG text, ruby, initial letters, or text
/// emphasis.
#[derive(Debug, Default)]
pub(crate) struct InlineNodeData<'c> {
  pub(crate) text_content: String,
  pub(crate) items: InlineItems<'c>,
  /// The runs of `text_content`, when it has more than one.
  pub(crate) segments: Option<InlineItemSegments>,
  /// The hyphen of each box a line has hyphenated, which its later lines share.
  pub(crate) hyphens: RefCell<FxHashMap<*const BoxStyle, HyphenResult>>,
  /// The shape of the tabs that a line resumed last, and the index of their item.
  pub(crate) resumed_tabs: RefCell<Option<(usize, Rc<ShapeResult>)>>,
  pub(crate) has_non_orc_16bit: bool,
  pub(crate) is_bidi_enabled: bool,
  pub(crate) base_direction: TextDirection,
  pub(crate) has_floats: bool,
  pub(crate) has_out_of_flow_positioned: bool,
  pub(crate) is_bisect_line_break_disabled: bool,
  pub(crate) is_score_line_break_disabled: bool,
  /// The soft wrap opportunities of `text_content` per break type, which every line breaking pass
  /// shares.
  pub(crate) break_opportunities: RefCell<BreakOpportunities>,
  /// Where each paragraph after a line feed starts, and the direction its first strong character
  /// gives it, for `unicode-bidi: plaintext`.
  pub(crate) plaintext_paragraphs: Vec<(usize, TextDirection)>,
  /// Each close tag whose box another box encloses, with that box's open tag, in item order.
  pub(crate) close_tag_parents: Vec<(usize, usize)>,
}

impl<'c> InlineNodeData<'c> {
  /// The base direction `unicode-bidi: plaintext` gives the paragraph `offset` is in, or none in
  /// the first paragraph, whose direction the block's bidi paragraph resolved.
  pub(crate) fn plaintext_paragraph_direction(&self, offset: usize) -> Option<TextDirection> {
    let paragraphs = &self.plaintext_paragraphs;
    let index = paragraphs.partition_point(|&(start, _)| start <= offset);

    index.checked_sub(1).map(|index| paragraphs[index].1)
  }

  /// The hyphen that ends a line of the box `context` styles.
  pub(crate) fn hyphen(&self, context: &BoxStyle) -> HyphenResult {
    self
      .hyphens
      .borrow_mut()
      .entry(ptr::from_ref(context))
      .or_insert_with(|| HyphenResult::new(context))
      .clone()
  }

  /// Resolves the direction of each paragraph after the first.
  pub(super) fn resolve_plaintext_paragraphs(&mut self) {
    self.plaintext_paragraphs = self
      .text_content
      .match_indices(LINE_FEED)
      .map(|(line_feed, _)| {
        let start = line_feed + LINE_FEED.len_utf8();
        let direction = BidiParagraph::base_direction_for_string(
          &self.text_content[start..],
          Some(|c| c == LINE_FEED),
        );

        // UAX #9 rules P2 and P3 make a paragraph without a strong character left-to-right.
        (start, direction.unwrap_or(TextDirection::Ltr))
      })
      .collect();
  }

  /// Pairs each close tag with the box around its box, once no step splits items any more.
  pub(super) fn link_close_tags(&mut self) {
    let mut open_tags = Vec::new();

    for (index, item) in self.items.iter().enumerate() {
      match item.item_type {
        InlineItemType::OpenTag => open_tags.push(index),
        InlineItemType::CloseTag => {
          open_tags.pop();
          if let Some(&parent) = open_tags.last() {
            self.close_tag_parents.push((index, parent));
          }
        }
        _ => {}
      }
    }
  }

  /// An iterator over the soft wrap opportunities of `text_content` under `options`, computed
  /// once.
  pub(crate) fn break_iterator(&self, options: BreakOptions) -> LineBreakIterator<'_> {
    let mut cache = self.break_opportunities.borrow_mut();
    let breakable = match cache.iter().find(|(key, _)| *key == options) {
      Some((_, breaks)) => Rc::clone(breaks),
      None => {
        let breaks = LineBreakIterator::opportunities(&self.text_content, options);
        cache.push((options, Rc::clone(&breaks)));
        breaks
      }
    };
    LineBreakIterator::with_opportunities(&self.text_content, breakable, options)
  }

  /// Blink's `HasFloatingOrOutOfFlowPositioned`.
  pub(crate) fn has_floating_or_out_of_flow_positioned(&self) -> bool {
    self.has_floats || self.has_out_of_flow_positioned
  }

  /// The style a break token's `style` names, inside `block`.
  pub(crate) fn break_token_context(
    &self,
    style: BreakTokenStyle,
    block: &'c BoxStyle,
  ) -> &'c BoxStyle {
    match style {
      BreakTokenStyle::Block => block,
      BreakTokenStyle::Item(index) => self.items[index]
        .layout_object
        .map_or(block, LayoutObject::context),
    }
  }

  /// The style an item after the close tag at `index` takes: the box enclosing that tag's box,
  /// else the block, as Blink reads `LayoutObject::Parent`.
  pub(crate) fn parent_style(&self, index: usize) -> BreakTokenStyle {
    self
      .close_tag_parents
      .binary_search_by_key(&index, |&(close_tag, _)| close_tag)
      .map_or(BreakTokenStyle::Block, |position| {
        BreakTokenStyle::Item(self.close_tag_parents[position].1)
      })
  }

  /// Blink's `GetOpenTagItems`: the tags `items[range]` leaves open.
  pub(crate) fn open_tag_items(&self, range: Range<usize>) -> Vec<&InlineItem<'c>> {
    let mut open_items = Vec::new();

    for item in &self.items[range] {
      match item.item_type {
        InlineItemType::OpenTag => open_items.push(item),
        InlineItemType::CloseTag => {
          open_items.pop();
        }
        _ => {}
      }
    }

    open_items
  }
}

#[cfg(test)]
mod tests {
  use std::rc::Rc;

  use super::{InlineData, InlineNode};
  use crate::layout::{inline::testing::render_tree, node::Node};

  #[test]
  fn a_measured_line_uses_the_collapsed_text() {
    let block = render_tree([Node::text("Ledger   total")], "");
    let node = InlineNode::new(block.root());
    let mut inline = InlineData::default();
    let measured = inline.prepare(node);
    assert_eq!(measured.text_content, "Ledger total");
    inline.measure_line(node);
    let (width, _) = inline.unbroken_line().expect("one unbroken line");
    assert_eq!(
      width,
      node.unbroken_text(&measured).unwrap().snapped_width()
    );
    assert!(Rc::ptr_eq(&measured, &inline.prepare(node)));
  }

  #[test]
  fn an_indent_still_needs_line_layout() {
    let block = render_tree([Node::text("Ledger")], ".container { text-indent: 2px }");
    let node = InlineNode::new(block.root());
    let mut inline = InlineData::default();
    inline.prepare(node);
    inline.measure_line(node);
    assert!(inline.unbroken_line().is_none());
  }

  #[test]
  fn laying_out_a_measured_cell_reuses_its_items() {
    let block = render_tree([Node::text("Ledger")], "");
    let node = InlineNode::new(block.root());
    let mut inline = InlineData::default();
    let measured = inline.prepare(node);
    inline.measure_line(node);
    assert!(inline.unbroken_line().is_some());
    let laid_out = inline.prepare(node);
    assert!(Rc::ptr_eq(&measured, &laid_out));
    assert!(inline.unbroken_line().is_none());
  }
}
