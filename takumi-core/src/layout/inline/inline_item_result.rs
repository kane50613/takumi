//! Blink's [`InlineItemResult`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/inline_item_result.cc)
//! and [`HyphenResult`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/hyphen_result.cc),
//! without ruby or `text-fit`.

use std::{ops::Range, rc::Rc};

use super::{
  inline_break_token::BreakTokenStyle,
  inline_item::{InlineItem, InlineItemType},
  inline_item_text_index::InlineItemTextIndex,
  text_fit_scale::{TextFitBlockScale, TextFitScale},
};
use crate::{
  context::BoxStyle,
  fonts::{
    font::Font,
    font_height::FontHeight,
    shaping::{
      harfbuzz_shaper::HarfBuzzShaper, shape_result::ShapeResult,
      shape_result_view::ShapeResultView,
    },
  },
  geometry::Rect,
  layout::{
    exclusions::exclusion_space::ExclusionSpace, floats_utils::PositionedFloat,
    layout_result::LayoutResult as BoxLayoutResult, logical_rect::LogicalBoxStrut,
    margin_strut::MarginStrut,
  },
  layout_unit::LayoutUnit,
  style::{Direction as TextDirection, HyphenateCharacter},
  text::character::{HYPHEN, HYPHEN_MINUS},
};

/// Blink's `LineBoxStrut`: lengths on each side of a box, in line-relative directions.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct LineBoxStrut {
  pub(crate) inline_start: LayoutUnit,
  pub(crate) inline_end: LayoutUnit,
  pub(crate) line_over: LayoutUnit,
  pub(crate) line_under: LayoutUnit,
}

impl LineBoxStrut {
  /// The physical `edges` of a box in a container of `direction`, truncated to layout units as
  /// Blink's `LineBoxStrut(BoxStrut)` takes them.
  pub(crate) fn from_physical(edges: Rect<f32>, direction: TextDirection) -> Self {
    let (inline_start, inline_end) = direction.inline_sides(edges.left, edges.right);

    Self {
      inline_start: LayoutUnit::from_float(inline_start),
      inline_end: LayoutUnit::from_float(inline_end),
      line_over: LayoutUnit::from_float(edges.top),
      line_under: LayoutUnit::from_float(edges.bottom),
    }
  }

  /// Blink's `LineLeft`.
  pub(crate) fn line_left(&self, direction: TextDirection) -> LayoutUnit {
    match direction {
      TextDirection::Ltr => self.inline_start,
      TextDirection::Rtl => self.inline_end,
    }
  }

  /// Blink's `InlineSum`.
  pub(crate) fn inline_sum(&self) -> LayoutUnit {
    self.inline_start + self.inline_end
  }
}

/// Blink's `LineBoxStrut(BoxStrut, is_flipped_lines)` for horizontal, unflipped lines.
impl From<LogicalBoxStrut> for LineBoxStrut {
  fn from(strut: LogicalBoxStrut) -> Self {
    Self {
      inline_start: strut.inline_start,
      inline_end: strut.inline_end,
      line_over: strut.block_start,
      line_under: strut.block_end,
    }
  }
}

/// The margins collapsing through a block-in-inline's anonymous block, which its border box leaves
/// out: what Blink's `LayoutResult` keeps of its margin struts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CollapsedMargins {
  /// The margins adjoining its block start.
  pub(crate) start: MarginStrut,
  /// Blink's `EndMarginStrut`.
  pub(crate) end: MarginStrut,
  /// Blink's `IsSelfCollapsing`.
  pub(crate) is_self_collapsing: bool,
}

/// What laying out an atomic inline or a block-in-inline gives its line: Blink's `LayoutResult`
/// for one, in line-relative directions.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct LayoutResult {
  /// The border box's inline size.
  pub(crate) inline_size: LayoutUnit,
  /// The border box's block size.
  pub(crate) block_size: LayoutUnit,
  /// The baseline below the border box's block start, if it has one.
  pub(crate) baseline: Option<LayoutUnit>,
  /// A block-in-inline's margins, none for an atomic inline.
  pub(crate) collapsed_margins: Option<CollapsedMargins>,
}

