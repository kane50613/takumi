//! Blink's `LineBreakerTest`.

use super::{LineBreaker, LineBreakerMode, WhitespaceState};
use crate::{
  layout::{
    constraint_space::ConstraintSpace,
    exclusions::layout_opportunity::LineLayoutOpportunity,
    inline::{
      inline_item::InlineItemType,
      inline_node::InlineNode,
      testing::{TestAtomicInline, render_tree, span},
    },
    node::Node,
    tree::BoxRef,
  },
  layout_unit::LayoutUnit,
};

/// What Blink's `BreakLines` records.
struct BrokenLines {
  /// Each line's text, and the item index its last result is in.
  lines: Vec<(String, usize)>,
  trailing_whitespaces: Vec<WhitespaceState>,
  first_hang_width: LayoutUnit,
  widths: Vec<LayoutUnit>,
  /// Each line's `is_block_in_inline` and `is_empty_line`.
  flags: Vec<(bool, bool)>,
}

/// Blink's `BreakLines`.
fn break_lines_with_state(block: BoxRef<'_>, available_width: f32) -> BrokenLines {
  let node = InlineNode::new(block);
  let data = node.prepare_layout();
  let available_width = LayoutUnit::from_float(available_width);
  let mut atomic_inline = TestAtomicInline;
  let space = ConstraintSpace::new(
    Some(available_width),
    block.context.style.inherited_data.direction,
  );
  let mut break_token = None;
  let mut broken = BrokenLines {
    lines: Vec::new(),
    trailing_whitespaces: Vec::new(),
    first_hang_width: LayoutUnit::ZERO,
    widths: Vec::new(),
    flags: Vec::new(),
  };

  loop {
    let mut line_breaker = LineBreaker::new(
      node,
      &data,
      LineBreakerMode::Content,
      &space,
      LineLayoutOpportunity::new(available_width),
      break_token.as_ref(),
      &mut atomic_inline,
    );
    let line_info = line_breaker.next_line();

    broken
      .trailing_whitespaces
      .push(line_breaker.trailing_whitespace);

    if line_info.results.is_empty() {
      break;
    }

    if broken.lines.is_empty() {
      broken.first_hang_width = line_info.hang_width();
    }

    break_token = line_info.break_token.clone();
    broken.widths.push(line_info.width());
    broken
      .flags
      .push((line_info.is_block_in_inline, line_info.is_empty_line));
    broken.lines.push((
      line_info
        .results
        .iter()
        .map(|result| &data.text_content[result.text_offset.clone()])
        .collect(),
      line_info
        .results
        .last()
        .map_or(0, |result| result.item.index),
    ));

    if break_token.is_none() {
      break;
    }
  }

  broken
}

fn break_lines(block: BoxRef<'_>, available_width: f32) -> Vec<(String, usize)> {
  break_lines_with_state(block, available_width).lines
}

fn texts(lines: Vec<(String, usize)>) -> Vec<String> {
  lines.into_iter().map(|(text, _)| text).collect()
}

/// A span holding `children`.
fn inline_box(children: impl Into<Vec<Node>>) -> Node {
  Node::container(children).with_class_name("span")
}

/// Blink's `InlineLayoutAlgorithmTest.TypesForBlockInInline`: the block takes a line of its own
/// between the lines before and after it, empty when only tags are on them.
#[test]
fn a_block_in_inline_takes_a_line_of_its_own() {
  let tree = render_tree(
    [inline_box([
      Node::container([Node::text("abc")]).with_class_name("block")
    ])],
    ".block { display: block }",
  );
  let broken = break_lines_with_state(tree.root(), 100.0);

  assert_eq!(texts(broken.lines), ["", "\u{FFFC}", ""]);
  assert_eq!(broken.flags, [(false, true), (true, false), (false, true)]);
}

/// Blink's `ScoreLineBreakerTest.BeforeAfter`: the text before and after a block-in-inline breaks
/// into lines of its own.
#[test]
fn text_around_a_block_in_inline_breaks_apart() {
  let tree = render_tree(
    [inline_box([
      Node::text("123 456 "),
      Node::container([]).with_class_name("block"),
      Node::text(" 789"),
    ])],
    ".block { display: block; height: 10px }",
  );
  let broken = break_lines_with_state(tree.root(), 100.0);

  assert_eq!(texts(broken.lines), ["123 456", "\u{FFFC}", "789"]);
  assert_eq!(
    broken.flags,
    [(false, false), (true, false), (false, false)]
  );
}

