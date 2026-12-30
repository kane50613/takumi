use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::{
  context::{BoxStyle, ResolvedStyle},
  form_control::has_attribute,
  geometry::{Point, Size},
  layout::{
    counters::{CounterDirectives, LIST_ITEM, saturate},
    layout_style::LayoutLength,
    node::{HtmlTag, Node, html_integer::parse_integer, resolve_image},
    tree::{BoxBuilder, BoxFlags, DraftId, LayoutBox, NodeOrigin},
  },
  layout_unit::LayoutUnit,
  matching::MatchedDeclarationsView,
  style::{
    BackgroundImage, ComputedStyle, Direction, Display, Length, ListStylePosition, ListStyleType,
    TextWrapMode, WhiteSpaceCollapse,
  },
};

/// Blink's `kCMarkerPaddingPx`: the gap between a marker image and the item's content.
const MARKER_GAP_PX: f32 = 7.0;

/// Blink's `kCUAMarkerMarginEm`: the gap an inside symbol keeps from the
/// content that follows it on the line.
const INSIDE_SYMBOL_GAP_EM: f32 = 1.0;

/// Blink's `kClosureMarkerMarginEm`: the gap an inside disclosure triangle keeps.
const INSIDE_DISCLOSURE_GAP_EM: f32 = 0.4;

/// Blink's `DisclosureSymbolSize`, in ems.
const DISCLOSURE_SYMBOL_SIZE_EM: f32 = 0.66;

/// The marker box of a `display: list-item` box, per css-lists-3 §3: Blink's
/// `LayoutOutsideListMarker`, an atomic inline, or `LayoutInsideListMarker`, an inline box.
pub(super) fn list_marker(
  builder: &mut BoxBuilder,
  item_context: &BoxStyle,
  ordinal: i32,
) -> Option<DraftId> {
  let direction = item_context.style.inherited_data.direction;
  let position = item_context.style.inherited_data.list_style_position;
  let style_type = &item_context.style.misc_inherited1_data.list_style_type;
  let image = available_marker_image(item_context);
  let has_image = image.is_some();
  let mut resolved = item_context.resolve_pseudo_style(&MatchedDeclarationsView::default());
  let font_size = resolved.cascade_sizing().to_css(resolved.font_size());
  let style = &mut resolved.style;

  match position {
    ListStylePosition::Outside => {
      // Blink's `AdjustStyleForMarker`: an outside marker is a block container that does not
      // break and keeps its trailing spaces.
      let inherited = style.inherited_data_mut();

      inherited.white_space_collapse = WhiteSpaceCollapse::Preserve;
      inherited.text_wrap_mode = TextWrapMode::NoWrap;
      style.base_data_mut().display = Display::InlineBlock;
    }
    ListStylePosition::Inside => {
      let (margin_start, margin_end) = inline_margins_for_inside(has_image, style_type, font_size);
      let box_data = style.box_data_mut();
      let (start, end) =
        direction.inline_sides(&mut box_data.margin_left, &mut box_data.margin_right);

      *start = margin_start;
      *end = margin_end;
      style.base_data_mut().display = Display::Inline;
    }
  }

  let mut context = BoxStyle::from_resolved(item_context, Rc::new(resolved));

  if position == ListStylePosition::Inside {
    context
      .text_decorations
      .clone_from(&item_context.text_decorations);
  }

  let content = match image {
    Some(image) => marker_image(builder, &context, image),
    None => {
      let text = style_type.marker_text(ordinal, direction)?;

      if style_type.is_symbolic() {
        builder.anonymous_text_item(&context, text.trim_end().to_owned())
      } else {
        builder.anonymous_text_item(&context, text)
      }
    }
  };
  let mut marker = LayoutBox::new(context, NodeOrigin::Marker, Some(Node::container([])));

  // Blink's `LayoutOutsideListMarker` lays its content out in lines, an image marker's too.
  if position == ListStylePosition::Outside {
    marker.flags |= BoxFlags::FORCES_INLINE_LAYOUT;
  }

  Some(builder.push(marker, vec![content]))
}