impl LayoutResult {
  /// How far above its border box the box paints, and the block size it paints: a block-in-inline's
  /// anonymous block lays the margins collapsing through it out inside it again.
  pub(crate) fn paint_block_extent(&self) -> (LayoutUnit, LayoutUnit) {
    let Some(margins) = self.collapsed_margins else {
      return (LayoutUnit::ZERO, self.block_size);
    };
    let start = margins.start.sum();

    if margins.is_self_collapsing {
      return (start, margins.start.collapse_with(margins.end).sum());
    }

    (start, start + self.block_size + margins.end.sum())
  }

  /// Blink's `LogicalBoxFragment::BaselineMetrics` for the alphabetic baseline: the margin box
  /// around the baseline, synthesized at the margin box's bottom without one.
  pub(crate) fn baseline_metrics(&self, margins: &LineBoxStrut) -> FontHeight {
    match self.baseline {
      Some(baseline) => FontHeight::new(
        baseline + margins.line_over,
        self.block_size - baseline + margins.line_under,
      ),
      None => FontHeight::new(
        self.block_size + margins.line_over + margins.line_under,
        LayoutUnit::ZERO,
      ),
    }
  }
}

/// Blink's `HyphenResult`: the shaped hyphen a hyphenated line ends with.
#[derive(Debug, Clone)]
pub(crate) struct HyphenResult {
  pub(crate) text: String,
  pub(crate) shape_result: Rc<ShapeResult>,
}

impl HyphenResult {
  /// Blink's `Shape`: `ComputedStyle::HyphenString`, the `hyphenate-character` string, or U+2010
  /// HYPHEN when the primary font has it, else U+002D HYPHEN-MINUS.
  pub(crate) fn new(context: &BoxStyle) -> Self {
    let font = context.inline_font();
    let text = match &context.style.misc_inherited1_data.hyphenate_character {
      HyphenateCharacter::String(text) => text.to_string(),
      HyphenateCharacter::Auto => {
        let has_hyphen = font
          .primary_font()
          .is_some_and(|font_data| font_data.has_glyph(HYPHEN));

        String::from(if has_hyphen { HYPHEN } else { HYPHEN_MINUS })
      }
    };
    Self::shape(text, &font, context.style.inherited_data.direction)
  }

  /// The hyphen `text` shaped with `font`.
  pub(crate) fn shape(text: String, font: &Font, direction: TextDirection) -> Self {
    let shape_result = HarfBuzzShaper::new(&text).shape_all(font, direction);

    Self {
      text,
      shape_result: Rc::new(shape_result),
    }
  }

  /// Blink's `InlineSize`.
  pub(crate) fn inline_size(&self) -> LayoutUnit {
    self.shape_result.snapped_width().clamp_negative_to_zero()
  }
}

/// Blink's `InlineItemResult`: the part of an item a line holds, and how it measures there.
#[derive(Debug, Clone)]
pub(crate) struct InlineItemResult<'a, 'c> {
  pub(crate) item: &'a InlineItem<'c>,
  pub(crate) text_offset: Range<usize>,
  /// The style around the item, which a rewind to it takes up again.
  pub(crate) style: BreakTokenStyle,
  pub(crate) inline_size: LayoutUnit,
  pub(crate) spacing_before: LayoutUnit,
  pub(crate) shape_result: Option<Rc<ShapeResultView>>,
  pub(crate) hyphen: Option<HyphenResult>,
  pub(crate) text_fit_scale: Option<TextFitScale>,
  pub(crate) layout_result: Option<LayoutResult>,
  /// Blink's `layout_result` of a block-in-inline, which its line takes its offset and margins
  /// from.
  pub(crate) block_in_inline_result: Option<Rc<BoxLayoutResult>>,
  pub(crate) positioned_float: Option<PositionedFloat>,
  /// The exclusion space before the float was placed, which a rewind restores.
  pub(crate) exclusion_space_before_position_float: Option<ExclusionSpace>,
  pub(crate) margins: LineBoxStrut,
  pub(crate) borders: LineBoxStrut,
  pub(crate) padding: LineBoxStrut,
  pub(crate) may_break_inside: bool,
  pub(crate) can_break_after: bool,
  pub(crate) has_only_pre_wrap_trailing_spaces: bool,
  pub(crate) has_only_bidi_trailing_spaces: bool,
  pub(crate) break_anywhere_if_overflow: bool,
  pub(crate) should_create_line_box: bool,
  pub(crate) has_unpositioned_floats: bool,
  pub(crate) is_hyphenated: bool,
}

