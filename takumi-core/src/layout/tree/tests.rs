#[cfg(feature = "fragmentation")]
use crate::{
  layout::{constraint_space::CacheSlot, inline::testing::render_tree},
  layout_unit::LayoutUnit,
};
use std::{rc::Rc, str::FromStr};

use super::{
  BoxFlags, BoxId, BoxRef, Boxes, LayoutTree, NodeOrigin, draft::RecentStyles,
  style_resolver::registered_custom_property_parent_style,
};
#[cfg(feature = "fragmentation")]
use crate::style::{
  PageName,
  rules::page_rule::{PageContext, PageKind},
};
use crate::{
  Error,
  budget::Budget,
  context::BoxStyle,
  layout::{
    constraint_space::ConstraintSpace, floats_utils::Float as LayoutFloat,
    layout_style::LayoutStyle, min_max_sizes::SizeType, node::Node,
  },
  style::{
    ComputedStyle, Direction, Display, Float, Lang, Length, LineHeight, PropertyRule,
    PropertySyntax, Style, StyleDeclaration, StyleDeclarationBlock, StyleSheet,
  },
  viewport::Viewport,
};

fn element(class: &str, children: impl Into<Vec<Node>>) -> Node {
  Node::container(children).with_class_name(class)
}

fn tree(css: &str, root: Node) -> Boxes {
  Boxes::from_node(&BoxStyle::styled(css), root)
}

#[track_caller]
fn assert_width(node: BoxRef<'_>, width: Length) {
  assert_eq!(node.context.style.box_data.width, width.into());
}

/// The margins of `node`: top, bottom and left.
fn margins(node: BoxRef<'_>) -> [f32; 3] {
  let data = &node.context.style.box_data;

  [&data.margin_top, &data.margin_bottom, &data.margin_left]
    .map(|margin| margin.to_px(node.context.cascade_sizing(), 0.0))
}

/// A style every row repeats stays shared while the rows' other styles come and go.
#[test]
fn a_style_repeated_among_many_others_stays_shared() {
  let mut recent = RecentStyles::default();
  let mut styles = Vec::new();
  let mut share = |flex_line_count| {
    recent.share(
      &mut styles,
      LayoutStyle {
        flex_line_count,
        ..LayoutStyle::default()
      },
    )
  };
  let first = share(0);

  for row in 1..=40 {
    for other in 0..12 {
      share(row * 100 + other);
    }

    assert_eq!(first, share(0), "row {row}");
  }
}

#[cfg(feature = "fragmentation")]
#[test]
fn page_root_selectors_can_still_read_descendants() {
  let root = element("root", [element("child", [])]);
  for (selector, direction) in [
    (".root", Direction::Rtl),
    (".child", Direction::Ltr),
    (".root:has(> .child)", Direction::Rtl),
    (".root:empty", Direction::Ltr),
  ] {
    let context = BoxStyle::styled(&format!(
      "@page {{ margin: 1px }} {selector} {{ direction: rtl }}"
    ));
    let page = PageContext::from_root(&context, &root);
    assert_eq!(page.direction(), direction, "{selector}");
  }
}

#[cfg(feature = "fragmentation")]
#[test]
fn a_page_context_inherits_the_first_root_element() {
  let page = |css: &str| {
    let context = BoxStyle::styled(css);
    let roots = Node::container([
      Node::text(" "),
      element("root", [element("", [])]),
      element("later", []),
    ]);
    let page = PageContext::from_initial_containing_block(&context, &roots);
    let margin = context
      .resources
      .stylesheet()
      .page_descriptors(
        Viewport::default(),
        PageKind::First,
        &PageName::default(),
        &page,
      )
      .margin
      .top;

    (
      page.direction(),
      page.sizing(Viewport::default()).font_size,
      margin,
    )
  };
  assert_eq!(
    page("@page { margin: var(--m) } .root:has(> *):has(+ .later) { --m: 8px }").2,
    Some(Length::Px(8.0))
  );
  let rules = "@page { margin: var(--m, 1px) } .later { direction: rtl; --m: 9px }";

  assert_eq!(
    page(&format!(
      "{rules} .root {{ direction: rtl; font-size: 20px; --m: 3px }}"
    )),
    (Direction::Rtl, 20.0, Some(Length::Px(3.0)))
  );
  assert_eq!(
    page(&format!(
      "{rules} .root {{ display: none; direction: rtl; font-size: 20px }}"
    )),
    (Direction::Ltr, 16.0, Some(Length::Px(1.0)))
  );
  assert_eq!(
    page(".root { direction: rtl }").0,
    Direction::Ltr,
    "without an @page rule the root is not styled"
  );
}