/// Blink's `InlineMarginsForInside`: the marker box's inline-start and inline-end margins.
fn inline_margins_for_inside(
  has_image: bool,
  style_type: &ListStyleType,
  font_size: f32,
) -> (Length, Length) {
  if has_image {
    return (Length::zero(), Length::Px(MARKER_GAP_PX));
  }

  match style_type {
    ListStyleType::DisclosureOpen | ListStyleType::DisclosureClosed => (
      Length::zero(),
      Length::Px(INSIDE_DISCLOSURE_GAP_EM * font_size),
    ),
    _ if style_type.is_symbolic() => (
      Length::Px(-1.0),
      Length::Px(INSIDE_SYMBOL_GAP_EM * font_size),
    ),
    _ => (Length::zero(), Length::zero()),
  }
}

/// Blink's `ListMarker::InlineMarginsForOutside`: the inline-start and inline-end margins that
/// hang an outside marker `marker_inline_size` wide outside its list item.
pub(crate) fn inline_margins_for_outside(
  context: &BoxStyle,
  marker_inline_size: LayoutUnit,
) -> (LayoutUnit, LayoutUnit) {
  let style_type = &context.style.misc_inherited1_data.list_style_type;

  if available_marker_image(context).is_some() {
    let gap = LayoutUnit::from_float(MARKER_GAP_PX);

    return (-marker_inline_size - gap, gap);
  }
  if !style_type.is_symbolic() {
    return (-marker_inline_size, LayoutUnit::ZERO);
  }

  let Some(ascent) = primary_font_ascent(context) else {
    return (LayoutUnit::ZERO, LayoutUnit::ZERO);
  };
  let offset = match style_type {
    ListStyleType::DisclosureOpen | ListStyleType::DisclosureClosed => {
      disclosure_symbol_size(context)
    }
    _ => LayoutUnit::from_int(ascent * 2 / 3),
  };
  let gap = offset + LayoutUnit::from_float(MARKER_GAP_PX) + LayoutUnit::from_int(1);

  (-gap, gap - marker_inline_size)
}

/// Blink's `FontMetrics::Ascent` of the primary font, in whole px.
fn primary_font_ascent(context: &BoxStyle) -> Option<i32> {
  context
    .primary_font_metrics(&context.style, context.font_size())
    .map(|metrics| metrics.ascent as i32)
}

/// Blink's `DisclosureSymbolSize`.
fn disclosure_symbol_size(context: &ResolvedStyle) -> LayoutUnit {
  LayoutUnit::from_float(context.font_size() * DISCLOSURE_SYMBOL_SIZE_EM)
}

/// Blink's `ListMarker::WidthOfSymbol`: the width a symbol marker, painted as a shape, takes.
pub(crate) fn width_of_symbol(context: &BoxStyle) -> LayoutUnit {
  let Some(ascent) = primary_font_ascent(context) else {
    return LayoutUnit::ZERO;
  };

  match context.style.misc_inherited1_data.list_style_type {
    ListStyleType::DisclosureOpen | ListStyleType::DisclosureClosed => {
      disclosure_symbol_size(context)
    }
    _ => LayoutUnit::from_int((ascent * 2 / 3 + 1) / 2 + 2),
  }
}

/// The shape Blink's `TextFragmentPainter::PaintSymbol` paints a symbol marker as.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum SymbolShape {
  /// `disc`: a filled ellipse.
  Disc,
  /// `circle`: an ellipse stroked 1px wide.
  Circle,
  /// `square`: a filled rectangle.
  Square,
  /// `disclosure-open` and `disclosure-closed`: a filled triangle.
  Disclosure(DisclosureOrientation),
}

/// Blink's `GetDisclosureOrientation` in `horizontal-tb`, the only writing mode takumi lays out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisclosureOrientation {
  /// Toward the inline end of right-to-left text.
  Left,
  /// Toward the inline end of left-to-right text.
  Right,
  /// Toward the block end.
  Down,
}

/// A symbol marker's shape and where it paints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SymbolMarker {
  pub(crate) shape: SymbolShape,
  /// Blink's `RelativeSymbolMarkerRect` top-left, from the marker text's start on its baseline.
  pub(crate) offset: Point<f32>,
  /// The side of that rect, which is square.
  pub(crate) side: f32,
}