impl<'a, 'c> InlineItemResult<'a, 'c> {
  pub(crate) fn new(item: &'a InlineItem<'c>, text_offset: Range<usize>) -> Self {
    Self {
      item,
      text_offset,
      style: BreakTokenStyle::Block,
      inline_size: LayoutUnit::ZERO,
      spacing_before: LayoutUnit::ZERO,
      shape_result: None,
      hyphen: None,
      text_fit_scale: None,
      layout_result: None,
      block_in_inline_result: None,
      positioned_float: None,
      exclusion_space_before_position_float: None,
      margins: LineBoxStrut::default(),
      borders: LineBoxStrut::default(),
      padding: LineBoxStrut::default(),
      may_break_inside: false,
      can_break_after: false,
      has_only_pre_wrap_trailing_spaces: false,
      has_only_bidi_trailing_spaces: false,
      break_anywhere_if_overflow: false,
      should_create_line_box: false,
      has_unpositioned_floats: false,
      is_hyphenated: false,
    }
  }

  /// Blink's `ComputeOpenTagResult`: the edges of the box the tag opens, in a container
  /// `containing_block_width` wide.
  pub(crate) fn compute_open_tag(&mut self, containing_block_width: f32) {
    let Some(object) = self
      .item
      .layout_object
      .filter(|_| self.item.should_create_box_fragment)
    else {
      return;
    };
    let node = object.node();
    let direction = node.context.style.inherited_data.direction;

    self.margins = LineBoxStrut::from_physical(node.margin_px(containing_block_width), direction);
    self.borders = LineBoxStrut::from_physical(node.border_px(), direction);
    self.padding = LineBoxStrut::from_physical(node.padding_px(containing_block_width), direction);
    self.inline_size =
      self.margins.inline_start + self.borders.inline_start + self.padding.inline_start;
  }

  /// What the margin, border and padding take at the box's inline end.
  pub(crate) fn inline_end_edge(&self) -> LayoutUnit {
    self.margins.inline_end + self.borders.inline_end + self.padding.inline_end
  }

  pub(crate) fn has_edges(&self) -> bool {
    [self.margins, self.borders, self.padding] != [LineBoxStrut::default(); 3]
  }

  pub(crate) fn start_offset(&self) -> usize {
    self.text_offset.start
  }

  pub(crate) fn end_offset(&self) -> usize {
    self.text_offset.end
  }

  pub(crate) fn length(&self) -> usize {
    self.text_offset.len()
  }

  pub(crate) fn start(&self) -> InlineItemTextIndex {
    InlineItemTextIndex::new(self.item.index, self.start_offset())
  }

  pub(crate) fn end(&self) -> InlineItemTextIndex {
    InlineItemTextIndex::new(self.item.index, self.end_offset())
  }

  /// Blink's `IsEmptyText`.
  pub(crate) fn is_empty_text(&self) -> bool {
    self.length() == 0 && self.item.item_type == InlineItemType::Text
  }

  /// The part of `inline_size` the hyphen takes.
  pub(crate) fn hyphen_inline_size(&self) -> LayoutUnit {
    self
      .hyphen
      .as_ref()
      .filter(|_| self.is_hyphenated)
      .map_or(LayoutUnit::ZERO, HyphenResult::inline_size)
  }
}

/// Blink's `FindTextScale`: the scale of the first text from `start_index` at the nesting level
/// `initial_nesting_level` starts it at, or none unless `should_scale`.
pub(crate) fn find_text_scale(
  should_scale: bool,
  line_items: &[InlineItemResult<'_, '_>],
  start_index: usize,
  initial_nesting_level: usize,
) -> TextFitBlockScale {
  if !should_scale {
    return TextFitBlockScale::default();
  }

  let mut level = initial_nesting_level;

  for item_result in line_items.iter().skip(start_index) {
    match item_result.item.item_type {
      InlineItemType::OpenTag => level += 1,
      InlineItemType::CloseTag => {
        if level == 0 {
          break;
        }

        level -= 1;
      }
      InlineItemType::Text if level == 0 => {
        return item_result.text_fit_scale.as_ref().map_or_else(
          TextFitBlockScale::default,
          |text_fit_scale| TextFitBlockScale {
            paint_scale: text_fit_scale.scale,
            scaled_font: text_fit_scale.font.clone(),
          },
        );
      }
      _ => {}
    }
  }

  TextFitBlockScale::default()
}
