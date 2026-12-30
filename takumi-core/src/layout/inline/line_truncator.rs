//! Blink's [`LineTruncator`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/line_truncator.cc),
//! without `TruncateLineInTheMiddle`, which only `<input type=file>` uses.

use std::{ops::Range, rc::Rc};

use super::{
  inline_box_state::TextLineHeight,
  inline_item::LayoutObject,
  line_info::LineInfo,
  line_item::{LineContent, LineText, PlacedItem},
  text_fit_scale::TextFitScale,
};
use crate::{
  fonts::{
    font::Font,
    shaping::{harfbuzz_shaper::HarfBuzzShaper, shape_result_view::ShapeResultView},
  },
  layout::{logical_rect::LogicalOffset, tree::BoxRef},
  layout_unit::LayoutUnit,
  resources::font::PrimaryFontMetrics,
  style::{BlockEllipsis, ComputedStyle, Direction as TextDirection, TextOverflow},
  text::{
    bidi_paragraph::{BidiParagraph, direction_from_level},
    character::{FORM_FEED, LINE_FEED, maybe_bidi_rtl},
  },
};

const HORIZONTAL_ELLIPSIS: char = '\u{2026}';

/// Blink's `IsForcedLineBreak`: a preserved segment break, or a UAX #14 BK or NL character.
/// <https://drafts.csswg.org/css-text-3/#forced-line-break>
fn is_forced_line_break(c: char) -> bool {
  matches!(
    c,
    LINE_FEED | '\u{B}' | FORM_FEED | '\u{85}' | '\u{2028}' | '\u{2029}'
  )
}

/// Blink's `SuppressLineBreaks`: each run of forced line breaks becomes one space.
fn suppress_line_breaks(text: &str) -> String {
  let mut suppressed = String::with_capacity(text.len());
  let mut after_break = false;

  for c in text.chars() {
    if is_forced_line_break(c) {
      if !after_break {
        suppressed.push(' ');
      }

      after_break = true;

      continue;
    }

    after_break = false;
    suppressed.push(c);
  }

  suppressed
}

/// Cuts the line's text so that an ellipsis fits after it, and adds the ellipsis. Returns the
/// line's new width.
pub(crate) fn truncate_line<'c>(
  block: BoxRef<'c>,
  line_info: &LineInfo<'_, 'c>,
  is_line_clamp: bool,
  line_height: TextLineHeight,
  line_width: LayoutUnit,
  items: &mut Vec<PlacedItem<'_, 'c>>,
) -> LayoutUnit {
  let scale = line_info.text_fit_scale;
  let scaled = |size: LayoutUnit| {
    if scale == 1.0 {
      size
    } else {
      LayoutUnit::from_float(size.to_float() * scale)
    }
  };
  let direction = line_info.base_direction;
  let is_ltr = direction == TextDirection::Ltr;
  let available_width = line_info.available_width() - line_info.text_indent;
  let font = line_info.line_style.inline_font();
  let text = ellipsis_text(&line_info.line_style.style, &font, is_line_clamp);
  let parts = shape_ellipsis(&text, &font, direction);
  let ellipsis_width = parts
    .iter()
    .fold(LayoutUnit::ZERO, |width, (_, shape_result)| {
      width + scaled(shape_result.snapped_width())
    });
  // The first item stays, however little room it has.
  let first = if is_ltr {
    items.iter().position(PlacedItem::is_in_flow)
  } else {
    items.iter().rposition(PlacedItem::is_in_flow)
  };
  let last = (0..items.len()).find_map(|step| {
    let index = if is_ltr { items.len() - 1 - step } else { step };
    let item = &mut items[index];

    if !item.is_in_flow() || item.inline_box().is_some() {
      return None;
    }

    let is_first = Some(index) == first;
    let start = if is_ltr {
      item.offset.inline_offset
    } else {
      line_width - (item.offset.inline_offset + item.inline_size)
    };
    let space = available_width - start;

    if space > LayoutUnit::ZERO {
      let space = space - ellipsis_width;

      if space >= item.inline_size
        || truncate_item(
          item,
          space,
          is_first,
          direction,
          &line_info.items_data.text_content,
        )
      {
        return Some(index);
      }
    }

    item.is_hidden |= !is_first;
    None
  });
  let Some(last) = last else {
    return line_width;
  };
  let last = &items[last];
  let start = if is_ltr {
    last.offset.inline_offset + last.inline_size
  } else {
    last.offset.inline_offset - ellipsis_width
  };
  let metrics = font
    .primary_font_metrics()
    .map(PrimaryFontMetrics::font_height)
    .unwrap_or_default();
  let mut inline_offset = start;

  for (range, shape_result) in parts {
    let inline_size = scaled(shape_result.snapped_width());

    items.push(PlacedItem {
      offset: LogicalOffset::new(inline_offset, -scaled(metrics.ascent)),
      inline_size,
      ..PlacedItem::new(LineContent::Text(LineText {
        item: None,
        object: Some(LayoutObject::Box(block)),
        range: shape_result.start_index() as usize..shape_result.end_index() as usize,
        shape_result: Some(shape_result),
        text_fit_scale: (scale != 1.0).then_some(TextFitScale { scale, font: None }),
        generated: Some(text[range].to_owned()),
        line_height,
      }))
    });
    inline_offset += inline_size;
  }

  (start + ellipsis_width).max(line_width)
}