impl SymbolMarker {
  /// Blink's `ListMarker::RelativeSymbolMarkerRect` for marker text in `context`.
  pub(crate) fn of(context: &BoxStyle) -> Option<Self> {
    let style = &context.style;
    let shape = match style.misc_inherited1_data.list_style_type {
      ListStyleType::Disc => SymbolShape::Disc,
      ListStyleType::Circle => SymbolShape::Circle,
      ListStyleType::Square => SymbolShape::Square,
      ListStyleType::DisclosureOpen => SymbolShape::Disclosure(DisclosureOrientation::Down),
      ListStyleType::DisclosureClosed => {
        SymbolShape::Disclosure(match style.inherited_data.direction {
          Direction::Ltr => DisclosureOrientation::Right,
          Direction::Rtl => DisclosureOrientation::Left,
        })
      }
      _ => return None,
    };
    let ascent = primary_font_ascent(context)?;
    let (offset, side) = match shape {
      SymbolShape::Disclosure(_) => {
        let side = disclosure_symbol_size(context).to_float();

        (Point { x: 0.0, y: -side }, side)
      }
      _ => {
        let top = 3 * (ascent - ascent * 2 / 3) / 2;

        (
          Point {
            x: 1.0,
            y: (top - ascent) as f32,
          },
          ((ascent * 2 / 3 + 1) / 2) as f32,
        )
      }
    };

    Some(Self {
      shape,
      offset,
      side,
    })
  }
}

/// css-lists-3 §3.1: an image that is not available leaves the counter style
/// to draw the marker. Only URL images qualify.
fn available_marker_image(item_context: &BoxStyle) -> Option<BackgroundImage> {
  let image = item_context
    .style
    .misc_inherited1_data
    .list_style_image
    .image()?;
  let BackgroundImage::Url(url) = image else {
    return None;
  };

  resolve_image(url, &item_context.resources).ok()?;
  Some(image.clone())
}

/// A marker image at its natural size.
fn marker_image(builder: &mut BoxBuilder, context: &BoxStyle, image: BackgroundImage) -> DraftId {
  let item = builder.anonymous_image_item(context, image);

  if let Some(layout_style) = builder.layout_style_mut(item) {
    layout_style.max_size = Size::all(LayoutLength::Auto);
  }

  item
}

/// Blink's [`ListItemOrdinal`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/html/list_item_ordinal.cc)
/// values of the items one list encloses, numbered in document order as `CalcValue` numbers them
/// with `CSSListCounterAccounting` off.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ListItemOrdinals {
  /// An `ol`'s `InitialCounter`, `None` for any other list.
  initial_counter: Option<i32>,
  /// Whether the list is an `ol` with `reversed`, which numbers its items down.
  reversed: bool,
  /// Whether `initial_counter` is the item count, which an `ol` with `reversed` and no `start`
  /// takes from [`ListItemCounts`].
  counts_items: bool,
  /// The value of the item numbered last.
  previous: Option<i32>,
  items: i32,
}

/// How many items each `ol` with `reversed` and no `start` encloses, by source order: Blink's
/// `InitialCounterForReversedOrderedList`, which a first render tree build counts.
pub(super) type ListItemCounts = FxHashMap<usize, i32>;

impl ListItemOrdinals {
  /// The ordinals of the items `node` encloses, a list owner or the parent of items that no list
  /// owner encloses, at `source_order`.
  pub(super) fn new(node: &Node, source_order: usize, counts: &ListItemCounts) -> Self {
    if !node.is_element(HtmlTag::Ol) {
      return Self::default();
    }

    let reversed = has_attribute(node, "reversed");
    let start = attribute_number(node, "start");
    let counts_items = reversed && start.is_none();
    let initial_counter = match start {
      Some(start) => start,
      None if reversed => counts.get(&source_order).copied().unwrap_or_default(),
      None => 1,
    };

    Self {
      initial_counter: Some(initial_counter),
      reversed,
      counts_items,
      ..Self::default()
    }
  }