/// A block-in-inline with no height collapses through, so its line is empty.
#[test]
fn an_empty_block_in_inline_leaves_an_empty_line() {
  let tree = render_tree(
    [inline_box([
      Node::text("a"),
      Node::container([]).with_class_name("block"),
      Node::text("b"),
    ])],
    ".block { display: block }",
  );

  assert_eq!(
    break_lines_with_state(tree.root(), 100.0).flags,
    [(false, false), (true, true), (false, false)]
  );
}

/// A `display: contents` element has no box, and its text still breaks by its `white-space`.
#[test]
fn text_of_a_contents_element_breaks_by_its_own_style() {
  let tree = render_tree(
    [Node::container([Node::text("\t\tab")]).with_class_name("contents")],
    ".contents { display: contents; white-space: break-spaces }",
  );

  assert_eq!(texts(break_lines(tree.root(), 8.0)), ["\t", "\t", "ab"]);
}

#[test]
fn single_node() {
  let tree = render_tree([Node::text("123 456 789")], "");

  assert_eq!(texts(break_lines(tree.root(), 48.0)), ["123 456", "789"]);
  assert_eq!(texts(break_lines(tree.root(), 36.0)), ["123", "456", "789"]);
}

#[test]
fn overflow_word() {
  let tree = render_tree([Node::text("12345 678")], "");

  // The first line overflows, the last does not.
  assert_eq!(texts(break_lines(tree.root(), 24.0)), ["12345", "678"]);
  // Both overflow.
  assert_eq!(texts(break_lines(tree.root(), 12.0)), ["12345", "678"]);
}

#[test]
fn overflow_tab() {
  let tree = render_tree(
    [Node::text("12345\t\t678")],
    ".container { tab-size: 8; white-space: pre-wrap }",
  );

  assert_eq!(texts(break_lines(tree.root(), 60.0)), ["12345\t\t", "678"]);
}

/// Each tab of a run that wraps before every one of them is as wide as on a line of its own.
#[test]
fn tabs_keep_their_width_on_every_line() {
  let tree = render_tree(
    [Node::text("\t".repeat(9))],
    ".container { tab-size: 8; white-space: break-spaces }",
  );
  let broken = break_lines_with_state(tree.root(), 90.0);

  assert_eq!(broken.lines.len(), 9);
  assert!(broken.widths.iter().all(|&width| width == broken.widths[0]));
}

#[test]
fn overflow_tab_break_word() {
  let tree = render_tree(
    [Node::text("12345\t\t678")],
    ".container { tab-size: 8; white-space: pre-wrap; overflow-wrap: break-word }",
  );

  assert_eq!(texts(break_lines(tree.root(), 60.0)), ["12345\t\t", "678"]);
}

#[test]
fn overflow_atomic_inline() {
  let tree = render_tree(
    [
      Node::text("12345"),
      Node::container([]).with_class_name("atomic"),
      Node::text("678"),
    ],
    "",
  );

  assert_eq!(
    texts(break_lines(tree.root(), 48.0)),
    ["12345\u{FFFC}", "678"]
  );
  assert_eq!(
    texts(break_lines(tree.root(), 42.0)),
    ["12345", "\u{FFFC}678"]
  );
  assert_eq!(
    texts(break_lines(tree.root(), 24.0)),
    ["12345", "\u{FFFC}", "678"]
  );
  assert_eq!(
    texts(break_lines(tree.root(), 12.0)),
    ["12345", "\u{FFFC}", "678"]
  );
}

/// "456" fits, but its span's right margin does not, and nothing breaks between them.
#[test]
fn overflow_margin() {
  let tree = render_tree(
    [
      span("123 456").with_class_name("margin"),
      Node::text(" 789"),
    ],
    ".margin { display: inline; margin-right: 24px }",
  );
  let data = InlineNode::new(tree.root()).prepare_layout();
  let lines = break_lines(tree.root(), 48.0);

  assert_eq!(texts(lines.clone()), ["123", "456", "789"]);
  assert_eq!(
    data.items[lines[1].1 - 1].item_type,
    InlineItemType::CloseTag
  );

  // "456" with its margin overflows the line.
  let lines = break_lines(tree.root(), 36.0);

  assert_eq!(texts(lines.clone()), ["123", "456", "789"]);
  assert_eq!(data.items[lines[1].1].item_type, InlineItemType::CloseTag);
}