/// Only a container unit reads a query container, so a tree whose lengths have none builds once.
#[test]
fn only_container_units_read_a_query_container() {
  for (css, reads) in [
    ("width: calc(100% - 10px)", false),
    ("width: calc(100% - 10cqw)", true),
    ("width: 10cqw", true),
    (
      "background-image: radial-gradient(10cqw 5cqw, red, blue)",
      true,
    ),
  ] {
    let tree = tree(
      &format!(".container {{ container-type: inline-size; width: 400px }} .box {{ {css} }}"),
      element("container", [element("box", [])]),
    );

    assert_eq!(tree.reads_query_container(), reads, "{css}");
  }
}

/// A container read belongs to the box whose length read it, not to its descendants.
#[test]
fn a_container_read_stays_on_the_box_that_reads() {
  let tree = tree(
    ".container { container-type: inline-size; width: 400px } .box { width: 10cqw; font-size: 5cqw }",
    element("container", [element("box", [element("", [])])]),
  );
  let reader = tree.root().child(0);

  assert!(!tree.root().context.cascade_sizing().container_read.get());
  assert!(reader.context.cascade_sizing().container_read.get());
  assert!(
    !reader
      .child(0)
      .context
      .cascade_sizing()
      .container_read
      .get()
  );
}

#[test]
fn anonymous_box_has_no_used_border_width() {
  let anonymous = BoxStyle::for_anonymous(&BoxStyle::styled(""));
  let style = &anonymous.style;
  let zoom = anonymous.zoom();

  // `border-style` is `none`, so the initial `medium` width has a used value
  // of zero: an anonymous box reports no border it cannot render.
  for width in [
    &style.box_data.border_top_width,
    &style.box_data.border_right_width,
    &style.box_data.border_bottom_width,
    &style.box_data.border_left_width,
  ] {
    assert_eq!(width.to_used_px(zoom), 0.0);
  }
}

#[test]
fn a_flex_or_grid_item_keeps_its_computed_float_and_lays_out_without_it() {
  for (parent, item_floats) in [("flex", false), ("grid", false), ("block", true)] {
    let tree = tree(
      ".flex { display: flex } .grid { display: grid } .float { float: left }",
      element(parent, [element("float", [])]),
    );
    let child = tree.root().child(0);
    let layout_float = child.layout_style().float;

    assert_eq!(child.context.style.base_data.float, Float::Left, "{parent}");
    assert_eq!(layout_float != LayoutFloat::None, item_floats, "{parent}");
  }
}

#[test]
fn a_registered_length_inherits_as_the_px_its_parent_computes() {
  let tree = tree(
    "@property --g { syntax: ' <length> '; inherits: true; initial-value: 0px }
     @property --h { syntax: '<length>'; inherits: true; initial-value: 3px }
     @property --w { syntax: '*'; inherits: true }
     .p { font-size: 20px; --g: .5em; --w: .5em }
     .c { font-size: 2em; margin-top: var(--g); margin-bottom: var(--h); margin-left: var(--w) }",
    element("p", [element("c", [])]),
  );
  let child = tree.root().child(0);

  assert_eq!(
    child.context.style.custom_properties.get("--g").as_deref(),
    Some("10px")
  );
  assert_eq!(margins(child), [10.0, 3.0, 20.0]);
}

