use std::{collections::BTreeMap, sync::Arc};

use crate::{
  context::{BoxStyle, RenderResources},
  fonts::shaping::testing::{GEIST, register},
  geometry::{AvailableSpace, ComputedLayout, Point, Size},
  layout::{
    node::Node,
    table::rows::ROWSPAN_ROW_VISITS,
    tree::{BoxId, BoxRef, Boxes, LayoutResults},
  },
  painter::{COLUMN_BACKGROUND_SECTION_VISITS, TableDecorations},
  resources::font::Fonts,
  scene::Scene,
  style::{SizingContext, StyleSheet},
  viewport::Viewport,
};

const STYLESHEET: &str = r"
  .table { display: table; font-family: Geist; font-size: 16px; line-height: 20px; border-spacing: 0 }
  .thead { display: table-header-group }
  .tbody { display: table-row-group }
  .tfoot { display: table-footer-group }
  .tr { display: table-row }
  .td { display: table-cell }
  .caption { display: table-caption }
  .colgroup { display: table-column-group }
  .col { display: table-column }
  .flex { display: flex }
  .block { display: block }
";

fn table_boxes(root: Node, css: &str) -> Boxes {
  let stylesheet = StyleSheet::parse(&format!("{STYLESHEET}{css}")).expect("stylesheet parses");
  let mut fonts = Fonts::default();

  register(&mut fonts, GEIST, "Geist");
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

/// Each box with an id, laid out 400px wide.
fn boxes(root: Node, css: &str) -> BTreeMap<String, Placed> {
  let root = table_boxes(root, css);
  let results = LayoutResults::compute(
    &root,
    Size {
      width: AvailableSpace::Definite(400.0),
      height: AvailableSpace::MaxContent,
    },
  );
  let mut boxes = BTreeMap::new();

  collect(root.root(), BoxId::ROOT, Point::ZERO, &results, &mut boxes);
  boxes
}

/// A box with an id, laid out.
#[derive(Debug)]
struct Placed {
  /// Its border box's top-left in the root's space.
  origin: Point<f32>,
  layout: ComputedLayout,
  /// Whether layout hid it, as a collapsed row or a hidden empty cell.
  hidden: bool,
}

/// Adds each box with an id under `node`, whose container starts at `origin`.
fn collect(
  node: BoxRef<'_>,
  node_id: BoxId,
  origin: Point<f32>,
  results: &LayoutResults,
  boxes: &mut BTreeMap<String, Placed>,
) {
  let layout = results.layout(node_id);
  let at = origin + layout.location;

  if let Some(id) = node.node.as_ref().and_then(|node| node.id()) {
    boxes.insert(
      id.to_owned(),
      Placed {
        origin: at,
        layout,
        hidden: results.is_hidden_for_paint(node_id),
      },
    );
  }
  for child in results.children_of(node) {
    collect(child, child.id, at, results, boxes);
  }
}

/// A box of `class_name` holding `children`.
fn part(class_name: &str, children: impl IntoIterator<Item = Node>) -> Node {
  Node::container(children.into_iter().collect::<Vec<_>>()).with_class_name(class_name)
}

fn table(rows: impl IntoIterator<Item = Node>) -> Node {
  part("table", rows).with_id("table")
}

fn row(cells: impl IntoIterator<Item = Node>) -> Node {
  part("tr", cells)
}

fn cell(id: &str, class_name: &str) -> Node {
  part(&format!("td {class_name}"), [Node::text(id)]).with_id(id)
}

/// A `td` element with `attributes`, as markup builds it.
fn td(id: &str, class_name: &str, attributes: &[(&str, &str)]) -> Node {
  cell(id, class_name).with_tag_name("td").with_attributes(
    attributes
      .iter()
      .map(|&(name, value)| (name.into(), value.into()))
      .collect(),
  )
}

/// An empty block of `class_name` with an id.
fn block(id: &str, class_name: &str) -> Node {
  part(&format!("block {class_name}"), []).with_id(id)
}

/// Asserts `facts` of [`boxes`], such as `a.x=30 a.width=60`.
#[track_caller]
fn check(root: Node, css: &str, facts: &str) {
  let boxes = boxes(root, css);

  for fact in facts.split_whitespace() {
    let (subject, expected) = fact.split_once('=').expect("a value");
    let (id, name) = subject.split_once('.').expect("a box");
    let Placed {
      origin,
      layout,
      hidden,
    } = &boxes[id];
    let actual = match name {
      "x" => origin.x,
      "y" => origin.y,
      "width" => layout.size.width,
      "height" => layout.size.height,
      "border-top" => layout.border.top,
      "border-right" => layout.border.right,
      "border-bottom" => layout.border.bottom,
      "border-left" => layout.border.left,
      "hidden" => f32::from(u8::from(*hidden)),
      _ => panic!("no {name}"),
    };

    assert!(
      (actual - expected.parse::<f32>().expect("a number")).abs() <= 0.01,
      "{fact}, got {actual}"
    );
  }
}

fn assert_close(actual: f32, expected: f32) {
  assert!(
    (actual - expected).abs() <= 0.01,
    "expected {expected}, got {actual}"
  );
}

#[test]
fn a_flex_box_in_a_row_lays_out_in_an_anonymous_cell() {
  let boxes = boxes(
    table([row([
      Node::container([Node::text("flex")])
        .with_class_name("flex")
        .with_id("flex"),
      cell("b", ""),
    ])]),
    ".td { padding: 3px }",
  );
  let flex = &boxes["flex"].layout;

  assert!(flex.size.width > 0.0 && flex.size.height > 0.0, "{flex:?}");
}

#[test]
fn the_header_lays_out_first_and_the_footer_last() {
  check(
    table([
      part("tfoot", [row([cell("foot", "")])]),
      part("tbody", [row([cell("body", "")])]),
      part("thead", [row([cell("head", "")])]),
    ]),
    "",
    "head.y=0 body.y=20 foot.y=40",
  );
}

#[test]
fn captions_lay_out_above_and_below_the_grid() {
  check(
    table([
      part("caption bottom", [Node::text("after")]).with_id("after"),
      row([cell("a", "")]),
      part("caption", [Node::text("before")]).with_id("before"),
    ]),
    ".bottom { caption-side: bottom }",
    "before.y=0 a.y=20 after.y=40",
  );
}

#[test]
fn a_positioned_table_places_its_cells_and_the_absolute_boxes_in_them() {
  check(
    table([row([
      Node::container([block("abs", "abs")]).with_class_name("td"),
      cell("b", ""),
    ])])
    .with_class_name("table relative"),
    ".relative { position: relative } .b { width: 40px } \
     .abs { position: absolute; left: 7px; top: 5px; width: 10px; height: 20px }",
    "b.height=20 abs.x=7 abs.y=5 abs.height=20",
  );
}

#[test]
fn a_middle_cell_centers_its_content() {
  check(
    table([row([
      part("td", [block("tall", "tall")]),
      part("td middle", [block("short", "short")]),
    ])]),
    ".tall { height: 60px } .short { height: 20px } .middle { vertical-align: middle }",
    "short.y=20",
  );
}

/// A percentage-height child moves its baseline-aligned cell's synthesized baseline once the row
/// grows, so the row finds its baseline from the cell laid out at the row's size and leaves the
/// child at the top of the content box.
#[test]
fn a_percentage_height_child_fills_its_baseline_cell() {
  check(
    table([row([part("td padded", [block("child", "fill")])])]),
    ".table { height: 100px } .padded { padding: 5px 0 10px } .fill { height: 100% }",
    "child.y=5 child.height=85",
  );
}

/// The row publishes the baseline it found again for a percentage-height child, which gives the
/// table its first baseline: the end of the cell's content box, not the top of the row.
#[test]
fn a_table_takes_its_baseline_from_a_recomputed_row_baseline() {
  let boxes = boxes(
    Node::container([
      table([row([part("td padded", [block("child", "fill")])])]).with_id("table"),
      Node::container([Node::text("b")])
        .with_class_name("block")
        .with_id("b"),
    ])
    .with_class_name("flex baseline"),
    ".table { height: 100px } .padded { padding: 5px 0 10px } .fill { height: 100% } \
     .baseline { align-items: baseline }",
  );

  assert_close(boxes["table"].origin.y, 0.0);
  assert!(
    boxes["b"].origin.y > 60.0,
    "b sits at {}",
    boxes["b"].origin.y
  );
}

#[test]
fn align_content_outranks_vertical_align() {
  check(
    table([row([
      part("td", [block("tall", "tall")]),
      part("td end", [block("short", "short")]),
    ])]),
    ".tall { height: 60px } .short { height: 20px } .end { vertical-align: top; align-content: end }",
    "short.y=40",
  );
}

#[test]
fn a_hidden_child_of_a_row_takes_no_column() {
  check(
    table([row([
      cell("a", "narrow"),
      block("gone", "gone"),
      cell("b", "narrow"),
    ])]),
    ".narrow { width: 30px; padding: 0 } .gone { display: none }",
    "b.x=30 table.width=60",
  );
}

#[test]
fn a_cell_inside_a_cell_lays_out_in_an_anonymous_table() {
  let boxes = boxes(
    table([row([part("td", [cell("inner", "")]).with_id("outer")])]),
    "",
  );
  let (outer, inner) = (&boxes["outer"], &boxes["inner"]);

  assert!(inner.layout.size.width > 0.0);
  assert!(outer.layout.size.height >= inner.layout.size.height);
}

#[test]
fn colspan_and_rowspan_cover_columns_and_rows() {
  check(
    table([
      row([
        td("tall", "narrow", &[("rowspan", "2")]),
        td("wide", "", &[("colspan", "2")]),
      ]),
      row([cell("b", "narrow"), cell("c", "narrow")]),
    ]),
    ".td { padding: 0 } .narrow { width: 30px }",
    "b.x=30 c.x=60 wide.width=60 wide.height=20 b.height=20 tall.height=40",
  );
}

#[test]
fn jsx_camel_case_span_counts_the_same_as_the_html_attribute() {
  let wide_width = |name: &str| {
    let boxes = boxes(
      table([
        row([td("wide", "", &[(name, "2")])]),
        row([cell("b", "narrow"), cell("c", "narrow")]),
      ]),
      ".td { padding: 0 } .narrow { width: 30px }",
    );

    boxes["wide"].layout.size.width
  };

  assert_close(wide_width("colSpan"), 60.0);
  assert_close(wide_width("colspan"), 60.0);
}

#[test]
fn spans_on_a_box_that_is_not_a_td_are_ignored() {
  check(
    table([
      row([cell("a", "").with_attributes(BTreeMap::from([("colspan".into(), "2".into())]))]),
      row([cell("b", "narrow"), cell("c", "narrow")]),
    ]),
    ".td { padding: 0 } .narrow { width: 30px }",
    "a.width=30",
  );
}

#[test]
fn oversized_spans_clamp() {
  let boxes = boxes(
    table([row([
      td("a", "", &[("colspan", "65535")]),
      td("b", "", &[("colspan", "65535")]),
    ])]),
    "",
  );

  assert!(boxes["b"].origin.x >= boxes["a"].origin.x + boxes["a"].layout.size.width - 0.01);
}

#[test]
fn a_rowspan_ends_with_its_row_group() {
  check(
    table([
      part("thead", [row([td("head", "", &[("rowspan", "3")])])]),
      part("tbody", [row([cell("body", "")])]),
    ]),
    "",
    "head.height=20 body.y=20",
  );
}

#[test]
fn a_cells_declared_width_sizes_its_column() {
  check(
    table([row([cell("a", "wide")]), row([cell("b", "")])]),
    ".td { padding: 0 } .wide { width: 80px }",
    "b.width=80",
  );
}

#[test]
fn a_column_element_sizes_its_column() {
  check(
    table([
      part("colgroup", [part("col wide", [])]),
      row([cell("a", ""), cell("b", "")]),
    ]),
    ".td { padding: 0 } .wide { width: 120px }",
    "a.width=120 b.x=120",
  );
}

#[test]
fn border_spacing_insets_the_edges_and_separates_the_cells() {
  check(
    table([
      row([cell("a", "narrow"), cell("b", "narrow")]),
      row([cell("c", "narrow"), cell("d", "narrow")]),
    ])
    .with_class_name("table spaced"),
    ".spaced { border-spacing: 4px 6px } .td { padding: 0 } .narrow { width: 10px }",
    "a.x=4 a.y=6 b.x=18 c.y=32 table.width=32 table.height=58",
  );
}

#[test]
fn the_column_width_decides_whether_one_line_gives_the_row_its_height() {
  let root = table([row([
    part("td", [Node::text("Example Example")]).with_id("words")
  ])]);
  let css = ".td { line-height: 20px; padding: 3px 5px; border: 1px solid }";

  for (width, facts) in [("300px", "words.height=28"), ("1px", "words.height=48")] {
    check(
      root.clone(),
      &format!("{css} .table {{ width: {width} }}"),
      facts,
    );
  }
}

/// An empty inline box beside the text takes the cell through a layout of its own.
#[test]
fn a_cell_of_one_line_sits_where_its_layout_would_put_it() {
  let measured = |css: &str, extra: bool| {
    let mut children = vec![Node::text("one line")];

    children.extend(extra.then(|| part("inline", [])));
    let root = table([row([
      part("td small", children).with_id("small"),
      part("td big", [Node::text("Ag")]).with_id("big"),
    ])]);

    boxes(
      root,
      &format!(
        ".table {{ line-height: normal }} .inline {{ display: inline }} \
         .big {{ font-size: 30px }} .small {{ {css} }}"
      ),
    )
    .into_iter()
    .map(|(id, placed)| (id, placed.layout.location, placed.layout.size))
    .collect::<Vec<_>>()
  };

  for css in [
    "",
    "min-height: 90px",
    "height: 90px; box-sizing: border-box; padding: 7px",
    "max-height: 5px",
    "height: 50%",
    "padding: 10% 3px",
    "border: 3px solid; padding: 1px 2px 3px 4px",
    "line-height: 0",
    "line-height: 3",
    "vertical-align: middle",
    "vertical-align: bottom",
    "vertical-align: baseline; padding-top: 20px",
    "text-align: right; letter-spacing: 2px",
    "text-indent: 40px",
    "white-space: pre-wrap",
    "white-space: nowrap; width: 1px",
    "width: 1px",
    "word-break: break-all; width: 1px",
    "direction: rtl",
    "font-size: 50px",
  ] {
    assert_eq!(measured(css, false), measured(css, true), "{css}");
  }
}

#[test]
fn a_fixed_table_shares_its_width_evenly() {
  check(
    table([row([cell("a", ""), cell("bbbbbbbb", ""), cell("c", "")])])
      .with_class_name("table fixed"),
    ".fixed { table-layout: fixed; width: 300px }",
    "a.width=100 bbbbbbbb.width=100 c.width=100",
  );
}

#[test]
fn a_fixed_table_reads_widths_from_its_first_row_only() {
  check(
    table([
      row([cell("a", "narrow"), cell("b", "")]),
      row([cell("c", "wide"), cell("d", "")]),
    ])
    .with_class_name("table fixed"),
    ".fixed { table-layout: fixed; width: 300px } .td { padding: 0 } .narrow { width: 50px } .wide { width: 200px }",
    "c.width=50 d.width=250",
  );
}

#[test]
fn a_fixed_table_without_a_width_lays_out_automatically() {
  check(
    table([row([cell("a", "narrow")]), row([cell("b", "wide")])]).with_class_name("table fixed"),
    ".fixed { table-layout: fixed } .td { padding: 0 } .narrow { width: 50px } .wide { width: 200px }",
    "a.width=200",
  );
}

#[test]
fn a_collapsed_line_carries_one_border_split_between_its_cells() {
  let boxes = boxes(
    table([row([cell("a", "bordered"), cell("b", "bordered")])]).with_class_name("table collapse"),
    ".collapse { border-collapse: collapse } .bordered { border: 2px solid black; padding: 0 }",
  );
  let (a, b) = (&boxes["a"], &boxes["b"]);

  assert_close(a.layout.border.right, 1.0);
  assert_close(b.layout.border.left, 1.0);
  assert_close(b.origin.x, a.origin.x + a.layout.size.width);
}

#[test]
fn the_wider_border_wins_a_collapsed_line() {
  check(
    table([
      row([cell("a", "bordered heavy")]),
      row([cell("b", "bordered")]),
    ])
    .with_class_name("table collapse"),
    ".collapse { border-collapse: collapse } .bordered { border: 2px solid black } .heavy { border-bottom-width: 6px }",
    "b.border-top=3",
  );
}

#[test]
fn a_hidden_border_clears_a_collapsed_line() {
  check(
    table([row([cell("a", "bordered hidden"), cell("b", "bordered")])])
      .with_class_name("table collapse"),
    ".collapse { border-collapse: collapse } .bordered { border: 2px solid black } .hidden { border-right-style: hidden }",
    "b.border-left=0",
  );
}

#[test]
fn a_rows_border_collapses_into_its_cells() {
  check(
    table([
      row([cell("a", "")]),
      row([cell("b", "")]).with_class_name("tr ruled"),
    ])
    .with_class_name("table collapse"),
    ".collapse { border-collapse: collapse } .ruled { border-top: 4px solid black }",
    "b.border-top=2 a.border-bottom=2",
  );
}

#[test]
fn a_collapsed_row_takes_no_height() {
  check(
    table([
      row([cell("a", "")]),
      row([cell("b", "")])
        .with_class_name("tr collapsed")
        .with_id("collapsed"),
      row([cell("c", "")]),
    ]),
    ".collapsed { visibility: collapse }",
    "collapsed.hidden=1 b.hidden=1 a.y=0 a.height=20 c.y=20",
  );
}

#[test]
fn a_cell_is_hidden_only_if_all_its_columns_collapse() {
  check(
    table([
      part("colgroup", [part("col collapsed", []), part("col", [])]),
      row([cell("a", ""), cell("b", "")]),
      row([td("span", "", &[("colspan", "2")])]),
    ]),
    ".collapsed { visibility: collapse }",
    "a.hidden=1 b.hidden=0 span.hidden=0",
  );
}

#[test]
fn an_empty_cell_hides_under_empty_cells_hide() {
  check(
    table([row([part("td", []).with_id("empty"), cell("full", "")])]).with_class_name("table hide"),
    ".hide { empty-cells: hide }",
    "empty.hidden=1 full.hidden=0",
  );
}

#[test]
fn a_right_to_left_table_starts_its_columns_on_the_right() {
  check(
    table([row([cell("a", "narrow"), cell("b", "narrow")])]).with_class_name("table rtl"),
    ".rtl { direction: rtl } .td { padding: 0 } .narrow { width: 30px }",
    "a.x=30 b.x=0",
  );
}

#[test]
fn a_table_height_grows_its_rows() {
  check(
    table([row([cell("a", "")]), row([cell("b", "")])]).with_class_name("table tall"),
    ".tall { height: 200px }",
    "a.height=100 b.y=100",
  );
}

#[test]
fn a_table_of_columns_alone_lays_out() {
  check(table([part("col", [])]), "", "table.width=0");
}

#[test]
fn columns_and_their_group_paint_into_cells_in_both_sections() {
  let two_cells = || row([part("td", []), part("td", [])]);
  let root = table([
    part(
      "colgroup",
      [part("col first", []).with_id("first"), part("col", [])],
    )
    .with_id("group"),
    part("thead", [two_cells()]),
    part("tbody", [two_cells()]),
  ]);
  let css = "
    .td { width: 20px; height: 10px }
    .colgroup { background: blue }
    .first { background: red }
  ";
  let scene =
    Scene::lay_out(table_boxes(root, css), Viewport::default(), false).expect("table lays out");
  let mut backgrounds = BTreeMap::new();

  scene.view().for_each_paint(|paint| {
    if let TableDecorations::Table { columns, .. } =
      TableDecorations::of(&scene.boxes, &scene.results, paint).expect("table decorations")
    {
      for column in columns {
        let id = column
          .node
          .node
          .as_ref()
          .and_then(|node| node.id())
          .expect("column id");
        let cells: Vec<_> = column
          .cells
          .iter()
          .map(|background| {
            let cell = background.cell;
            (
              cell.offset.x,
              cell.offset.y,
              cell.size.width,
              cell.size.height,
            )
          })
          .collect();
        backgrounds.insert(id.to_owned(), cells);
      }
    }
  });

  assert_eq!(
    backgrounds["first"],
    [(0.0, 0.0, 20.0, 10.0), (0.0, 10.0, 20.0, 10.0)]
  );
  assert_eq!(
    backgrounds["group"],
    [
      (0.0, 0.0, 20.0, 10.0),
      (20.0, 0.0, 20.0, 10.0),
      (0.0, 10.0, 20.0, 10.0),
      (20.0, 10.0, 20.0, 10.0)
    ]
  );
}

#[test]
fn column_backgrounds_visit_each_row_group_once() {
  const COLUMNS: usize = 20;
  const GROUPS: usize = 50;

  let columns = part("colgroup", (0..COLUMNS).map(|_| part("col painted", [])));
  let groups = (0..GROUPS).map(|_| part("tbody", [row((0..COLUMNS).map(|_| part("td", [])))]));
  let root = table(std::iter::once(columns).chain(groups));
  let css = ".td { width: 20px; height: 10px } .painted { background: red }";
  let scene =
    Scene::lay_out(table_boxes(root, css), Viewport::default(), false).expect("table lays out");

  COLUMN_BACKGROUND_SECTION_VISITS.set(0);
  scene.view().for_each_paint(|paint| {
    if paint.node_id == BoxId::ROOT {
      let TableDecorations::Table { columns, .. } =
        TableDecorations::of(&scene.boxes, &scene.results, paint).expect("table decorations")
      else {
        panic!("expected table decorations");
      };
      assert_eq!(columns.len(), COLUMNS);
      assert!(columns.iter().all(|column| column.cells.len() == GROUPS));
    }
  });
  assert_eq!(COLUMN_BACKGROUND_SECTION_VISITS.replace(0), GROUPS);
}

/// Cells whose rows are tall enough share one sum of them.
#[test]
fn spanning_cells_that_need_nothing_sum_each_row_once() {
  const ROWS: usize = 200;
  let spanning = (0..100).map(|index| td(&format!("s{index}"), "", &[("rowspan", "0")]));
  let rows = std::iter::once(row(spanning)).chain((1..ROWS).map(|_| row([])));

  ROWSPAN_ROW_VISITS.set(0);
  boxes(table(rows), "");
  // The table lays its rows out twice.
  assert!(ROWSPAN_ROW_VISITS.replace(0) <= 2 * ROWS);
}

/// A cell that grows its rows leaves the sums above it, so the next one sums its own rows.
#[test]
fn spanning_cells_that_grow_their_rows_sum_their_own_rows() {
  const CELLS: usize = 100;
  let rows = (0..CELLS).flat_map(|index| {
    let tall = td(&format!("t{index}"), "tall", &[("rowspan", "2")]);

    [
      row([tall, cell(&format!("a{index}"), "")]),
      row([cell(&format!("b{index}"), "")]),
    ]
  });

  ROWSPAN_ROW_VISITS.set(0);
  boxes(table(rows), ".tall { height: 100px }");
  assert!(ROWSPAN_ROW_VISITS.replace(0) <= 10 * CELLS);
}

/// A row of 150,000 columns and a border in the last row leave the row between without edges.
#[test]
fn a_row_without_borders_keeps_no_collapsed_edges() {
  let wide = row((0..150).map(|index| td(&index.to_string(), "", &[("colspan", "1000")])));
  let root = table_boxes(
    table([wide, row([]), row([cell("last", "ruled")])]).with_class_name("table collapse"),
    ".collapse { border-collapse: collapse; table-layout: fixed; width: 64px } .ruled { border: 1px solid }",
  );
  let borders = root.root().table_borders().expect("a table has borders");

  assert!(borders.set_edges(1).is_empty());
  assert!(borders.edge_count() > 300_000);
}

/// Cells far to the right push the grid past the array, and leave the near borders as they were.
#[test]
fn borders_past_the_array_are_the_ones_the_array_holds() {
  let near_borders = |far_cells: usize| {
    let far = (0..far_cells).map(|index| td(&format!("f{index}"), "", &[("colspan", "1000")]));
    let first = [cell("a", "ruled"), cell("b", "ruled")]
      .into_iter()
      .chain(far);
    let root = table_boxes(
      table([row(first), row([cell("c", "ruled")])]).with_class_name("table collapse"),
      ".collapse { border-collapse: collapse } .ruled { border: 1px solid }",
    );
    let borders = root.root().table_borders().expect("a table has borders");
    let near: Vec<_> = (0..3)
      .flat_map(|row| {
        borders
          .set_edges(row)
          .into_iter()
          .take_while(|&column| column < 6)
          .map(|column| {
            let index = row * borders.edges_per_row + column;

            (
              row,
              column,
              borders.border_width(index),
              borders.can_paint(index),
            )
          })
          .collect::<Vec<_>>()
      })
      .collect();

    (near, borders.edge_count())
  };
  let (in_array, small) = near_borders(1);
  let (past_array, large) = near_borders(600);

  assert!(small < 1 << 20 && large > 1 << 20);
  assert!(!in_array.is_empty());
  assert_eq!(in_array, past_array);
}

#[test]
fn sparse_table_allocates_no_blocks_for_empty_rows() {
  let wide = row((0..150).map(|_| td("", "", &[("colspan", "1000")])));
  let root = table_boxes(
    table([
      wide,
      row([]),
      row([]),
      row([]),
      row([cell("last", "ruled")]),
    ])
    .with_class_name("table collapse"),
    ".collapse { border-collapse: collapse; table-layout: fixed; width: 64px } .ruled { border: 1px solid }",
  );
  let borders = root.root().table_borders().unwrap();
  for row in 1..4 {
    assert_eq!(borders.block_count(row), 0);
  }
  assert_eq!(borders.block_count(4), 1);
}

#[test]
fn collapsed_border_blocks_cover_only_occupied_parts_of_a_row() {
  let first = row([td("a", "", &[("colspan", "1000"), ("rowspan", "530")])]);
  let rows = std::iter::once(first)
    .chain((1..531).map(|_| row([])))
    .chain([row([cell("last", "ruled")])]);
  let root = table_boxes(
    table(rows).with_class_name("table collapse"),
    ".collapse { border-collapse: collapse; table-layout: fixed; width: 64px } .ruled { border: 1px solid }",
  );
  let borders = root.root().table_borders().unwrap();
  assert_eq!(borders.block_count(1), 2000_usize.div_ceil(64));
  assert_eq!(borders.block_count(530), 0);
}

#[test]
fn a_middle_line_uses_the_padding_inside_the_outer_column_gaps() {
  let root = table([row([cell("short", ""), cell("tall", "tall")])]);
  let css = ".table { width: 300px; border-spacing: 10px 0 }
             .td { vertical-align: middle; padding: 5% 0 0 }
             .tall { height: 50px; box-sizing: border-box }";
  let scene =
    Scene::lay_out(table_boxes(root, css), Viewport::default(), false).expect("table lays out");
  let mut line = None;
  scene.view().for_each_paint(|paint| {
    let node = paint.resolve(&scene.boxes);
    if node.node.as_ref().and_then(|node| node.id()) == Some("short") {
      let items = scene
        .results
        .fragment_items(paint.node_id, paint.fragment_index)
        .expect("cell text");
      line = items.line_boxes().first().copied();
    }
  });
  // The 280px between the outer gaps gives 14px of padding, leaving 36px for the 20px line.
  assert_eq!(line, Some((8.0, 28.0)));
}

#[test]
fn a_wider_last_cell_sizes_every_repeated_row() {
  let width = |texts: &[&str]| {
    let root = table(
      texts
        .iter()
        .map(|&text| row([Node::text(text).with_tag_name("td").with_class_name("td")])),
    );
    boxes(root, ".table { width: 1px }")["table"]
      .layout
      .size
      .width
  };
  let wide = "Unbreakable";
  assert!(width(&[wide]) > width(&["a"]));
  assert_eq!(width(&["a", "a", wide]), width(&[wide]));
}