#[test]
fn overflow_after_spaces_across_elements() {
  let tree = render_tree(
    [span("12345 "), Node::text(" 1234567890123")],
    ".container { white-space: pre-wrap; overflow-wrap: break-word }",
  );

  assert_eq!(
    texts(break_lines(tree.root(), 60.0)),
    ["12345  ", "1234567890", "123"]
  );
}

/// The last word of a node wraps, and another node continues it.
#[test]
fn wrap_last_word() {
  let tree = render_tree(
    [Node::text("AAA AAA AAA "), span("BB"), Node::text(" CC")],
    "",
  );

  assert_eq!(
    texts(break_lines(tree.root(), 60.0)),
    ["AAA AAA", "AAA BB CC"]
  );
}

#[test]
fn wrap_letter_spacing() {
  let tree = render_tree(
    [Node::text("Star Wars")],
    ".container { letter-spacing: 10px }",
  );

  assert_eq!(texts(break_lines(tree.root(), 0.0)), ["Star", "Wars"]);
}

/// An element boundary inside "456789" does not break it.
#[test]
fn boundary_in_word() {
  let tree = render_tree([span("123 456"), Node::text("789 abc")], "");

  assert_eq!(
    texts(break_lines(tree.root(), 48.0)),
    ["123", "456789", "abc"]
  );
  // "456789" overflows.
  assert_eq!(
    texts(break_lines(tree.root(), 30.0)),
    ["123", "456789", "abc"]
  );
}

#[test]
fn boundary_in_first_word() {
  let tree = render_tree([span("123"), Node::text("456 789")], "");

  assert_eq!(texts(break_lines(tree.root(), 48.0)), ["123456", "789"]);
  assert_eq!(texts(break_lines(tree.root(), 30.0)), ["123456", "789"]);
  assert_eq!(texts(break_lines(tree.root(), 12.0)), ["123456", "789"]);
}

fn br() -> Node {
  Node::text("\n").with_tag_name("br")
}

#[test]
fn whitespace_state() {
  use WhitespaceState::*;

  let cases: Vec<(Vec<Node>, &str, WhitespaceState)> = vec![
    // The most common cases.
    (vec![Node::text("12")], "normal", None),
    (vec![Node::text("1234 5678")], "normal", Collapsed),
    // The builder collapses a block's trailing spaces.
    (vec![Node::text("12 ")], "normal", None),
    // `pre` and `pre-wrap` keep trailing spaces.
    (vec![Node::text("1234 5678")], "pre-wrap", Preserved),
    (vec![Node::text("12 ")], "pre", Preserved),
    (vec![Node::text("12 ")], "pre-wrap", Preserved),
    (vec![Node::text("12")], "pre", None),
    (vec![Node::text("12")], "pre-wrap", None),
    // Empty or only spaces.
    (vec![], "normal", Leading),
    (vec![Node::text(" ")], "pre", Preserved),
    (vec![Node::text(" ")], "pre-wrap", Preserved),
    // Rewinding.
    (vec![Node::text("12 34"), span("56")], "normal", Collapsed),
    (vec![Node::text("12 34"), span("56")], "pre-wrap", Preserved),
    // Atomic inlines.
    (
      vec![
        Node::text("12 "),
        Node::container([]).with_class_name("empty-atomic"),
      ],
      "normal",
      None,
    ),
    // fast/text/whitespace/inline-whitespace-wrapping-4.html
    (
      vec![
        Node::text("1234  ").with_class_name("nowrap"),
        Node::text("  5678").with_class_name("normal"),
      ],
      "pre",
      Collapsed,
    ),
  ];

  for (children, white_space, expected) in cases {
    let description = format!("{children:?} with white-space: {white_space}");
    let tree = render_tree(
      children,
      &format!(
        ".container {{ white-space: {white_space} }} \
         .empty-atomic {{ display: inline-block }} \
         .nowrap {{ display: inline; white-space: nowrap }} \
         .normal {{ display: inline; white-space: normal }}"
      ),
    );

    assert_eq!(
      break_lines_with_state(tree.root(), 30.0).trailing_whitespaces[0],
      expected,
      "{description}"
    );
  }
}