#[test]
fn lh_reads_the_elements_own_font_size_and_line_height() {
  let tree = tree(
    ".p { font-size: 16px; line-height: 2 }
     .c { font-size: 20px; margin-top: 1lh }
     .u { line-height: 1.5 }
     .e { line-height: 150% }",
    element(
      "p",
      [element("c u", []), element("c e", []), element("c", [])],
    ),
  );
  let tops: Vec<_> = tree
    .root()
    .children()
    .map(|child| margins(child)[0])
    .collect();

  assert_eq!(tops, [30.0, 30.0, 40.0]);
}

#[test]
fn a_line_height_reads_lh_from_its_parent_once() {
  let tree = tree(
    ".p { font-size: 16px; line-height: 2 }
     .c { font-size: 20px; line-height: calc(2lh - 2em) }",
    element("p", [element("c", [])]),
  );
  let child = tree.root().child(0);

  assert_eq!(
    child.context.style.inherited_data.line_height,
    LineHeight::Length(Length::Px(24.0))
  );
  assert_eq!(child.context.cascade_sizing().line_height, 24.0);
}

#[test]
fn a_display_contents_element_gives_its_children_to_its_parent() {
  let context = BoxStyle::styled(
    ".flex { display: flex } .contents { display: contents; color: red; float: left } \
     .abs { position: absolute }",
  );
  let ids = |node: BoxRef<'_>| -> Vec<String> {
    node
      .children()
      .filter_map(|child| child.node.as_ref()?.id().map(str::to_owned))
      .collect()
  };

  let nested = element("contents", [element("", []).with_id("b")]);
  let unboxed = element(
    "contents abs",
    [
      element("", []).with_id("a"),
      nested,
      Node::image("missing.png")
        .with_id("image")
        .with_class_name("contents"),
    ],
  );
  let tree = Boxes::from_node(
    &context,
    element("flex", [unboxed, element("", []).with_id("c")]),
  );

  assert_eq!(ids(tree.root()), ["a", "b", "c"]);

  for item in tree.root().children() {
    assert!(item.flags.contains(BoxFlags::FLEX_OR_GRID_ITEM));
    assert_eq!(item.context.style.base_data.display, Display::Block);
  }

  let colors: Vec<_> = tree
    .root()
    .children()
    .map(|item| item.context.current_color())
    .collect();

  assert_eq!(colors[0], colors[1]);
  assert_ne!(colors[1], colors[2]);

  let root = Boxes::from_node(
    &context,
    element("contents", [element("", []).with_id("child")]),
  );

  assert_eq!(root.root().context.style.base_data.display, Display::Block);
  assert_eq!(ids(root.root()), ["child"]);

  let runs = Boxes::from_node(
    &context,
    element(
      "flex",
      [
        Node::text("a"),
        element("contents", [Node::text("b")]),
        Node::text("c").with_class_name("element"),
        element("contents", [Node::text(" ")]),
        Node::text(" "),
      ],
    ),
  );
  let items: Vec<_> = runs.root().children().collect();

  assert_eq!(items.len(), 2);
  assert_eq!(items[0].children().count(), 2);
  assert!(matches!(items[0].origin, NodeOrigin::Anonymous));
}

/// What `parent` passes to its children under the registrations of `stylesheet`.
fn registered(parent: &ComputedStyle, stylesheet: &StyleSheet) -> ComputedStyle {
  registered_custom_property_parent_style(
    parent,
    &stylesheet.active_registrations(Viewport::default()),
  )
  .into_owned()
}