  /// Whether `ListItemOrdinal::IsInReversedOrderedList` holds for the items.
  pub(super) fn reversed(&self) -> bool {
    self.reversed
  }

  /// An `ol`'s `InitialCounter`.
  pub(super) fn initial_counter(&self) -> Option<i32> {
    self.initial_counter
  }

  /// Numbers the next item, `node` with `style`: Blink's `ListItemOrdinal::CalcValue`.
  pub(super) fn next_value(&mut self, node: &Node, style: &ComputedStyle) -> i32 {
    let directives = CounterDirectives::of(style, LIST_ITEM);
    let value = if directives.has_set() {
      directives.combined_value()
    } else if let Some(explicit_value) = explicit_value(node) {
      explicit_value
    } else {
      let value_step = if directives.has_increment() {
        directives.combined_value()
      } else if self.reversed {
        -1
      } else {
        1
      };
      let base_value = match (self.previous, self.initial_counter) {
        (Some(previous), _) => i64::from(previous),
        (None, Some(initial_counter)) => {
          i64::from(initial_counter) + if self.reversed { 1 } else { -1 }
        }
        (None, None) => 0,
      };

      saturate(base_value + i64::from(value_step))
    };

    self.previous = Some(value);
    self.items = self.items.saturating_add(1);
    value
  }

  /// Records the item count of an `ol` with `reversed` and no `start` at `source_order`.
  pub(super) fn record_count(&self, source_order: usize, counts: &mut ListItemCounts) {
    if self.counts_items {
      counts.insert(source_order, self.items);
    }
  }
}

/// Blink's `ListItemOrdinal::IsListOwner`: an `ol`, `ul`, or `menu`, or a box with style
/// containment, which the counting of the items inside it does not cross.
pub(super) fn is_list_owner(node: &Node, style: &ComputedStyle) -> bool {
  matches!(
    node.html_tag(),
    Some(HtmlTag::Ol | HtmlTag::Ul | HtmlTag::Menu)
  ) || style.contains_style()
}

/// Whether the tree holds an `ol` with `reversed` and no `start`, which numbers its items from
/// their count.
pub(super) fn counts_list_items(root: &Node) -> bool {
  root.subtree().any(|node| {
    node.is_element(HtmlTag::Ol)
      && has_attribute(node, "reversed")
      && attribute_number(node, "start").is_none()
  })
}

/// An `li`'s `value`, which `HTMLLIElement::ParseValue` gives its ordinal.
pub(super) fn explicit_value(node: &Node) -> Option<i32> {
  node
    .is_element(HtmlTag::Li)
    .then(|| attribute_number(node, "value"))
    .flatten()
}

fn attribute_number(node: &Node, name: &str) -> Option<i32> {
  node.attribute(name).and_then(parse_integer)
}

#[cfg(test)]
mod tests {
  use std::{collections::BTreeMap, sync::Arc};

  use crate::{
    context::{BoxStyle, RenderResources},
    layout::{
      node::{Node, NodeKind},
      tree::{BoxRef, Boxes, NodeOrigin},
    },
    resources::font::Fonts,
    style::{SizingContext, StyleSheet, ToCss},
    viewport::Viewport,
  };

  fn attributes(pairs: &[(&str, &str)]) -> BTreeMap<Box<str>, Box<str>> {
    pairs
      .iter()
      .map(|(name, value)| ((*name).into(), (*value).into()))
      .collect()
  }