fn ellipsis_text(style: &ComputedStyle, font: &Font, is_line_clamp: bool) -> String {
  match (
    &style.misc4_data.text_overflow,
    &style.misc_inherited1_data.block_ellipsis,
  ) {
    (TextOverflow::Custom(text), _) if !is_line_clamp => return suppress_line_breaks(text),
    (_, BlockEllipsis::String(text)) if is_line_clamp => return suppress_line_breaks(text),
    _ => {}
  }

  if font
    .primary_font()
    .is_some_and(|font_data| font_data.has_glyph(HORIZONTAL_ELLIPSIS))
  {
    HORIZONTAL_ELLIPSIS.to_string()
  } else {
    "...".to_owned()
  }
}

/// The ellipsis's runs in visual order.
fn shape_ellipsis(
  text: &str,
  font: &Rc<Font>,
  direction: TextDirection,
) -> Vec<(Range<usize>, Rc<ShapeResultView>)> {
  let shape = |range: Range<usize>, direction| {
    let shape_result = HarfBuzzShaper::new(&text[range.clone()]).shape_all(font, direction);

    (
      range,
      Rc::new(ShapeResultView::create_from_result(&Rc::new(shape_result))),
    )
  };
  let bidi = maybe_bidi_rtl(text)
    .then(|| BidiParagraph::new(text, Some(direction)))
    .filter(|bidi| !bidi.is_unidirectional() || bidi.base_direction() == TextDirection::Rtl);

  match bidi {
    Some(bidi) => bidi
      .get_visual_runs()
      .into_iter()
      .map(|run| shape(run.start..run.end, direction_from_level(run.level)))
      .collect(),
    None => vec![shape(0..text.len(), direction)],
  }
}

/// Shortens `item` to `space`. Returns whether the ellipsis goes next to it.
fn truncate_item(
  item: &mut PlacedItem<'_, '_>,
  space: LayoutUnit,
  is_first: bool,
  direction: TextDirection,
  paragraph: &str,
) -> bool {
  if space <= LayoutUnit::ZERO && !is_first {
    return false;
  }

  let LineContent::Text(text) = &mut item.content else {
    return is_first;
  };
  let Some(view) = &text.shape_result else {
    return is_first;
  };
  let shape_result = view.create_shape_result();
  let length = text.range.len();
  let scale = text.scale();
  let position = match direction {
    TextDirection::Ltr => space.to_float() / scale,
    TextDirection::Rtl => shape_result.width() - space.to_float() / scale,
  };
  let mut fitting = shape_result.offset_to_fit(position, direction) as usize;

  debug_assert!(fitting <= length);

  if fitting == 0 || fitting == length {
    if !is_first {
      return false;
    }

    let mut characters = text.slice(paragraph).chars();

    fitting = if fitting == 0 {
      characters.next().map_or(0, char::len_utf8)
    } else {
      length - characters.next_back().map_or(0, char::len_utf8)
    };
  }

  let middle = text.range.start + fitting;

  if direction == shape_result.direction {
    text.range.end = middle;
  } else {
    text.range.start = middle;
  }

  let shape_result = Rc::new(ShapeResultView::create_from_result_range(
    &Rc::new(shape_result),
    text.range.start as u32,
    text.range.end as u32,
  ));
  let inline_size = LayoutUnit::from_float(shape_result.snapped_width().to_float() * scale);

  text.shape_result = Some(shape_result);

  if direction == TextDirection::Rtl {
    item.offset.inline_offset += item.inline_size - inline_size;
  }

  item.inline_size = inline_size;
  true
}

#[cfg(test)]
mod tests {
  use super::suppress_line_breaks;
  use crate::layout::{
    inline::testing::{read_lines, render_tree},
    node::Node,
    tree::BoxRef,
  };

  const ELLIPSIS: &str =
    ".container { overflow: hidden; text-overflow: ellipsis; white-space: nowrap }";

  /// The visible items of the line at `line_index`: each text, or ellipsis, with its inline
  /// offset and size.
  fn line_items(block: BoxRef<'_>, available_width: f32, line_index: usize) -> Vec<String> {
    read_lines(block, available_width, |data, lines| {
      lines[line_index]
        .items
        .iter()
        .filter(|item| !item.is_hidden)
        .filter_map(|item| {
          let text = item.text().filter(|text| text.shape_result.is_some())?;

          Some(format!(
            "{}@{}+{}",
            text.slice(&data.text_content),
            item.offset.inline_offset.to_float(),
            item.inline_size.to_float()
          ))
        })
        .collect()
    })
  }