#[test]
fn a_registered_custom_property_inherits_as_its_last_rule_says() {
  type Rules = &'static [(bool, Option<&'static str>)];
  let cases: [(Option<&str>, Rules, Option<&str>); 6] = [
    (Some("50px"), &[(false, Some("10px"))], Some("10px")),
    (Some("50px"), &[(true, Some("10px"))], Some("50px")),
    (None, &[(true, Some("10px"))], Some("10px")),
    (
      None,
      &[(true, Some("10px")), (true, Some("20px"))],
      Some("20px"),
    ),
    (
      Some("50px"),
      &[(false, Some("10px")), (true, Some("20px"))],
      Some("50px"),
    ),
    (None, &[(false, Some("10px")), (true, None)], None),
  ];

  for (value, rules, inherited) in cases {
    let mut parent = ComputedStyle::default();

    if let Some(value) = value {
      parent.custom_properties.set("--box-size", value.to_owned());
    }

    let stylesheet = StyleSheet::from(
      rules
        .iter()
        .map(|&(inherits, initial_value)| PropertyRule {
          name: "--box-size".to_owned(),
          syntax: PropertySyntax::Universal,
          inherits,
          initial_value: initial_value.map(str::to_owned),
          media_queries: Vec::new(),
        })
        .collect::<Vec<_>>(),
    );

    assert_eq!(
      registered(&parent, &stylesheet)
        .custom_properties
        .get("--box-size")
        .as_deref(),
      inherited,
      "{value:?} {rules:?}"
    );
  }
}

/// An `@property` registration is what decides whether a name inherits, even
/// for the `--tw-*` names the utility engine also writes.
#[test]
fn a_registered_tw_property_reaches_the_child() {
  let stylesheet = StyleSheet::from(vec![PropertyRule {
    name: "--tw-gradient-from-position".to_owned(),
    syntax: "<length-percentage>".parse().unwrap(),
    inherits: false,
    initial_value: Some("0%".to_owned()),
    media_queries: Vec::new(),
  }]);
  let child = ComputedStyle::from_parent(&registered(&ComputedStyle::default(), &stylesheet));

  assert_eq!(
    child
      .custom_properties
      .get("--tw-gradient-from-position")
      .as_deref(),
    Some("0%")
  );
}

/// A value its syntax does not take is invalid at computed-value time.
#[test]
fn a_registered_custom_property_takes_the_values_of_its_syntax() {
  for (syntax, initial, value, computed) in [
    ("<length>", "10px", "red", "10px"),
    ("<time>", "150ms", "2s", "2s"),
    (
      "<transform-function>",
      "translate(10px, 20px)",
      "rotate(45deg)",
      "rotate(45deg)",
    ),
    (
      "<image>",
      "linear-gradient(red, blue)",
      "url(hero.png)",
      "url(\"hero.png\")",
    ),
  ] {
    let stylesheet = StyleSheet::parse(&format!(
      "@property --p {{ syntax: '{syntax}'; inherits: false; initial-value: {initial} }}"
    ))
    .expect("stylesheet parses");
    let style = Style::default().with(StyleDeclaration::CustomProperty(
      "--p".to_owned(),
      value.to_owned(),
    ));

    assert_eq!(
      style
        .inherit(&registered(&ComputedStyle::default(), &stylesheet))
        .custom_properties
        .get("--p")
        .as_deref(),
      Some(computed)
    );
  }
}

#[test]
fn registered_custom_property_initial_value_applies_through_var_resolution() {
  let stylesheet = StyleSheet::parse(
    "@property --box-size { syntax: '<length>'; inherits: false; initial-value: 10px }",
  )
  .expect("stylesheet parses");
  let mut style = Style::default();

  style.append_block(StyleDeclarationBlock::from_str("width: var(--box-size)").unwrap());

  let resolved = style.inherit(&registered(&ComputedStyle::default(), &stylesheet));

  assert_eq!(resolved.box_data.width, Length::Px(10.0).into());
}

/// `:dir()` matches HTML's directionality: the `dir` of the nearest element that sets one, and
/// left to right where none does.
#[test]
fn dir_pseudo_class_matches_the_nearest_dir_attribute() {
  let tree = tree(
    ":dir(ltr) { width: 10px } :dir(rtl) { width: 20px } :dir(sideways) { height: 5px }",
    element(
      "",
      [
        element("", [Node::text("inherits")]).with_dir(Direction::Rtl),
        element("", [element("", [Node::text("deeper")])]).with_dir(Direction::Rtl),
      ],
    ),
  );
  let root = tree.root();

  assert_width(root, Length::Px(10.0));
  assert_width(root.child(0), Length::Px(20.0));
  assert_width(root.child(1).child(0), Length::Px(20.0));
  assert_eq!(root.context.style.box_data.height, Length::Auto.into());
}