#[test]
fn trailing_space_width() {
  let cases: Vec<(Vec<Node>, &str, i32)> = vec![
    (vec![Node::text(" ")], "pre", 0),
    (vec![Node::text("   ")], "pre", 0),
    (vec![Node::text("1 ")], "pre", 0),
    (vec![Node::text("1  ")], "pre", 0),
    (vec![Node::text("1"), span(" ")], "pre", 0),
    (vec![span("1 "), Node::text(" ")], "pre", 0),
    (vec![Node::text("1"), span(" "), Node::text(" ")], "pre", 0),
    (vec![Node::text("1 "), span(" "), Node::text(" ")], "pre", 0),
    (vec![Node::text("1 \t")], "pre", 0),
    (vec![Node::text("1  \n")], "pre", 0),
    (vec![Node::text("1  "), br()], "pre", 0),
    (vec![Node::text(" ")], "pre-wrap", 0),
    (vec![Node::text("   ")], "pre-wrap", 0),
    (vec![Node::text("1 ")], "pre-wrap", 0),
    (vec![Node::text("1  ")], "pre-wrap", 0),
    (vec![Node::text("1"), span(" ")], "pre-wrap", 0),
    (vec![span("1 "), Node::text(" ")], "pre-wrap", 0),
    (
      vec![Node::text("1"), span(" "), Node::text(" ")],
      "pre-wrap",
      0,
    ),
    (
      vec![Node::text("1 "), span(" "), Node::text(" ")],
      "pre-wrap",
      0,
    ),
    (vec![Node::text("1 \t")], "pre-wrap", 0),
    (vec![Node::text("1  "), br()], "pre-wrap", 0),
    (vec![Node::text("12 1234")], "pre-wrap", 1),
    (vec![Node::text("12  1234")], "pre-wrap", 2),
    (
      vec![Node::text("12  "), br(), Node::text("1234")],
      "pre-wrap",
      0,
    ),
    (vec![Node::text("12    ")], "pre-wrap", 1),
  ];

  for (children, white_space, hanging_spaces) in cases {
    let description = format!("{children:?} with white-space: {white_space}");
    let tree = render_tree(
      children,
      &format!(".container {{ tab-size: 2; white-space: {white_space} }}"),
    );

    assert_eq!(
      break_lines_with_state(tree.root(), 30.0).first_hang_width,
      LayoutUnit::from_int(6 * hanging_spaces),
      "{description}"
    );
  }
}

/// A break before a close tag moves after it, so the tag stays on the line it closes.
#[test]
fn break_moves_after_close_tag() {
  let tree = render_tree([span("12 "), Node::text("34")], "");
  let data = InlineNode::new(tree.root()).prepare_layout();
  let lines = break_lines(tree.root(), 12.0);

  assert_eq!(texts(lines.clone()), ["12", "34"]);
  assert_eq!(data.items[lines[0].1].item_type, InlineItemType::CloseTag);
}

/// A float placed on a line narrows it.
#[test]
fn float_narrows_its_line() {
  let tree = render_tree(
    [
      Node::container([]).with_class_name("float"),
      Node::text("123 456 789"),
    ],
    ".float { float: left; width: 24px; height: 10px }",
  );

  assert_eq!(texts(break_lines(tree.root(), 60.0)), ["123", "456 789"]);
}

#[test]
fn a_long_hyphenate_character_is_shaped_once() {
  let css = format!(
    ".container {{ hyphenate-character: \"{}\" }}",
    "A".repeat(4096)
  );
  let tree = render_tree([Node::text("A\u{ad}".repeat(4096) + "A")], &css);

  assert_eq!(break_lines(tree.root(), 10.0).len(), 4097);
}

/// A tab beside a float reaches the container's next tab stop, 48px from its edge, not the
/// line's.
#[test]
fn tab_stops_count_from_the_container_edge() {
  let tree = render_tree(
    [
      Node::container([]).with_class_name("float"),
      span("\tX").with_class_name("span pre"),
    ],
    ".float { float: left; width: 18px; height: 10px } .pre { white-space: pre }",
  );

  assert_eq!(
    break_lines_with_state(tree.root(), 120.0).widths,
    [LayoutUnit::from_int(30 + 6)]
  );
}