  fn render_tree(root: Node, css: &str) -> Boxes {
    let stylesheet = StyleSheet::parse(css).expect("stylesheet parses");
    let fonts = Fonts::default();
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(fonts.snapshot())
        .stylesheet(Arc::new(stylesheet))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::default())
        .build(),
    );

    Boxes::from_node(&context, root)
  }

  fn text_runs(node: BoxRef<'_>) -> Vec<String> {
    let mut collected: Vec<String> = node.anonymous_text_content.clone().into_iter().collect();

    for child in node.children() {
      collected.extend(text_runs(child));
    }

    collected
  }

  /// Every marker in the tree, in document order.
  fn collect_markers(node: BoxRef<'_>, collected: &mut Vec<String>) {
    if node.origin == NodeOrigin::Marker {
      collected.extend(text_runs(node));
      return;
    }

    for child in node.children() {
      collect_markers(child, collected);
    }
  }

  fn markers(root: Node, css: &str) -> Vec<String> {
    let mut collected = Vec::new();
    collect_markers(render_tree(root, css).root(), &mut collected);
    collected
  }

  fn first_child(node: BoxRef<'_>) -> BoxRef<'_> {
    node.child(0)
  }

  fn marker_of(node: BoxRef<'_>) -> BoxRef<'_> {
    node.marker().expect("marker")
  }

  fn item(children: impl Into<Vec<Node>>) -> Node {
    Node::container(children).with_class_name("item")
  }

  const LIST_CSS: &str = ".list { list-style-type: decimal } .item { display: list-item }";

  #[test]
  fn a_marker_image_inherits_the_lengths_of_the_box_that_sets_it() {
    let css = ".list { font-size: 10px; list-style-image: linear-gradient(red 1em, blue 2rem) } \
               .item { display: list-item; font-size: 40px }";
    let tree = render_tree(
      Node::container([item([Node::text("one")])]).with_class_name("list"),
      css,
    );
    let image = first_child(tree.root())
      .context
      .style
      .misc_inherited1_data
      .list_style_image
      .to_css_string();

    assert!(image.contains("10px") && image.contains("32px"), "{image}");
  }

  /// A 1x1 PNG, so the marker image resolves without a registered resource.
  const PIXEL_DATA_URI: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

  #[test]
  fn items_are_numbered_in_document_order() {
    let list = Node::container([item([]), item([]), item([])]).with_class_name("list");

    assert_eq!(markers(list, LIST_CSS), ["1. ", "2. ", "3. "]);
  }

  /// Blink's `ListItemOrdinal::IsListItem` counts an item only with a layout object, which
  /// nothing inside `display: none` gets.
  #[test]
  fn an_item_inside_a_hidden_element_takes_no_number() {
    let list = Node::container([
      item([]),
      Node::container([item([])]).with_class_name("hidden"),
      item([]),
    ])
    .with_class_name("list")
    .with_tag_name("ol");
    let css = format!("{LIST_CSS} .hidden {{ display: none }}");

    assert_eq!(markers(list, &css), ["1. ", "2. "]);
  }

  #[test]
  fn a_nested_list_restarts_at_one() {
    let list = Node::container([
      item([]),
      item([Node::container([item([]), item([])]).with_class_name("list")]),
    ])
    .with_class_name("list");

    assert_eq!(markers(list, LIST_CSS), ["1. ", "2. ", "1. ", "2. "]);
  }

  /// A list element encloses its items, so a wrapper inside one keeps counting.
  #[test]
  fn a_wrapper_element_does_not_restart_the_count() {
    let list = Node::container([
      item([]),
      Node::container([item([]), item([])]).with_class_name("block"),
    ])
    .with_class_name("list")
    .with_tag_name("ol");
    let css = format!("{LIST_CSS} .block {{ display: block }}");

    assert_eq!(markers(list, &css), ["1. ", "2. ", "3. "]);
  }

  fn li(attributes_of: &[(&str, &str)]) -> Node {
    item([])
      .with_tag_name("li")
      .with_attributes(attributes(attributes_of))
  }

  fn ol(items: impl Into<Vec<Node>>, attributes_of: &[(&str, &str)]) -> Node {
    Node::container(items)
      .with_class_name("list")
      .with_tag_name("ol")
      .with_attributes(attributes(attributes_of))
  }

  #[test]
  fn start_and_value_attributes_move_the_count() {
    let list = ol([li(&[]), li(&[("value", "9")]), li(&[])], &[("start", "3")]);

    assert_eq!(markers(list, LIST_CSS), ["3. ", "9. ", "10. "]);
  }

  /// `HTMLOListElement::ParseAttribute` reads `start` on an `ol` alone, and
  /// `HTMLLIElement::ParseValue` reads `value` on an `li` alone.
  #[test]
  fn start_and_value_apply_only_to_ol_and_li() {
    let list = Node::container([
      item([]).with_attributes(attributes(&[("value", "9")])),
      item([]),
    ])
    .with_class_name("list")
    .with_attributes(attributes(&[("start", "3")]));

    assert_eq!(markers(list, LIST_CSS), ["1. ", "2. "]);
  }

  /// `InitialCounter` of an `ol` with `reversed` and no `start` is its item count.
  #[test]
  fn a_reversed_list_counts_down_from_its_item_count() {
    let list = ol([li(&[]), li(&[]), li(&[])], &[("reversed", "")]);

    assert_eq!(markers(list, LIST_CSS), ["3. ", "2. ", "1. "]);
  }

  #[test]
  fn a_reversed_list_counts_down_from_start_and_past_a_value() {
    let list = ol(
      [li(&[]), li(&[("value", "10")]), li(&[])],
      &[("reversed", ""), ("start", "5")],
    );

    assert_eq!(markers(list, LIST_CSS), ["5. ", "10. ", "9. "]);
  }

  /// A nested list's items are not the outer list's, so the outer count leaves them out.
  #[test]
  fn a_reversed_list_counts_only_its_own_items() {
    let nested = ol([li(&[]), li(&[])], &[]);
    let list = ol(
      [li(&[]), item([nested]).with_tag_name("li")],
      &[("reversed", "")],
    );

    assert_eq!(markers(list, LIST_CSS), ["2. ", "1. ", "1. ", "2. "]);
  }

  /// `IsListOwner` stops counting at a box with style containment, which numbers its own items.
  #[test]
  fn style_containment_numbers_its_own_items() {
    let scope = Node::container([li(&[]), li(&[])]).with_class_name("scope");
    let list = ol([li(&[]), scope, li(&[])], &[]);
    let css = format!("{LIST_CSS} .scope {{ display: block; contain: style }}");

    assert_eq!(markers(list, &css), ["1. ", "1. ", "2. ", "2. "]);
  }

  /// `CalcValue` takes an item's `counter-set` or `counter-increment` of `list-item`.
  #[test]
  fn list_item_counter_properties_move_the_count() {
    let list = ol(
      [
        li(&[]),
        li(&[]).with_class_name("item set"),
        li(&[]),
        li(&[]).with_class_name("item step"),
      ],
      &[],
    );
    let css = format!(
      "{LIST_CSS} .set {{ counter-set: list-item 7 }} .step {{ counter-increment: list-item 5 }}"
    );

    assert_eq!(markers(list, &css), ["1. ", "7. ", "8. ", "13. "]);
  }

  /// A wrapper is not a list, so its `start` leaves the enclosing count alone.
  #[test]
  fn a_wrapper_start_attribute_does_not_restart_the_count() {
    let list = Node::container([
      item([]),
      Node::container([item([])])
        .with_class_name("block")
        .with_attributes(attributes(&[("start", "9")])),
    ])
    .with_class_name("list")
    .with_tag_name("ol");
    let css = format!("{LIST_CSS} .block {{ display: block }}");

    assert_eq!(markers(list, &css), ["1. ", "2. "]);
  }

  /// The outside marker stays the item's first child however deep its first line sits, as
  /// Blink's `::marker` does; the item places it beside that line.
  #[test]
  fn a_nested_block_chain_leaves_the_marker_on_the_item() {
    let paragraph = Node::container([Node::text("hello")]).with_class_name("block");
    let list = Node::container([item(
      [Node::container([paragraph]).with_class_name("block")],
    )])
    .with_class_name("list");
    let css = format!("{LIST_CSS} .block {{ display: block }}");

    let tree = render_tree(list, &css);
    let item = first_child(tree.root());

    assert_eq!(text_runs(marker_of(item)), ["1. "]);
    assert!(first_child(item.child(1)).marker().is_none());
  }

  /// A container item's marker reads the item's container sizes, as its `::before` does: Blink's
  /// `DetermineStartingElement` starts a pseudo-element's container lookup at its originating
  /// element.
  #[test]
  fn a_container_items_marker_reads_the_item() {
    let list = Node::container([item([])]).with_class_name("list");
    let css = format!(
      "{LIST_CSS} .list {{ margin: 0cqw }} .item {{ container-type: inline-size; width: 400px }}"
    );
    let tree = render_tree(list, &css);

    assert_eq!(
      marker_of(first_child(tree.root()))
        .context
        .cascade_sizing()
        .container_size
        .width,
      Some(400.0)
    );
  }

  #[test]
  fn a_none_counter_style_generates_no_marker() {
    let list = Node::container([item([])]).with_class_name("list");
    let css = ".list { list-style-type: none } .item { display: list-item }";

    assert!(markers(list, css).is_empty());
  }

  /// A text list item folds its text into the item node, and the marker still
  /// has to come first.
  #[test]
  fn a_folded_text_item_keeps_the_marker_first() {
    let list =
      Node::container([Node::text("line 1").with_class_name("item")]).with_class_name("list");

    let tree = render_tree(list, LIST_CSS);
    let item = first_child(tree.root());

    assert_eq!(text_runs(marker_of(item)), ["1. "]);
    assert!(
      matches!(
        item.node.as_ref().map(|node| &node.kind),
        Some(NodeKind::Text(text)) if text.text == "line 1"
      ),
      "the item's own text was moved instead of staying put"
    );
  }

  fn block_only_item(css: &str) -> Boxes {
    let list = Node::container([item([
      Node::container([Node::text("hello")]).with_class_name("block")
    ])])
    .with_class_name("list");

    render_tree(list, css)
  }

  /// An outside marker beside block-level content is the item's own child, which the item places
  /// against its first block's baseline.
  #[test]
  fn a_block_only_item_keeps_its_outside_marker() {
    let tree = block_only_item(&format!("{LIST_CSS} .block {{ display: block }}"));
    let item = first_child(tree.root());

    assert_eq!(text_runs(marker_of(item)), ["1. "]);
  }

  /// An inside marker is the item's own content, so it keeps its place before
  /// the block instead of joining that block's line.
  #[test]
  fn an_inside_marker_stays_outside_the_block_child() {
    let tree = block_only_item(&format!(
      "{LIST_CSS} .block {{ display: block }} .item {{ list-style-position: inside }}"
    ));
    let item = first_child(tree.root());

    assert!(
      item.marker().is_none(),
      "the marker joined the block's line"
    );
    assert_eq!(text_runs(marker_of(first_child(item))), ["1. "]);
  }

  /// css-lists-3 §3.1: an unavailable image leaves the counter style to draw.
  #[test]
  fn an_unavailable_marker_image_falls_back_to_the_counter() {
    let list = Node::container([item([])]).with_class_name("list");
    let css = format!("{LIST_CSS} .list {{ list-style-image: url(missing.png) }}");

    assert_eq!(markers(list, &css), ["1. "]);
  }

  /// An image marker replaces the counter style, even when that style is `none`.
  #[test]
  fn a_marker_image_becomes_an_image_child() {
    let list = Node::container([item([])]).with_class_name("list");
    let css = format!(
      ".list {{ list-style: none url({PIXEL_DATA_URI}) }} \
       .item {{ display: list-item; font-size: 20px }}"
    );
    let css = css.as_str();

    let tree = render_tree(list, css);
    let marker_image = first_child(marker_of(first_child(tree.root())));

    assert!(marker_image.anonymous_text_content.is_none());
    assert!(matches!(
      marker_image.node.as_ref().map(|node| &node.kind),
      Some(NodeKind::Image(_))
    ));
  }

  /// A gradient is not an available marker image, so the counter style draws.
  #[test]
  fn a_gradient_marker_image_falls_back_to_the_counter() {
    let list = Node::container([item([])]).with_class_name("list");
    let css = ".list { list-style-image: radial-gradient(red, blue) }                .item { display: list-item; list-style-type: decimal }";

    assert_eq!(markers(list, css), ["1. "]);
  }

  #[test]
  fn start_and_value_take_the_integer_html_reads() {
    let list = ol(
      [li(&[]), li(&[("value", "9px")]), li(&[])],
      &[("start", "3.")],
    );

    assert_eq!(markers(list, LIST_CSS), ["3. ", "9. ", "10. "]);
  }
}