#[test]
fn lang_pseudo_class_matches_the_nearest_ancestor_or_self_lang_attribute() {
  let tree = tree(
    ":lang(zh-Hant) { width: 10px } :lang(ja) { width: 20px }",
    element(
      "",
      [
        // No `lang` of its own, so `:lang(zh-Hant)` walks up to the root to match.
        element("", [Node::text("inherits")]),
        element("", [Node::text("overrides")]).with_lang(Lang::parse("ja").unwrap()),
      ],
    )
    .with_lang(Lang::parse("zh-Hant").unwrap()),
  );

  assert_width(tree.root(), Length::Px(10.0));
  assert_width(tree.root().child(0), Length::Px(10.0));
  assert_width(tree.root().child(1), Length::Px(20.0));
}

/// Blink's `Element::ComputeInheritedLanguage` reaches the document's language past the root.
#[test]
fn lang_pseudo_class_matches_the_document_language_without_a_lang_attribute() {
  let context = BoxStyle::styled(":lang(fr) { width: 10px }")
    .with_style(ComputedStyle::root(Lang::parse("fr").ok(), None));
  let tree = Boxes::from_node(
    &context,
    element(
      "",
      [
        element("", [Node::text("inherits")]),
        element("", [Node::text("overrides")]).with_lang(Lang::parse("en").unwrap()),
      ],
    ),
  );

  assert_width(tree.root(), Length::Px(10.0));
  assert_width(tree.root().child(0), Length::Px(10.0));
  assert_width(tree.root().child(1), Length::Auto);
}

#[test]
fn rem_follows_the_document_root_only_when_the_tree_is_a_document() {
  let content = element("", [element("child", [])]).with_id("root");

  for (root, margin) in [
    (content.clone(), 16.0),
    (content.with_tag_name("html"), 32.0),
  ] {
    let tree = tree(
      "#root { font-size: 32px } .child { margin-top: 1rem }",
      root,
    );

    assert_eq!(margins(tree.root().child(0))[0], margin);
  }
}

#[test]
fn boxes_under_parents_with_equal_inherited_values_share_a_style() {
  let row = |class: &str| element(class, [element("cell", []), element("inherits", [])]);
  let tree = tree(
    ".a { width: 10px } .b { width: 20px } .cell { height: 5px } .inherits { width: inherit }",
    element("", [row("a"), row("b")]),
  );
  let (first, second) = (tree.root().child(0), tree.root().child(1));

  assert!(Rc::ptr_eq(
    &first.child(0).context.resolved,
    &second.child(0).context.resolved
  ));
  assert_width(first.child(1), Length::Px(10.0));
  assert_width(second.child(1), Length::Px(20.0));
}

/// The alternative text of each box of the first child's `::before`, its content `content`.
fn alternative_texts(content: &str) -> Vec<Option<Rc<str>>> {
  let paragraph = element("", [])
    .with_tag_name("p")
    .with_attributes([("data-label".into(), "Item".into())].into());
  let tree = tree(
    &format!(
      "div {{ counter-reset: n 4 }} p::before {{ counter-increment: n; content: {content} }}"
    ),
    element("", [paragraph]).with_tag_name("div"),
  );

  tree
    .root()
    .child(0)
    .child(0)
    .children()
    .map(|child| child.alternative_text.clone())
    .collect()
}