  fn visible_items(block: BoxRef<'_>, available_width: f32) -> Vec<String> {
    line_items(block, available_width, 0)
  }

  /// `line-clamp` ellipsizes its last line whether it overflows or not, and leaves the lines
  /// before it.
  #[test]
  fn line_clamp_ellipsizes_its_last_line() {
    let block = render_tree(
      [Node::text("aaa bbb ccc ddd eee")],
      ".container { line-clamp: 2 }",
    );

    assert_eq!(line_items(block.root(), 42.0, 0), ["aaa bbb@0+42"]);
    assert_eq!(
      line_items(block.root(), 42.0, 1),
      ["ccc dd@0+36", "\u{2026}@36+6"]
    );
  }

  /// The lines past the clamp point are hidden as a whole, so they take no baseline.
  #[test]
  fn lines_past_the_clamp_point_are_hidden() {
    let block = render_tree(
      [Node::text("aaa bbb ccc ddd eee")],
      ".container { line-clamp: 2 }",
    );
    let hidden = read_lines(block.root(), 42.0, |_, lines| {
      lines
        .iter()
        .map(|line| line.is_hidden_due_to_layout)
        .collect::<Vec<_>>()
    });

    assert_eq!(hidden, [false, false, true]);
  }

  /// A clamp line with no line after it keeps its text.
  #[test]
  fn line_clamp_leaves_a_last_line_whole() {
    let block = render_tree([Node::text("aaa bbb ccc")], ".container { line-clamp: 2 }");

    assert_eq!(line_items(block.root(), 42.0, 1), ["ccc@0+18"]);
  }

  /// A balanced paragraph still ellipsizes its clamp line; these two lines score a tie, which keeps
  /// the greedy breaks.
  #[test]
  fn a_balanced_clamp_line_ends_in_an_ellipsis() {
    let block = render_tree(
      [Node::text("aaa bbb ccc ddd eee fff ggg")],
      ".container { line-clamp: 2; text-wrap: balance }",
    );

    assert_eq!(line_items(block.root(), 66.0, 0), ["aaa bbb ccc@0+66"]);
    assert_eq!(
      line_items(block.root(), 66.0, 1),
      ["ddd eee ff@0+60", "\u{2026}@60+6"]
    );
  }

  /// css-overflow-4's `block-ellipsis` string replaces the ellipsis.
  #[test]
  fn line_clamp_takes_its_block_ellipsis_string() {
    let block = render_tree(
      [Node::text("aaa bbb ccc ddd eee")],
      ".container { line-clamp: 2 \" >\" }",
    );

    assert_eq!(
      line_items(block.root(), 42.0, 1),
      ["ccc d@0+30", " >@30+12"]
    );
  }

  #[test]
  fn an_overflowing_line_ends_in_an_ellipsis() {
    let block = render_tree([Node::text("abcdefghij")], ELLIPSIS);

    assert_eq!(
      visible_items(block.root(), 36.0),
      ["abcde@0+30", "\u{2026}@30+6"]
    );
  }

  /// An RTL line overflows to the left, where its ellipsis goes; LTR text in it keeps its end.
  #[test]
  fn an_rtl_line_ellipsizes_on_its_left() {
    let block = render_tree(
      [Node::text("abcdefghij")],
      &format!("{ELLIPSIS} .container {{ direction: rtl }}"),
    );

    assert_eq!(
      visible_items(block.root(), 36.0),
      ["fghij@30+30", "\u{2026}@24+6"]
    );
  }

  /// With no room for even one character beside the ellipsis, the first character stays, clipped.
  #[test]
  fn the_first_character_stays() {
    let block = render_tree([Node::text("\u{E9}bc")], ELLIPSIS);

    assert_eq!(
      visible_items(block.root(), 6.0),
      ["\u{E9}@0+6", "\u{2026}@6+6"]
    );
  }

  #[test]
  fn ellipsis_after_a_generated_hyphen() {
    let block = render_tree(
      [Node::text("\u{3000}a\u{ad}b\u{200b}cdef")],
      ".container { direction: rtl; line-clamp: 2; hyphenate-character: '-' }",
    );

    assert_eq!(line_items(block.root(), 7.0, 1), ["-@6+6", "\u{2026}@0+6"]);
  }

  #[test]
  fn a_line_that_fits_keeps_its_text() {
    let block = render_tree([Node::text("abc")], ELLIPSIS);

    assert_eq!(visible_items(block.root(), 36.0), ["abc@0+18"]);
  }

  #[test]
  fn forced_breaks_in_the_ellipsis_string_become_one_space() {
    assert_eq!(suppress_line_breaks("a\n\u{2028}b\nc"), "a b c");
  }
}