#[test]
fn boxes_share_one_alternative_text() {
  assert_eq!(alternative_texts(r#""x""#), [None]);
  assert_eq!(alternative_texts(r#""x" / """#), [Some("".into())]);
  assert_eq!(
    alternative_texts(r#"url(a.png) "x" / attr(data-label) " " counter(n) counters(n, ".")"#),
    [Some("Item 55".into()), Some("Item 55".into())]
  );

  let shared = alternative_texts(r#"url(a.png) "x" / "y""#);

  assert!(matches!(shared.as_slice(), [Some(a), Some(b)] if Rc::ptr_eq(a, b)));
}

#[test]
fn an_inline_table_lays_out_with_its_collapsed_borders() {
  let root = tree(
    ".t { display: inline-table; border-collapse: collapse; padding: 8px }
     .c { display: table-cell; width: 40px; border: 4px solid }",
    element("", [element("t", [element("c", [])])]),
  );
  let table = root.root().child(0);
  let cell = table.table().expect("table").sections[0].rows[0]
    .cells()
    .next()
    .expect("cell")
    .node;
  let style = root.get(cell).layout_style();

  assert!(style.size.width.is_auto());
  assert_eq!(style.border.left, 2.0);
}

#[test]
fn a_cached_size_and_a_layout_each_spend_one_call() {
  let boxes = tree("", element("", []));
  let mut layout = LayoutTree::new(&boxes);
  let space = ConstraintSpace::new(None, Direction::Ltr);

  layout.work = Budget::new(2);
  for _ in 0..2 {
    layout.min_max_sizes(BoxId::ROOT, &space, SizeType::Content);
  }
  assert_eq!(layout.work.remaining(), Ok(0));
  assert!(layout.results.check_limits().is_ok());

  layout.layout(BoxId::ROOT, &space);
  assert!(matches!(
    layout.results.check_limits(),
    Err(Error::Layout(message)) if message == "the document takes too much layout work"
  ));
}

#[cfg(feature = "fragmentation")]
#[test]
fn a_box_measured_many_times_counts_once_in_the_release_batch() {
  let boxes = tree("", element("", []));
  let mut layout = LayoutTree::new(&boxes);
  layout.start_releases();
  for _ in 0..2 {
    layout.note_measured(BoxId::ROOT);
  }
  assert_eq!(layout.measured.len(), 1);
  layout.release_unplaced();
  assert!(layout.measured.is_empty());
}

#[cfg(feature = "fragmentation")]
#[test]
fn a_flex_line_measures_the_baselines_of_its_grid_item() {
  let boxes = render_tree(
    [Node::container([Node::text("text")]).with_class_name("grid")],
    ".container { display: flex } .grid { display: grid; height: 48px }",
  );
  let mut layout = LayoutTree::new(&boxes);
  let mut space = ConstraintSpace::new(Some(LayoutUnit::from_int(96)), Direction::Ltr);
  space.is_new_formatting_context = true;
  space.cache_slot = CacheSlot::Measure;
  let measured = layout.layout(BoxId::ROOT, &space);

  space.cache_slot = CacheSlot::Layout;
  let placed = layout.layout(BoxId::ROOT, &space);
  assert_ne!(placed.first_baseline, Some(placed.size.block_size));
  assert_eq!(measured.first_baseline, placed.first_baseline);
  assert_eq!(measured.last_baseline, placed.last_baseline);
}

#[test]
fn repeated_rows_keep_their_own_cells_and_columns() {
  let row = |text: &str, tag: &str| {
    element(
      "row",
      [
        Node::text("same").with_tag_name("td"),
        Node::text(text).with_tag_name(tag),
      ],
    )
    .with_tag_name("tr")
  };
  let boxes = tree(
    ".table { display: table } .group { display: table-row-group }
     .row { display: table-row } td, th { display: table-cell }
     .column { display: table-column } .row:nth-child(even) td { background: blue }",
    element(
      "",
      [element(
        "table",
        [
          element("column", []),
          element(
            "group",
            [
              row("one", "td"),
              row("two", "td"),
              row("a much wider value", "td"),
              row("four", "th"),
            ],
          ),
        ],
      )],
    ),
  );
  let table = boxes.root().child(0);
  let rows = &table.table().expect("table").sections[0].rows;
  assert_eq!(rows[2].template, rows[0].node);
  assert_eq!(rows[1].template, rows[1].node);
  assert_eq!(rows[3].template, rows[3].node);
  let cell = rows[2].cells().nth(1).expect("second column");
  assert_eq!(
    boxes.get(cell.node).get().own_text(),
    Some("a much wider value")
  );
  assert_eq!(table.table_cell_column(cell.node), Some(1));
}
