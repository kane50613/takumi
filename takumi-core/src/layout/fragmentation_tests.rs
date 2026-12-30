//! Block fragmentation across pages, after Blink's `fragmentation_test.cc`.

use std::{collections::BTreeMap, sync::Arc};

use crate::{
  Error,
  context::{BoxStyle, RenderResources},
  fonts::shaping::testing::{GEIST, register},
  geometry::{PathCommand, Point, Size},
  layout::{
    node::Node,
    page_sizes::{PageSizer, PageSizes},
    paged_layout::PagedLayout,
    paged_layout_oracles as oracles,
    tree::{BoxId, BoxRef, Boxes, LayoutResults, LayoutTree},
  },
  page_stream::{PageStream, SETTLED_PAGES},
  paint_property::ClipKind,
  resources::font::Fonts,
  scene::{NodePaint, PagedScene, PaintItemKind, Scene},
  style::{SizingContext, StyleSheet},
  viewport::Viewport,
};

/// One fragment of a box with an id: the page it is on and its border box there.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
  page: usize,
  origin: Point<f32>,
  height: f32,
}

const STYLESHEET: &str = "
  p {
    display: block; margin: 0; font-family: Geist; font-size: 16px; line-height: 20px;
    white-space: pre-line
  }
  .block { display: block } .inline { display: inline } .grid { display: grid }
  .flex { display: flex } .column { display: flex; flex-direction: column }
  .row { display: flex; flex-wrap: wrap } .full { width: 100% }
  .table { display: table } .caption { display: table-caption }
  .thead { display: table-header-group } .tbody { display: table-row-group }
  .tfoot { display: table-footer-group } .tr { display: table-row } .td { display: table-cell }
  .rel { position: relative } .absolute { position: absolute }
  .float { float: left; width: 50px } .clear { clear: both }
  .avoid { break-inside: avoid } .before { break-before: page } .after { break-after: page }
  .hidden { overflow: hidden } .clip { overflow: clip }
";

/// The heights in px a class sets, as `h20` does.
const HEIGHTS: [u32; 24] = [
  0, 10, 20, 25, 40, 46, 50, 54, 60, 80, 100, 110, 120, 129, 140, 150, 161, 180, 240, 300, 400,
  500, 600, 700,
];

fn render(root: Node, css: &str) -> Boxes {
  let heights: String = HEIGHTS
    .map(|height| format!(".h{height} {{ height: {height}px }} "))
    .concat();
  let stylesheet =
    StyleSheet::parse(&format!("{STYLESHEET} {heights}{css}")).expect("stylesheet parses");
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

/// Each fragment of each box with an id, `root` laid out on pages 300 wide and `page_height`
/// tall, with the page count.
fn pages(root: &Boxes, page_height: f32) -> (BTreeMap<String, Vec<Placed>>, usize) {
  fn collect(
    node: BoxRef<'_>,
    node_id: BoxId,
    parent: BoxId,
    results: &LayoutResults,
    origins: &mut BTreeMap<BoxId, Vec<(usize, Point<f32>)>>,
    boxes: &mut BTreeMap<String, Vec<Placed>>,
  ) {
    // The containing block that positioned the box holds its fragments, or else its parent.
    let containers = &origins[&results.hoisted_cb(node_id).unwrap_or(parent)];
    let fragments: Vec<(usize, Point<f32>, f32)> = results
      .fragments(node_id)
      .iter()
      .map(|fragment| {
        let (page, origin) = containers[fragment.container_fragment_index];

        (
          page,
          origin + fragment.layout.location,
          fragment.layout.size.height,
        )
      })
      .collect();

    if let Some(id) = node.node.as_ref().and_then(|node| node.id()) {
      boxes.insert(
        id.to_owned(),
        fragments
          .iter()
          .map(|&(page, origin, height)| Placed {
            page,
            origin,
            height,
          })
          .collect(),
      );
    }

    origins.insert(
      node_id,
      fragments
        .iter()
        .map(|&(page, origin, _)| (page, origin))
        .collect(),
    );

    for child in results.children_of(node) {
      collect(child, child.id, node_id, results, origins, boxes);
    }
  }

  oracles::check(root, page_size(page_height));

  let (results, sizes) = compute(root, page_height);
  let page_count = sizes.len();
  let pages = (0..page_count).map(|page| (page, Point::ZERO)).collect();
  let mut boxes = BTreeMap::new();

  collect(
    root.root(),
    BoxId::ROOT,
    BoxId::ROOT,
    &results,
    &mut BTreeMap::from([(BoxId::ROOT, pages)]),
    &mut boxes,
  );
  (boxes, page_count)
}

fn page_size(height: f32) -> Size<f32> {
  Size {
    width: 300.0,
    height,
  }
}

/// Pages 300 wide and `height` tall.
fn page(height: f32) -> PageSizer {
  PageSizer::uniform(page_size(height))
}

/// `root` laid out on every [`page`] it needs.
fn compute(root: &Boxes, page_height: f32) -> (LayoutResults, PageSizes) {
  LayoutResults::compute_pages(root, page(page_height), usize::MAX).expect("pages lay out")
}

/// A box of `class` holding `children`.
fn div(class: impl Into<Box<str>>, children: impl Into<Vec<Node>>) -> Node {
  Node::container(children).with_class_name(class)
}

/// An empty block with an id, styled by the classes `style`.
fn block(id: &str, style: &str) -> Node {
  div(format!("block {style}"), []).with_id(id)
}

fn root(children: impl Into<Vec<Node>>) -> Node {
  div("block", children)
}

/// Asserts `facts` of `root` on pages 300 wide and `page_height` tall: the number of `pages`, and
/// each fragment of a box, `a=0:20+180,1:0+120` as its page, its top and its height there.
#[track_caller]
fn check(root: Node, css: &str, page_height: f32, facts: &str) {
  let (boxes, page_count) = pages(&render(root, css), page_height);

  for fact in facts.split_whitespace() {
    let (id, expected) = fact.split_once('=').expect("a value");

    if id == "pages" {
      assert_eq!(page_count.to_string(), expected, "the number of pages");
      continue;
    }

    let fragments: Vec<_> = expected
      .split(',')
      .map(|fragment| {
        let (page, extent) = fragment.split_once(':').expect("a page");
        let (top, height) = extent.split_once('+').expect("a height");

        placed(
          page.parse().expect("a page"),
          top.parse().expect("a top"),
          height.parse().expect("a height"),
        )
      })
      .collect();

    assert_eq!(boxes[id], fragments, "{fact}");
  }
}

fn placed(page: usize, y: f32, height: f32) -> Placed {
  Placed {
    page,
    origin: Point::new(0.0, y),
    height,
  }
}

#[test]
fn a_block_that_reaches_past_the_page_end_continues_on_the_next() {
  check(
    root([block("a", "h100"), block("b", "h100"), block("c", "h100")]),
    "",
    250.0,
    "pages=2 a=0:0+100 b=0:100+100 c=0:200+50,1:0+50",
  );
}

#[test]
fn break_inside_avoid_moves_a_block_to_the_next_page() {
  check(
    root([
      block("a", "h100"),
      block("b", "h100"),
      block("c", "h100 avoid"),
    ]),
    "",
    250.0,
    "c=1:0+100",
  );
}

#[test]
fn an_absolute_box_past_the_page_leaves_its_avoiding_containing_block_on_the_page() {
  let c = div("block h50 avoid rel", [block("abs", "abs")]).with_id("c");
  check(
    root([block("a", "h100"), block("b", "h80"), c]),
    ".abs { position: absolute; top: 80px; height: 0 }",
    250.0,
    "pages=2 c=0:180+50,1:0+0 abs=1:10+0",
  );
}

#[test]
fn content_after_a_box_overflowing_the_root_page_starts_below_the_overflow() {
  let item = div("block m25", [block("gap", "m8-25"), block("tall", "h129")]);
  let flex = div("block flex", [item]).with_id("flex");
  check(
    root([flex, block("next", "h10")]),
    ".m25 { margin: 25px 0 } .m8-25 { margin: 8px 0 25px 0 }",
    200.0,
    "pages=2 flex=0:0+204 next=1:4+10",
  );
}

#[test]
fn a_flex_container_whose_item_margin_overflows_the_page_moves_to_the_next() {
  let item = div("block mb", [block("inner", "h161")]).with_id("item");
  let flex = div("block flex", [item]).with_id("flex");
  check(
    root([block("a", "h25"), flex]),
    ".mb { margin-bottom: 25px }",
    200.0,
    "pages=2 flex=1:0+186 inner=1:0+161",
  );
}

#[test]
fn a_forced_break_after_an_items_last_child_breaks_after_the_container() {
  for container in ["flex", "grid"] {
    let item = div("block", [block("inner", "h10 after")]);

    check(
      root([div(container, [item]), block("next", "h10")]),
      "",
      200.0,
      "pages=2 next=1:0+10",
    );
  }
}

#[test]
fn a_forced_break_before_a_flex_items_first_child_breaks_before_the_container() {
  let item = div("block", [block("inner", "h10 before")]);
  let flex = div("block flex", [item]).with_id("flex");
  check(
    root([block("first", "h10"), flex]),
    "",
    200.0,
    "pages=2 flex=1:0+10",
  );
}

#[test]
fn a_forced_break_after_a_table_row_in_a_flex_item_breaks_after_the_container() {
  let row = div("tr after", [div("td h10", [])]);
  let table = div("table", [div("tbody", [row])]);
  let flex = div("block flex", [table]);
  check(
    root([flex, block("next", "h10")]),
    "",
    200.0,
    "pages=2 next=1:0+10",
  );
}

#[test]
fn a_floated_flex_item_is_an_item_that_breaks_after_as_any_other() {
  let item = block("item", "h10 float after");
  let flex = div("block column", [item, block("second", "h10")]);
  check(root([flex]), "", 200.0, "pages=2 second=1:0+10");
}

#[test]
fn a_forced_break_after_a_box_whose_absolute_child_runs_on_puts_the_next_float_on_the_next_page() {
  let rel = div("block rel after", [block("abs", "h10 abs")]);

  check(
    root([block("a", "h110"), rel, block("next", "h10 float")]),
    ".abs { position: absolute; top: 150px }",
    200.0,
    "pages=2 next=1:0+10 abs=1:60+10",
  );
}

#[test]
fn a_forced_break_after_a_box_whose_content_overflows_its_height_applies_after_the_overflow() {
  let outer = div(
    "block h46 after",
    [block("forced", "after"), block("overflow", "h54")],
  )
  .with_id("outer");
  check(
    root([outer, block("next", "h10 float")]),
    ".h10 { height: 10px; width: 10px }",
    200.0,
    "pages=3 overflow=1:0+54 next=2:0+10",
  );
}

#[test]
fn a_forced_break_defers_shaping_until_the_next_page() {
  let tree = render(
    root([
      block("a", "h50"),
      Node::container([Node::text("next page")])
        .with_id("b")
        .with_class_name("block before"),
    ]),
    "",
  );
  let mut layout = PagedLayout::new(&tree, page(250.0), usize::MAX).with_release();
  assert!(layout.next_page().unwrap());
  let prepared = |layout: &PagedLayout<'_>| {
    let tree = layout.tree();
    tree
      .node_state(node_with_id(tree, "b"))
      .inline_data
      .can_release()
  };
  assert!(!prepared(&layout));
  assert!(layout.next_page().unwrap());
  assert!(prepared(&layout));
}

#[test]
fn break_before_page_starts_a_block_on_a_new_page() {
  check(
    root([block("a", "h50"), block("b", "h50 before")]),
    "",
    250.0,
    "pages=2 a=0:0+50 b=1:0+50",
  );
}

#[test]
fn a_margin_after_an_unforced_break_is_truncated() {
  check(
    root([block("a", "h240"), block("b", "h50 spaced")]),
    ".spaced { margin-top: 30px }",
    250.0,
    "b=1:0+50",
  );
}

#[test]
fn lines_split_between_pages_as_widows_ask() {
  let lines = "1\n2\n3\n4\n5\n6\n7\n8";
  let paragraph = |widows: &str| {
    render(
      root([
        block("a", "h140"),
        Node::container([Node::text(lines)])
          .with_tag_name("p")
          .with_class_name(widows)
          .with_id("p"),
      ]),
      ".six { widows: 6 }",
    )
  };
  let (boxes, _) = pages(&paragraph(""), 200.0);

  // Three lines fit after the block, five follow.
  assert_eq!(boxes["p"], [placed(0, 140.0, 60.0), placed(1, 0.0, 100.0)]);

  let (boxes, _) = pages(&paragraph("six"), 200.0);

  // Six widows leave two lines on the first page.
  assert_eq!(boxes["p"], [placed(0, 140.0, 60.0), placed(1, 0.0, 120.0)]);
}

#[test]
fn each_fragment_of_a_paged_scene_paints_its_own_lines() {
  let tree = render(
    root([
      block("a", "h140"),
      Node::container([Node::text("1\n2\n3\n4\n5\n6\n7\n8")])
        .with_tag_name("p")
        .with_id("p"),
    ]),
    "",
  );
  let paged = PagedScene::lay_out(tree, page(200.0), usize::MAX, false).expect("pages lay out");

  assert_eq!(paged.page_count(), 2);

  let scene = &paged.into_scene();

  // The root paints once on each page.
  assert_eq!(
    scene.contexts[0]
      .roots()
      .iter()
      .map(|root| root.fragment_index)
      .collect::<Vec<_>>(),
    [0, 1]
  );

  let paints = paints_of(scene, "p");

  // One scene paints both fragments, the second where the second page starts.
  assert_eq!(
    paints
      .iter()
      .map(|paint| (paint.fragment_index, paint.paint_offset.y))
      .collect::<Vec<_>>(),
    [(0, 140.0), (1, 200.0)]
  );

  assert_eq!(
    paints
      .iter()
      .map(|paint| line_count(scene, paint))
      .collect::<Vec<_>>(),
    [3, 5]
  );
}

/// The paints of each fragment of the box with `id`, in paint order.
fn paints_of(scene: &Scene, id: &str) -> Vec<NodePaint> {
  scene
    .contexts
    .iter()
    .flat_map(|context| {
      context
        .roots()
        .iter()
        .chain(
          context
            .in_paint_order()
            .into_iter()
            .flatten()
            .filter_map(|item| match &item.kind {
              PaintItemKind::Node(paint) => Some(paint),
              _ => None,
            }),
        )
    })
    .filter(|paint| {
      paint
        .resolve(&scene.boxes)
        .get()
        .node
        .as_ref()
        .and_then(|node| node.id())
        == Some(id)
    })
    .cloned()
    .collect()
}

/// The number of lines in the fragment `paint` paints.
fn line_count(scene: &Scene, paint: &NodePaint) -> usize {
  scene
    .results
    .fragment_items(paint.node_id, paint.fragment_index)
    .expect("the fragment's lines")
    .line_boxes()
    .len()
}

/// Paged layout stops once the content needs more pages than its limit, in flow or out of it.
#[test]
fn paged_layout_stops_at_its_page_limit() {
  let page = page_size(200.0);
  let breaks = render(
    root([
      block("a", "h100"),
      block("b", "h100 before"),
      block("c", "h100 before"),
    ]),
    "",
  );
  let far = render(
    root([block("far", "far")]),
    ".far { position: absolute; top: 1000px; height: 10px }",
  );

  assert_eq!(
    LayoutResults::compute_pages(&breaks, PageSizer::uniform(page), 3)
      .expect("three pages fit")
      .1
      .len(),
    3
  );
  assert!(matches!(
    LayoutResults::compute_pages(&breaks, PageSizer::uniform(page), 2),
    Err(Error::TooManyPages(2))
  ));
  assert!(matches!(
    LayoutResults::compute_pages(&far, PageSizer::uniform(page), 4),
    Err(Error::TooManyPages(4))
  ));

  let mut stepped = PagedLayout::new(&breaks, PageSizer::uniform(page), 2);

  assert!(stepped.next_page().expect("first page"));
  assert!(stepped.next_page().expect("second page"));
  assert!(matches!(stepped.next_page(), Err(Error::TooManyPages(2))));
}

/// A fractional page area rounds up to whole px, so each page starts on a whole px.
#[test]
fn a_fractional_page_area_rounds_up_to_whole_px() {
  let breaks = render(root([block("a", "h100"), block("b", "h100 before")]), "");
  let (_, sizes) = LayoutResults::compute_pages(
    &breaks,
    PageSizer::uniform(Size {
      width: 300.5,
      height: 200.5,
    }),
    usize::MAX,
  )
  .expect("pages lay out");

  assert_eq!(sizes.len(), 2);
  assert_eq!(
    sizes.size(0),
    Size {
      width: 301.0,
      height: 201.0,
    }
  );
  assert_eq!(sizes.top(1), 201.0);
}

/// A page the sizer gives no area fails the layout, and a page not laid out yet reaches nothing.
#[test]
fn a_page_without_area_fails_and_an_unlaid_page_reaches_nothing() {
  let page = page_size(200.0);
  let breaks = render(root([block("a", "h100"), block("b", "h100 before")]), "");
  let sizer = PageSizer::new(move |index, _| {
    if index == 0 {
      page
    } else {
      Size {
        height: 0.0,
        ..page
      }
    }
  });

  assert!(matches!(
    LayoutResults::compute_pages(&breaks, sizer, usize::MAX),
    Err(Error::InvalidPageSize)
  ));
  assert!(matches!(
    LayoutResults::compute_pages(
      &breaks,
      PageSizer::uniform(Size {
        height: f32::MAX,
        ..page
      }),
      usize::MAX
    ),
    Err(Error::InvalidPageSize)
  ));
  assert!(matches!(
    LayoutResults::compute_pages(
      &breaks,
      PageSizer::new(move |index, _| Size {
        height: if index == 0 { 16_777_216.0 } else { 1.0 },
        ..page
      }),
      usize::MAX
    ),
    Err(Error::InvalidPageSize)
  ));
  assert!(
    PageStream::new(&breaks, PageSizer::uniform(page), usize::MAX)
      .pages_reaching(5)
      .is_empty()
  );
}

/// A flex item stretched past the page where its lines end lays out none on the later pages.
#[test]
fn lines_that_ended_stay_on_their_page_in_a_stretched_box() {
  let tree = render(
    root([div(
      "flex",
      [
        block("tall", "h600"),
        Node::container([Node::text("Beside")])
          .with_tag_name("p")
          .with_id("p"),
      ],
    )]),
    ".h600 { height: 600px; width: 100px }",
  );
  let paged = PagedScene::lay_out(tree, page(200.0), usize::MAX, false).expect("pages lay out");
  let scene = &paged.into_scene();

  assert_eq!(
    paints_of(scene, "p")
      .iter()
      .map(|paint| line_count(scene, paint))
      .collect::<Vec<_>>(),
    [1, 0, 0]
  );
}

#[test]
fn a_sliced_box_leaves_its_border_out_where_it_breaks() {
  let tree = render(
    root([block("a", "h100"), block("b", "framed")]),
    ".framed { height: 200px; border: 5px solid black; padding: 4px }",
  );
  let (results, sizes) = compute(&tree, 200.0);
  let page_count = sizes.len();
  let b = tree.root().child(1).id;
  let fragments = results.fragments(b);

  assert_eq!(page_count, 2);
  assert_eq!(fragments.len(), 2);
  assert_eq!(
    (
      fragments[0].layout.border.top,
      fragments[0].layout.border.bottom
    ),
    (5.0, 0.0)
  );
  assert_eq!(
    (
      fragments[1].layout.border.top,
      fragments[1].layout.border.bottom
    ),
    (0.0, 5.0)
  );
  assert_eq!(fragments[1].layout.padding.top, 0.0);
}

#[test]
fn a_later_page_keeps_the_out_of_flow_boxes_an_earlier_one_positioned() {
  let body = div(
    "block",
    [
      block("abs", "h20 abs"),
      block("a", "h20"),
      block("b", "h20 before"),
    ],
  );
  let tree = render(root([body]), ".abs { position: absolute; top: 96px }");
  let (results, sizes) = compute(&tree, 192.0);
  let page_count = sizes.len();
  let body = tree.root().child(0).id;
  let abs = tree.get(body).child(0).id;

  assert_eq!(page_count, 2);
  // The page area positioned it, which the second page's layout does not forget.
  assert_eq!(results.hoisted_cb(abs), Some(BoxId::ROOT));
}

#[test]
fn an_absolute_box_among_lines_sits_on_the_page_of_its_line() {
  let paragraph = div(
    "rel",
    [Node::text("1\n2\n3\n4\n5"), block("abs", "h10 abs")],
  )
  .with_tag_name("p");

  check(
    root([paragraph]),
    ".abs { position: absolute; width: 10px }",
    60.0,
    "abs=1:40+10",
  );
}

/// A paragraph of a line and a `position: relative` span that holds the absolute box `abs`.
fn paragraph_with_inline_containing_block(abs: Node) -> Node {
  let span = div("inline rel", [Node::text("a"), abs]);

  root([Node::container([span]).with_tag_name("p").with_id("p")])
}

#[test]
fn an_absolute_box_in_an_inline_box_taller_than_a_page_breaks_across_pages() {
  check(
    paragraph_with_inline_containing_block(block("abs", "abs")),
    ".abs { position: absolute; width: 10px } .abs { top: 0; height: 300px }",
    200.0,
    "pages=2 abs=0:-1+201,1:0+99",
  );
}

#[test]
fn an_absolute_box_in_an_inline_box_below_the_page_moves_to_the_next_page() {
  check(
    paragraph_with_inline_containing_block(block("abs", "abs")),
    ".abs { position: absolute; width: 10px } .abs { top: 250px; height: 50px }",
    200.0,
    "pages=2 abs=1:49+50",
  );
}

/// A table of `rows`, each a row of one cell that holds `cell`.
fn table(rows: impl IntoIterator<Item = (&'static str, Node)>) -> Node {
  div(
    "table",
    rows
      .into_iter()
      .map(|(id, cell)| div("tr", [div("td", [cell])]).with_id(id))
      .collect::<Vec<_>>(),
  )
  .with_id("table")
}

#[test]
fn a_table_row_breaks_inside_unless_it_avoids_it() {
  let rows = || ["r0", "r1", "r2", "r3", "r4"].map(|id| (id, block(&format!("{id}-cell"), "h60")));
  let (boxes, page_count) = pages(&render(root([table(rows())]), ""), 200.0);

  // The fourth row's cell content breaks, and the row with it.
  assert_eq!(page_count, 2);
  assert_eq!(boxes["r3"], [placed(0, 180.0, 20.0), placed(1, 0.0, 40.0)]);
  assert_eq!(
    boxes["table"],
    [placed(0, 0.0, 200.0), placed(1, 0.0, 100.0)]
  );

  let (boxes, _) = pages(
    &render(root([table(rows())]), ".tr { break-inside: avoid }"),
    200.0,
  );

  assert_eq!(boxes["r2"], [placed(0, 120.0, 60.0)]);
  assert_eq!(boxes["r3"], [placed(1, 0.0, 60.0)]);
  assert_eq!(boxes["r4"], [placed(1, 60.0, 60.0)]);
  assert_eq!(
    boxes["table"],
    [placed(0, 0.0, 200.0), placed(1, 0.0, 120.0)]
  );
}

/// Ten rows 60 tall, `r0` to `r9`, each cell holding a block `r0-cell` to `r9-cell`.
fn ten_rows() -> [(&'static str, Node); 10] {
  ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9"]
    .map(|id| (id, block(&format!("{id}-cell"), "h60")))
}

/// A table of [`ten_rows`].
fn ten_row_table() -> Boxes {
  render(root([table(ten_rows())]), "")
}

/// A table of [`ten_rows`], the only item of the flexbox `flexbox` in `direction`.
fn ten_row_table_in_flexbox(direction: &str) -> Boxes {
  let flexbox = div("flex", [table(ten_rows())]).with_id("flexbox");

  render(
    root([flexbox]),
    &format!(".flex {{ display: flex; flex-direction: {direction} }}"),
  )
}

/// `tree` laid out on pages 200 tall up to its second, freeing what the first kept on the way.
fn second_page_after_release(tree: &Boxes) -> PagedLayout<'_> {
  let mut layout = PagedLayout::new(tree, page(200.0), usize::MAX).with_release();

  assert!(layout.next_page().expect("page lays out"));
  layout.release(1);
  assert!(layout.next_page().expect("page lays out"));
  layout
}

/// Whether the box `id` freed every layout it kept.
fn is_released(layout: &PagedLayout<'_>, id: &str) -> bool {
  let tree = layout.tree();

  tree.node_state(node_with_id(tree, id)).cache.is_released()
}

fn node_with_id(tree: &LayoutTree<'_>, id: &str) -> BoxId {
  tree
    .results
    .ids()
    .find(|&node| tree.layout_box(node).node.as_ref().and_then(Node::id) == Some(id))
    .expect("a box with the id")
}

/// A table's rows free what they kept once their page is drawn, while the table goes on.
#[test]
fn a_tables_finished_rows_free_their_layouts_before_the_table_ends() {
  let tree = ten_row_table();
  let layout = second_page_after_release(&tree);

  assert!(!is_released(&layout, "table"));
  assert!(is_released(&layout, "r0"));
  assert!(is_released(&layout, "r0-cell"));
  assert!(!is_released(&layout, "r9"));
}

/// A column flexbox resumes its item where it broke, so the finished rows of the item free their
/// layouts while the flexbox goes on.
#[test]
fn a_column_flex_items_finished_rows_free_their_layouts_before_the_flexbox_ends() {
  let tree = ten_row_table_in_flexbox("column");
  let layout = second_page_after_release(&tree);

  assert!(!is_released(&layout, "flexbox"));
  assert!(is_released(&layout, "r0"));
  assert!(is_released(&layout, "r0-cell"));
  assert!(!is_released(&layout, "r9"));
}

/// A row flexbox lays the items of a line out again on each page, so its item keeps the layouts of
/// its finished rows until the flexbox ends.
#[test]
fn a_row_flex_items_finished_rows_keep_their_layouts_until_the_flexbox_ends() {
  let tree = ten_row_table_in_flexbox("row");
  let layout = second_page_after_release(&tree);

  assert!(!is_released(&layout, "flexbox"));
  assert!(!is_released(&layout, "r0"));
}

/// The rows a table measured for its first page, but placed on none yet, drop their measures.
#[test]
fn a_tables_rows_still_to_come_drop_their_measures() {
  let tree = ten_row_table();
  let mut layout = PagedLayout::new(&tree, page(200.0), usize::MAX).with_release();

  assert!(layout.next_page().expect("page lays out"));
  layout.release(0);

  let tree = layout.tree();
  let cell_has_measures = |content: &str| {
    let cell = tree
      .layout_box(node_with_id(tree, content))
      .layout_parent()
      .expect("a cell holds the content");

    tree.node_state(cell.id).cache.has_measures()
  };

  assert!(cell_has_measures("r0-cell"));
  assert!(!cell_has_measures("r9-cell"));
}

#[test]
fn a_tall_cell_breaks_its_row_across_pages() {
  check(
    root([table([("row", block("content", "h300"))])]),
    "",
    200.0,
    "pages=2 row=0:0+200,1:0+100 content=0:0+200,1:0+100",
  );
}

#[test]
fn a_caption_keeps_the_rows_that_still_have_pages_to_come() {
  let caption = div("caption", [table(ten_rows())]);
  let tree = render(root([div("table", [caption])]), "");
  let layout = second_page_after_release(&tree);

  assert!(is_released(&layout, "r0"));
  assert!(!is_released(&layout, "r9"));
}

#[test]
fn a_table_inside_a_caption_keeps_its_rows_when_the_page_width_changes() {
  let nested = table([("row", block("content", "tall"))]);
  let caption = div("caption", [nested]);
  let tree = render(
    root([div("table", [caption])]),
    ".table { width: 100% }.tall { height: 100%; min-height: 300px }",
  );
  let size_of = |page: usize| Size {
    width: 300.0 + page as f32,
    height: 100.0,
  };
  let sizer = PageSizer::new(move |page, _| size_of(page));
  let mut layout = PagedLayout::new(&tree, sizer, usize::MAX);

  while layout.next_page().expect("page lays out") {}

  for id in ["row", "content"] {
    let node = node_with_id(layout.tree(), id);
    let boxes = layout
      .tree()
      .output(node)
      .fragments
      .iter()
      .map(|fragment| (fragment.container_fragment_index, fragment.layout.size))
      .collect::<Vec<_>>();

    assert_eq!(boxes, [0, 1, 2].map(|page| (page, size_of(page))));
  }
}

#[test]
fn a_top_caption_comes_before_the_rows_it_breaks_with() {
  let caption = div("caption h40", []).with_id("caption");
  let rows = div(
    "tbody",
    ["r0", "r1", "r2"]
      .map(|id| div("tr", [div("td", [block(&format!("{id}-cell"), "h60")])]).with_id(id))
      .to_vec(),
  );
  check(
    root([div("table", [caption, rows]).with_id("table")]),
    "",
    150.0,
    "caption=0:0+40 r0=0:40+60 r1=0:100+50,1:0+10",
  );
}

/// A table with a header group of `header_class`, a body of five 60px rows that avoid breaking,
/// and, with `footer_class`, a footer group.
fn table_with_groups(header_class: &str, footer_class: Option<&str>) -> Node {
  let group = |class: &str, id: &str, rows: Vec<Node>| div(class.to_owned(), rows).with_id(id);
  let row = |id: String, height: &str| {
    div("tr", [div("td", [block(&format!("{id}-cell"), height)])]).with_id(id.as_str())
  };
  let mut sections = vec![
    group(
      &format!("thead {header_class}"),
      "thead",
      vec![row("h".into(), "h20")],
    ),
    group(
      "tbody",
      "tbody",
      (0..5)
        .map(|index| row(format!("r{index}"), "h60"))
        .collect(),
    ),
  ];

  if let Some(footer_class) = footer_class {
    sections.push(group(
      &format!("tfoot {footer_class}"),
      "tfoot",
      vec![row("f".into(), "h20")],
    ));
  }
  div("table", sections).with_id("table")
}

const GROUP_CSS: &str = ".tbody .tr { break-inside: avoid }";

#[test]
fn a_short_table_header_repeats_on_every_page() {
  check(
    root([table_with_groups("avoid", None)]),
    GROUP_CSS,
    200.0,
    "pages=2 thead=0:0+20,1:0+20 h=0:0+20,1:0+20 r2=0:140+60 r3=1:20+60",
  );
}

#[test]
fn a_table_header_repeats_only_when_it_avoids_breaks_and_is_short() {
  for header_class in ["", "avoid h80"] {
    let tree = render(
      root([table_with_groups(header_class, None)]),
      &format!("{GROUP_CSS} .h80 .h20 {{ height: 80px }}"),
    );
    let (boxes, _) = pages(&tree, 200.0);

    assert_eq!(boxes["thead"].len(), 1, "{header_class:?} does not repeat");
  }
}

/// The header and footer take 40px of each page, so two rows fit on each, and the footer follows
/// the last row on the page.
#[test]
fn a_short_table_footer_repeats_at_the_end_of_every_page() {
  check(
    root([table_with_groups("avoid", Some("avoid"))]),
    GROUP_CSS,
    200.0,
    "pages=3 r1=0:80+60 r2=1:20+60 r4=2:20+60 \
     tfoot=0:140+20,1:140+20,2:80+20 f=0:140+20,1:140+20,2:80+20",
  );
}

#[test]
fn an_absolute_box_taller_than_a_page_breaks_across_pages() {
  let container = div("block rel", [block("abs", "abs")]);

  // The box breaks the containing block, whose second fragment holds the box's second.
  check(
    root([container, block("a", "h300")]),
    ".abs { position: absolute; top: 0; height: 300px }",
    200.0,
    "pages=2 abs=0:0+200,1:0+100",
  );
}

#[test]
fn an_absolute_box_at_the_bottom_waits_for_the_last_fragment_of_its_containing_block() {
  let container = div("block rel", [block("abs", "abs"), block("a", "h300")]);

  // The box ends at the bottom of the whole containing block, on its second page.
  check(
    root([container]),
    ".abs { position: absolute; bottom: 0; height: 50px }",
    200.0,
    "pages=2 abs=1:50+50",
  );
}

#[test]
fn an_absolute_box_as_tall_as_its_containing_block_covers_all_its_pages() {
  let container = div("block rel", [block("abs", "abs"), block("a", "h300")]);

  // The box is one fragment, which the pages paint across both.
  check(
    root([container]),
    ".abs { position: absolute; top: 0; height: 100% }",
    200.0,
    "pages=2 abs=1:-200+300",
  );
}

#[test]
fn an_absolute_box_past_the_last_page_adds_pages() {
  check(
    root([div("block", [block("abs", "h500 absolute top")])]),
    ".top { top: 0 }",
    200.0,
    "pages=3 abs=0:0+200,0:200+200,0:400+100",
  );
}

/// Each page's root fragment holds one, and the last holds those of the pages past it. Blink's
/// page area of the first page never sees a box that starts on the second.
#[test]
fn a_fixed_box_repeats_on_every_page_from_its_first() {
  let fixed = || block("fixed", "fixed");
  let nested = div("block fixed", [block("inner", "inner")]).with_id("fixed");

  for (children, facts) in [
    (
      vec![fixed(), block("a", "h500")],
      "pages=3 fixed=0:10+20,1:10+20,2:10+20",
    ),
    (
      vec![fixed(), block("a", "h300")],
      "pages=2 fixed=0:10+20,1:10+20",
    ),
    (
      vec![block("a", "h20 after"), fixed()],
      "pages=2 fixed=1:10+20",
    ),
    (
      vec![fixed(), block("abs", "h500 absolute top")],
      "pages=3 fixed=0:10+20,0:210+20,0:410+20",
    ),
    (
      vec![
        fixed(),
        block("a", "h300"),
        block("abs", "h100 absolute far"),
      ],
      "pages=3 fixed=0:10+20,1:10+20,1:210+20",
    ),
    (
      vec![nested, block("a", "h500")],
      "pages=3 inner=0:50+7,1:50+7,2:50+7",
    ),
  ] {
    check(
      root([div("block", children)]),
      ".fixed { position: fixed; top: 10px; height: 20px } .top { top: 0 } .far { top: 450px } \
       .inner { position: fixed; top: 50px; height: 7px }",
      200.0,
      facts,
    );
  }
}

#[test]
fn an_absolute_box_inside_a_clipping_box_adds_no_pages() {
  for clip in ["block absolute", "table rel"] {
    check(
      root([div(
        "block",
        [div(
          format!("{clip} small"),
          [block("tall", "h700 absolute")],
        )],
      )]),
      ".small { overflow: clip; width: 10px; height: 10px }",
      200.0,
      "pages=1",
    );
  }
}

#[test]
fn a_resumed_float_drops_its_block_start_margin() {
  check(
    root([block("float", "float h300 m30")]),
    ".m30 { margin-top: 30px }",
    200.0,
    "float=0:30+170,1:0+130",
  );
}

#[test]
fn a_forced_break_before_an_absolute_box_moves_its_static_position_to_the_next_page() {
  let wrap = div("block", [block("a", "h20 after"), block("abs", "abs")]).with_id("wrap");
  check(
    root([wrap]),
    ".abs { position: absolute; width: 10px; height: 10px }",
    200.0,
    "abs=1:0+10",
  );
}

/// The float breaks in a parallel flow, so the first fragment keeps its block-end border.
#[test]
fn a_forced_break_before_a_float_leaves_the_container_unbroken_by_inflow_content() {
  let wrap = div(
    "block bordered",
    [block("a", "h20 after"), block("float", "float h20")],
  )
  .with_id("wrap");

  check(
    root([wrap]),
    ".bordered { border-bottom: 10px solid }",
    200.0,
    "float=1:0+20 wrap=0:0+30,1:0+0",
  );
}

#[test]
fn a_float_taller_than_a_page_breaks_across_pages() {
  check(
    root([block("float", "float h300")]),
    "",
    200.0,
    "pages=2 float=0:0+200,1:0+100",
  );
}

#[test]
fn a_float_that_avoids_breaking_moves_to_the_next_page_alone() {
  // The float flows in parallel, so the block after it stays on the first page.
  check(
    root([
      block("a", "h150"),
      block("float", "float h80 avoid"),
      block("b", "h20"),
    ]),
    "",
    200.0,
    "float=1:0+80 b=0:150+20",
  );
}

#[test]
fn a_block_that_clears_a_broken_float_follows_it_to_the_next_page() {
  check(
    root([block("float", "float h300"), block("c", "h20 clear")]),
    "",
    200.0,
    "c=1:100+20",
  );
}

fn paragraph_with_block_in_inline(block_in_inline: Node) -> Node {
  let span = div(
    "inline",
    [Node::text("a"), block_in_inline, Node::text("z")],
  );

  root([Node::container([span]).with_tag_name("p").with_id("p")])
}

#[test]
fn a_block_in_inline_breaks_inside_its_line() {
  // The line after the block follows it to the next page.
  check(
    paragraph_with_block_in_inline(block("block", "h300")),
    "",
    200.0,
    "pages=2 block=0:20+180,1:0+120 p=0:0+200,1:0+140",
  );
}

/// The line after the block stays on the first page.
#[test]
fn a_block_in_inline_whose_content_overflows_resumes_in_a_parallel_flow() {
  let block_in_inline = div("block h50", [block("tall", "h300")]).with_id("block");

  check(
    paragraph_with_block_in_inline(block_in_inline),
    "",
    200.0,
    "pages=2 block=0:20+50,1:0+0 tall=0:20+180,1:0+120 p=0:0+90,1:0+0",
  );
}

#[test]
fn a_float_among_lines_breaks_across_pages() {
  let paragraph = Node::container([block("float", "float h300"), Node::text("a")])
    .with_tag_name("p")
    .with_id("p");
  check(
    root([paragraph]),
    "",
    200.0,
    "pages=2 float=0:0+200,1:0+100",
  );
}

/// The float flows in parallel, so the line beside it stays on the first page.
#[test]
fn a_float_among_lines_that_avoids_breaking_moves_to_the_next_page_alone() {
  let paragraph = Node::container([block("float", "float h80 avoid"), Node::text("x")])
    .with_tag_name("p")
    .with_id("p");

  check(
    root([block("a", "h150"), paragraph]),
    "",
    200.0,
    "float=1:0+80 p=0:150+20,1:0+0",
  );
}

#[test]
fn a_box_that_clones_its_decorations_grows_by_those_of_each_fragment() {
  // The 300px content and the padding of both fragments make 380px.
  check(
    root([block("box", "clone")]),
    ".clone { box-decoration-break: clone; box-sizing: content-box; padding: 20px 0; height: 300px }",
    200.0,
    "box=0:0+200,1:0+180",
  );
}

/// The page is that of the root's fragment that holds the box, the last one for a page past them.
#[test]
fn an_initial_containing_block_box_sits_on_the_pages_it_reaches() {
  for (css, content, facts) in [
    ("top: 250px; height: 50px", "h300", "pages=2 abs=1:50+50"),
    ("top: 850px; height: 50px", "h20", "pages=5 abs=0:850+50"),
    (
      "top: 0; height: 450px",
      "h20",
      "pages=3 abs=0:0+200,0:200+200,0:400+50",
    ),
    (
      "top: 150px; height: 300px",
      "h300",
      "pages=3 abs=0:150+50,1:0+200,1:200+50",
    ),
    ("bottom: 0; height: 50px", "h300", "pages=2 abs=0:150+50"),
  ] {
    check(
      root([div(
        "block",
        [block("abs", "absolute"), block("a", content)],
      )]),
      &format!("#abs {{ {css} }}"),
      200.0,
      facts,
    );
  }
}

#[test]
fn a_table_that_clones_its_decorations_leaves_them_out_of_its_rows() {
  // The row takes the 300px content box alone, and each fragment repeats the 40px padding.
  check(
    root([table([("row", block("content", "h60"))]).with_class_name("table clone")]),
    ".clone { box-decoration-break: clone; box-sizing: content-box; padding: 20px 0; \
       height: 300px }",
    200.0,
    "row=0:20+160,1:20+140 table=0:0+200,1:0+180",
  );
}

fn flex(class: &str, items: impl IntoIterator<Item = Node>) -> Node {
  div(class, items.into_iter().collect::<Vec<_>>()).with_id("flex")
}

#[test]
fn a_column_flex_item_breaks_across_pages() {
  check(
    root([flex("column", [block("a", "h150"), block("b", "h150")])]),
    "",
    200.0,
    "pages=2 a=0:0+150 b=0:150+50,1:0+100 flex=0:0+200,1:0+100",
  );
}

#[test]
fn a_column_flex_item_after_a_forced_break_starts_the_next_page() {
  check(
    root([flex(
      "column",
      [block("a", "h120"), block("b", "h120 before")],
    )]),
    "",
    200.0,
    "pages=2 b=1:0+120",
  );
}

#[test]
fn a_column_flex_gap_at_a_break_is_left_out_of_the_next_page() {
  let column = |items: Vec<Node>, gap: u32| {
    let tree = render(
      root([flex("column", items)]),
      &format!("#flex {{ row-gap: {gap}px }}"),
    );

    pages(&tree, 200.0).0
  };
  let forced = column(
    vec![
      block("a", "h50"),
      block("b", "h50 before"),
      block("c", "h50"),
    ],
    40,
  );

  assert_eq!(forced["b"], [placed(1, 0.0, 50.0)]);
  assert_eq!(forced["c"], [placed(1, 90.0, 50.0)]);

  // The 80px gap after `a` runs 30px past the page, and that part is left out too.
  let unforced = column(vec![block("a", "h150"), block("b", "h150 avoid")], 80);

  assert_eq!(unforced["b"], [placed(1, 0.0, 150.0)]);
}

#[test]
fn a_flex_row_gap_at_a_break_is_left_out_of_the_next_page() {
  let rows = |second: &str, gap: u32| {
    let tree = render(
      root([flex(
        "row",
        [
          block("a", "full h120"),
          block("b", &format!("full h120 {second}")),
        ],
      )]),
      &format!("#flex {{ row-gap: {gap}px }}"),
    );

    pages(&tree, 200.0).0
  };

  assert_eq!(rows("before", 40)["b"], [placed(1, 0.0, 120.0)]);
  assert_eq!(rows("avoid", 100)["b"], [placed(1, 0.0, 120.0)]);
}

#[test]
fn a_flex_row_item_breaks_inside_where_the_page_ends() {
  check(
    root([flex(
      "row",
      [block("a", "full h120"), block("b", "full h120")],
    )]),
    "",
    200.0,
    "pages=2 b=0:120+80,1:0+40",
  );
}

#[test]
fn a_flex_row_that_avoids_breaking_inside_moves_to_the_next_page() {
  check(
    root([flex(
      "row",
      [block("a", "full h120"), block("b", "full h120 avoid")],
    )]),
    "",
    200.0,
    "pages=2 b=1:0+120 flex=0:0+200,1:0+120",
  );
}

fn grid(items: impl IntoIterator<Item = Node>) -> Node {
  div("grid", items.into_iter().collect::<Vec<_>>()).with_id("grid")
}

#[test]
fn a_grid_item_breaks_across_pages() {
  check(
    root([grid([block("a", "h150"), block("b", "h150")])]),
    "",
    200.0,
    "pages=2 a=0:0+150 b=0:150+50,1:0+100 grid=0:0+200,1:0+100",
  );
}

#[test]
fn a_grid_row_that_avoids_breaking_inside_moves_to_the_next_page() {
  check(
    root([grid([block("a", "h150"), block("b", "h150 avoid")])]),
    "",
    200.0,
    "pages=2 b=1:0+150",
  );
}

#[test]
fn a_grid_row_after_a_forced_break_starts_the_next_page() {
  let tree = render(
    root([grid([block("a", "h150"), block("b", "h150 before")])]),
    "",
  );
  // The break must also apply when both rows fit on the first page.
  for height in [200.0, 400.0] {
    let (boxes, page_count) = pages(&tree, height);
    assert_eq!(page_count, 2);
    assert_eq!(boxes["a"], [placed(0, 0.0, 150.0)]);
    assert_eq!(boxes["b"], [placed(1, 0.0, 150.0)]);
  }
}

#[test]
fn a_box_knows_whether_a_descendant_resolves_a_percentage_block_size_against_it() {
  let depends = |child: Node, css: &str| {
    render(root([child]), css)
      .root()
      .has_descendant_that_depends_on_percentage_block_size()
  };
  let css = ".half { height: 50% } .fixed { height: 20px } .abs { position: absolute } \
    .rel { position: relative; top: 10% }";

  assert!(depends(block("a", "half"), css));
  assert!(!depends(block("a", "fixed"), css));
  // An out-of-flow box resolves its percentages against the final size.
  assert!(!depends(block("a", "half abs"), css));
  // A relatively positioned box moves by a percentage of the block size.
  assert!(depends(block("a", "fixed rel"), css));
  // An inline box passes on its content's dependence.
  assert!(depends(div("inline", [block("a", "half")]), css));
  // A box of a fixed size keeps its children's percentages to itself.
  assert!(!depends(div("block fixed", [block("b", "half")]), css));
}

#[test]
fn a_flex_item_with_a_percentage_child_keeps_its_flexed_size_past_a_break() {
  let item = |first: &str| {
    div(
      "block grow",
      [block("first", first), block("second", "h180 before")],
    )
    .with_id("item")
  };
  let css = ".column { display: flex; flex-direction: column; height: 200px } \
    .grow { flex: 1 1 0 } .quarter { height: 25% }";
  let fragments = |first: &str| {
    let tree = render(root([flex("column", [item(first)])]), css);

    pages(&tree, 100.0).0["item"].clone()
  };

  // The item grows to hold the content a forced break pushed down.
  assert_eq!(
    fragments("h50"),
    [
      placed(0, 0.0, 100.0),
      placed(1, 0.0, 100.0),
      placed(2, 0.0, 80.0)
    ]
  );
  // A child that resolves a percentage against it would change with it, so it keeps its size.
  assert_eq!(
    fragments("quarter"),
    [
      placed(0, 0.0, 100.0),
      placed(1, 0.0, 100.0),
      placed(2, 0.0, 0.0)
    ]
  );
}

#[test]
fn an_absolute_box_taller_than_a_page_breaks_across_the_pages_of_its_container() {
  let children = || [block("abs", "h300 absolute top"), block("a", "h300")];

  for container in [
    div("row rel", children()).with_id("table"),
    div("grid rel", children()).with_id("table"),
    table([("row", div("block", children()))]).with_class_name("table rel"),
  ] {
    check(
      root([container]),
      ".top { top: 0 }",
      200.0,
      "pages=2 table=0:0+200,1:0+100 abs=0:0+200,1:0+100",
    );
  }
}

/// How many pages are final after each page of `root` is laid out on pages 300 wide.
fn finalized_after_each_page(root: &Boxes, page_height: f32) -> Vec<usize> {
  let mut layout = PagedLayout::new(root, page(page_height), usize::MAX);
  let mut finalized = Vec::new();

  while layout.next_page().expect("page lays out") {
    finalized.push(layout.finalized_pages());
  }
  oracles::check(root, page_size(page_height));
  finalized
}

/// A box a containing block holds back keeps the block's pages open until it ends.
#[test]
fn a_held_box_keeps_the_pages_from_its_containing_block_open() {
  let tree = render(
    root([
      block("a", "h300"),
      div("block rel", [block("held", "held")]),
    ]),
    ".rel { position: relative; height: 500px } \
     .held { position: absolute; bottom: 0; height: 10px }",
  );

  // The block starts on the second page and ends on the fourth.
  assert_eq!(finalized_after_each_page(&tree, 200.0), [1, 1, 1, 4]);
}

/// An absolute box found on a later page keeps its containing block's first pages open.
#[test]
fn an_absolute_box_found_on_a_later_page_keeps_its_containing_blocks_pages_open() {
  let tree = render(
    root([
      block("before", "h100"),
      div("block rel", [block("a", "h500"), block("late", "late")]),
    ]),
    ".late { position: absolute; top: 10px; left: 0; width: 10px; height: 10px }",
  );

  // The box is found on the third page and placed from the block's start on the first.
  assert_eq!(finalized_after_each_page(&tree, 200.0), [0, 0, 3]);
}

/// A box the styles do not bound can paint on any page until the layout has laid it out.
#[test]
fn a_box_with_a_transform_keeps_every_page_open_until_it_is_laid_out() {
  let tree = render(
    root([block("a", "h500"), block("up", "up"), block("b", "h500")]),
    ".up { height: 10px; transform: translateY(-300px) }",
  );

  assert_eq!(finalized_after_each_page(&tree, 200.0), [0, 0, 3, 4, 5, 6]);
}

/// An absolute box a later page finds paints on the first page, the initial containing block's.
#[test]
fn an_absolute_box_found_on_a_later_page_keeps_every_page_open_until_then() {
  let tree = render(
    root([block("a", "h300"), div("block", [block("late", "late")])]),
    ".late { position: absolute; top: 0; left: 0; width: 10px; height: 10px }",
  );
  let (results, _) = compute(&tree, 200.0);
  // The box is the last in the tree, found on the second page and placed a page above it.
  let late = results.fragments(results.ids().next_back().expect("last box"));

  assert_eq!(late.len(), 1);
  assert_eq!(late[0].container_fragment_index, 1);
  assert_eq!(late[0].layout.location.y, -200.0);
  assert_eq!(finalized_after_each_page(&tree, 200.0), [0, 2]);
}

/// A box painted far from its page belongs to the window of the pages it reaches.
#[test]
fn a_box_painted_pages_away_paints_in_their_windows() {
  let tree = render(
    root([
      block("a", "h700"),
      block("up", "up"),
      block("b", "h700"),
      block("down", "down"),
    ]),
    ".up { height: 50px; width: 20px; background: red; transform: translateY(-1100px) } \
     .down { height: 50px; width: 20px; background: red; position: relative; top: -900px }",
  );

  oracles::check_when_finished(&tree, page_size(200.0));
}

/// A box a containing block holds back belongs to the fragment of its containing block that lays
/// it out.
#[test]
fn a_box_hoisted_past_its_parent_paints_in_the_window_of_its_containing_block() {
  let tree = render(
    root([div(
      "block rel",
      [
        div("block", [block("held", "held"), block("late", "late")]),
        block("tail", "h700"),
      ],
    )]),
    ".held { position: absolute; bottom: 0; width: 20px; height: 30px; background: red } \
     .late { position: absolute; top: 450px; width: 20px; height: 30px; background: red }",
  );

  oracles::check_when_finished(&tree, page_size(200.0));
}

/// The root's last fragment stays open while page areas go on after it.
#[test]
fn the_roots_last_fragment_stays_open_while_page_areas_go_on() {
  let tree = render(
    root([block("a", "h50"), block("tall", "tall")]),
    ".tall { position: absolute; top: 500px; height: 1000px; width: 10px }",
  );

  assert_eq!(
    finalized_after_each_page(&tree, 200.0),
    [0, 0, 0, 0, 0, 0, 0, 8]
  );
}

#[test]
fn only_the_overflow_nothing_clips_adds_pages() {
  for (class, facts) in [
    ("hidden", "pages=2 clipper=1:0+100 inner=1:0+400"),
    ("clip", "pages=2 clipper=1:0+100 inner=1:0+400"),
    ("flex hidden", "pages=2 clipper=1:0+100"),
    ("grid hidden", "pages=2 clipper=1:0+100"),
    ("", "pages=5 clipper=1:0+100,2:0+0,3:0+0,4:0+0"),
  ] {
    let clipper = div(format!("block h100 {class}"), [block("inner", "h400")]).with_id("clipper");

    check(root([block("first", "h100"), clipper]), "", 100.0, facts);
  }
}

#[test]
fn a_clipping_box_that_breaks_stops_breaking_on_the_page_it_ends() {
  check(
    root([
      block("first", "h50"),
      div("block h150 hidden", [block("inner", "h400")]).with_id("clipper"),
      block("after", "h50"),
    ]),
    "",
    100.0,
    "pages=3 clipper=0:50+50,1:0+100 inner=0:50+50,1:0+350 after=2:0+50",
  );
}

/// The block-axis extent, in the stacked pages, of the clip each fragment of the box with `id`
/// clips its content to.
fn content_clip_extents(scene: &Scene, id: &str) -> Vec<(f32, f32)> {
  paints_of(scene, id)
    .iter()
    .map(|paint| {
      let clip = scene
        .properties
        .clip(paint.properties.contents.clip.expect("an overflow clip"));
      let ClipKind::Shape(shape) = &clip.kind else {
        panic!("a shape clip");
      };
      let bounds = PathCommand::build_path(&shape.to_commands())
        .expect("a clip path")
        .bounds();
      let (_, top) = clip.transform.transform_point(bounds.left, bounds.top);
      let (_, bottom) = clip.transform.transform_point(bounds.left, bounds.bottom);

      (top, bottom)
    })
    .collect()
}

/// A box painting a background image keeps its pages open until it ends, since its whole height
/// places the image on every page. A background colour leaves them alone.
#[test]
fn a_background_image_keeps_its_pages_open_until_it_ends() {
  for (background, finalized) in [
    ("linear-gradient(red, blue)", [0, 0, 0, 4]),
    ("red", [1, 2, 3, 4]),
  ] {
    let tree = render(
      root([div("block painted", [block("child", "tall")])]),
      &format!(".painted {{ background: {background} }} .tall {{ height: 400px }}"),
    );

    assert_eq!(
      finalized_after_each_page(&tree, 100.0),
      finalized,
      "{background}"
    );
  }
}

/// Each page paints from its own fragments alone, whatever boxes their parent holds on others.
#[test]
fn many_boxes_positioned_on_the_first_page_leave_the_others_alone() {
  let positioned = (0..8_000).map(|_| div("positioned", []));
  let body = div(
    "block",
    [div("block tall", [])]
      .into_iter()
      .chain(positioned)
      .collect::<Vec<_>>(),
  );
  let tree = render(
    root([body]),
    ".tall { height: 120000px } .positioned { position: absolute; top: 0; height: 1px }",
  );
  let mut stream = PageStream::new(&tree, page(20.0), usize::MAX);

  loop {
    let settled = stream.advance(SETTLED_PAGES).expect("page lays out");

    for page in settled.pages {
      assert_eq!(stream.pages_of(page), [page]);
    }
    if !settled.laid {
      break;
    }
  }
  assert_eq!(stream.page_count(), 6_000);
}

/// An absolute box the page areas go on laying out keeps its pages open until it ends when it
/// paints a background image or clips to rounded corners, as an in-flow box does. One painting a
/// colour leaves them alone.
#[test]
fn a_resumed_absolute_box_keeps_its_pages_open_until_it_ends() {
  for (painted, finalized) in [
    ("background: linear-gradient(red, blue)", [0, 0, 3, 4, 5]),
    ("overflow: hidden; border-radius: 50%", [0, 0, 3, 4, 5]),
    ("background: red", [1, 2, 3, 4, 5]),
  ] {
    let tree = render(
      root([block("absolute", "absolute"), block("flow", "flow")]),
      &format!(
        ".absolute {{ position: absolute; top: 0; width: 100px; height: 300px; {painted} }} \
         .flow {{ height: 500px }}"
      ),
    );

    assert_eq!(
      finalized_after_each_page(&tree, 100.0),
      finalized,
      "{painted}"
    );
  }
}

/// A block inside a span paints a background image, its continuation carried by the line's break
/// token: in flow, or in an absolute box the page areas resume. It keeps its pages open until it
/// ends, as a block among blocks does. One painting a colour leaves them alone.
#[test]
fn a_block_in_inline_keeps_its_pages_open_until_it_ends() {
  let in_span = |background: &str| {
    div(
      "inline",
      [block("painted", &format!("painted {background}"))],
    )
  };

  for (background, finalized) in [("gradient", [0, 0, 3]), ("red", [1, 2, 3])] {
    let tree = render(
      root([div("block", [in_span(background)])]),
      BLOCK_IN_INLINE_BACKGROUND_CSS,
    );

    assert_eq!(
      finalized_after_each_page(&tree, 100.0),
      finalized,
      "in flow, {background}"
    );
  }
  for (background, finalized) in [("gradient", [0, 0, 3, 4, 5]), ("red", [1, 2, 3, 4, 5])] {
    let tree = render(
      root([
        div("block absolute", [in_span(background)]),
        block("flow", "flow"),
      ]),
      BLOCK_IN_INLINE_BACKGROUND_CSS,
    );

    assert_eq!(
      finalized_after_each_page(&tree, 100.0),
      finalized,
      "resumed, {background}"
    );
  }
}

const BLOCK_IN_INLINE_BACKGROUND_CSS: &str = ".painted { height: 300px } .gradient { background: linear-gradient(red, blue) } \
  .red { background: red } .absolute { position: absolute; top: 0; width: 100px } \
  .flow { height: 500px }";

#[test]
fn a_stitched_clip_keeps_its_pages_open_until_it_ends() {
  for (container, finalized) in [
    ("clipping rounded", [0, 0, 0, 4]),
    ("clipping", [0, 0, 0, 4]),
    ("clipping cloned", [0, 0, 0, 4]),
  ] {
    let tree = render(
      root([div(format!("block {container}"), [block("child", "tall")])]),
      ".clipping { overflow: hidden } .cloned { box-decoration-break: clone } .rounded { border-radius: 50% } .tall { height: 400px }",
    );

    assert_eq!(
      finalized_after_each_page(&tree, 100.0),
      finalized,
      "{container}"
    );
  }
}

#[test]
fn a_broken_overflow_clip_spans_the_stitched_box() {
  for (child, container) in [
    ("translated", "clipping"),
    ("translated positioned", "clipping"),
    ("translated", "clipping rounded"),
  ] {
    let tree = render(
      root([div(format!("block {container}"), [block("child", child)]).with_id("container")]),
      ".clipping { height: 200px; overflow: hidden; position: relative }
       .rounded { border: 4px solid black; border-radius: 12px }
       .translated { height: 120px; transform: translateY(50px) }
       .positioned { position: absolute; width: 200px }",
    );
    let paged = PagedScene::lay_out(tree, page(100.0), usize::MAX, false).expect("pages lay out");
    let scene = &paged.into_scene();
    let inset = if container.contains("rounded") {
      4.0
    } else {
      0.0
    };

    // Each page clips to the whole container, so the child pushed past the first page by its
    // transform shows on the second.
    assert_eq!(
      content_clip_extents(scene, "container"),
      [(inset, 200.0 - inset), (inset, 200.0 - inset)],
      "{child} in {container}"
    );
  }
}

/// A box on another named page than the boxes before it starts a page, laid out at the size of
/// its name, as Blink's `CalculateBreakBetweenValue` and `PaginatedRootLayoutAlgorithm` do. A
/// child with no `page` of its own stays on its container's named page.
#[test]
fn a_change_of_page_name_breaks_and_sizes_the_page() {
  let tree = render(
    root([
      div("block cover", [block("intro", "h50"), block("body", "h50")]).with_id("cover"),
      block("plain", "h50"),
      block("wide-a", "h50 wide"),
      block("wide-b", "h50 wide"),
    ]),
    ".cover { page: cover } .wide { page: wide }",
  );

  // The page laid out again under its name leaves the layout the streamed pages read whole.
  oracles::check(&tree, page_size(300.0));

  let sizer = PageSizer::new(|_, name| match name.get() {
    Some("cover") => Size {
      width: 300.0,
      height: 400.0,
    },
    Some("wide") => Size {
      width: 500.0,
      height: 300.0,
    },
    _ => Size {
      width: 300.0,
      height: 300.0,
    },
  });
  let (results, sizes) =
    LayoutResults::compute_pages(&tree, sizer, usize::MAX).expect("pages lay out");
  let pages: Vec<_> = (0..sizes.len())
    .map(|page| (sizes.name(page).get(), sizes.size(page)))
    .collect();
  let width = |index: usize| {
    let child = tree.root().child(index).id;

    results.fragments(child)[0].layout.size.width
  };

  assert_eq!(
    pages,
    [
      (Some("cover"), page_size(400.0)),
      (None, page_size(300.0)),
      (
        Some("wide"),
        Size {
          width: 500.0,
          height: 300.0
        }
      ),
    ]
  );
  assert_eq!((width(1), width(2)), (300.0, 500.0));
}

/// A table row on a named page starts that page, and content of that name in its cell stays on it.
#[test]
fn a_named_table_row_starts_its_page_once() {
  let row = |id: &str, content: Vec<Node>| div("tr", [div("td", content)]).with_id(id);
  let tree = render(
    root([div(
      "table",
      [
        row("plain", vec![block("plain-content", "h50")]),
        row(
          "wide",
          vec![block("wide-a", "h50"), block("wide-b", "h50 wide")],
        ),
      ],
    )]),
    "     .wide, #wide { page: wide }",
  );
  let sizer = PageSizer::new(|_, name| Size {
    width: if name.is_named() { 500.0 } else { 300.0 },
    height: 300.0,
  });
  let (_, sizes) = LayoutResults::compute_pages(&tree, sizer, usize::MAX).expect("pages lay out");
  let names: Vec<_> = (0..sizes.len())
    .map(|page| sizes.name(page).get())
    .collect();

  assert_eq!(names, [None, Some("wide")]);
}

#[test]
fn a_table_in_a_fitted_paragraph_breaks_as_any_other() {
  let boxes = |text_fit: &str| {
    let inline_box = Node::container([table(ten_rows())]);
    let paragraph = div("block fitted", [inline_box]).with_id("paragraph");

    pages(
      &render(
        root([paragraph]),
        &format!(".fitted {{ text-fit: {text_fit} }}"),
      ),
      200.0,
    )
  };

  assert_eq!(boxes("grow"), boxes("none"));
}

/// A flexbox that breaks lays an item out provisionally, and a monolithic box under the item lays
/// out again for its page, so what it holds ends there and frees its layouts.
#[test]
fn monolithic_content_under_a_flex_item_frees_its_layouts() {
  for (direction, wraps_table) in [
    ("column", false),
    ("column", true),
    ("row", false),
    ("row", true),
  ] {
    let rows = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9"].map(|id| {
      let inner = block(&format!("{id}-inner"), "h60");
      let monolithic = div("inline-block", [inner]);

      (id, div("block", [monolithic]))
    });
    let item = if wraps_table {
      div("block", [table(rows)])
    } else {
      table(rows)
    };
    let flexbox = div("flex", [item]);
    let tree = render(
      root([flexbox, block("tail", "h300")]),
      &format!(
        ".flex {{ display: flex; flex-direction: {direction} }} \
          .inline-block {{ display: inline-block; width: 100px }}"
      ),
    );
    let mut layout = PagedLayout::new(&tree, page(200.0), usize::MAX).with_release();
    let mut pages = 0;

    while layout.next_page().expect("page lays out") {
      pages += 1;
      layout.release(pages);
    }

    assert!(
      is_released(&layout, "r0-inner"),
      "{direction} {wraps_table}"
    );
    assert!(
      is_released(&layout, "r9-inner"),
      "{direction} {wraps_table}"
    );
  }
}

/// A flexbox that breaks reads its item's break values from a measure, which carries the forced
/// break of a first row as a layout of the rows does.
#[test]
fn a_forced_break_before_a_first_row_reaches_the_flexbox_that_holds_its_table() {
  for direction in ["column", "row"] {
    let rows = ["r0", "r1"].map(|id| (id, block(&format!("{id}-cell"), "h60")));
    let item = div("block", [table(rows)]);
    let flexbox = div("flex", [item]);
    let (boxes, page_count) = pages(
      &render(
        root([block("intro", "h60"), flexbox]),
        &format!(
          ".flex {{ display: flex; flex-direction: {direction} }} \
            #r0 {{ break-before: page }}"
        ),
      ),
      200.0,
    );

    assert_eq!(page_count, 2, "{direction}");
    assert_eq!(boxes["r0"], [placed(1, 0.0, 60.0)], "{direction}");
  }
}

/// Cards in a column, the first breaking with cloned decorations.
fn cloned_cards(first: Node) -> BTreeMap<String, Vec<Placed>> {
  let card = |id: &str, child: Node| div("column card", [child]).with_id(id);
  let tree = render(
    root([div(
      "column",
      [card("card1", first), card("card2", block("b", "h40"))],
    )]),
    ".card { box-decoration-break: clone; padding: 20px }",
  );

  pages(&tree, 200.0).0
}

#[test]
fn an_item_after_a_cloned_item_that_broke_starts_below_its_last_fragment() {
  let boxes = cloned_cards(block("a", "h300"));

  // The 300px content and the padding of both fragments make 380px.
  assert_eq!(
    boxes["card1"],
    [placed(0, 0.0, 200.0), placed(1, 0.0, 180.0)]
  );
  // The 20px left on the second page cannot hold its padding and content, so it moves on.
  assert_eq!(boxes["card2"], [placed(2, 0.0, 80.0)]);
}

#[test]
fn an_item_after_a_cloned_item_that_pushed_a_child_starts_below_its_last_fragment() {
  let first = div("block", [block("a", "h120"), block("avoid", "h60 avoid")]);
  let boxes = cloned_cards(first);

  assert_eq!(
    boxes["card1"],
    [placed(0, 0.0, 200.0), placed(1, 0.0, 100.0)]
  );
  assert_eq!(boxes["card2"], [placed(1, 100.0, 80.0)]);
}

/// WPT `css-break/flexbox/single-line-column-flex-fragmentation-072.html` on pages.
#[test]
fn a_column_item_that_grew_pushes_later_items_down_while_its_overflow_continues() {
  let first = div(
    "block",
    [
      block("a", "h60 avoid"),
      block("b", "h60 avoid"),
      div("block h0", [block("tall", "h100")]),
    ],
  )
  .with_id("first");

  check(
    root([div("column", [first, block("second", "h40")])]),
    "",
    100.0,
    "first=0:0+100,1:0+60,2:0+0 second=1:60+40",
  );
}

#[test]
fn a_table_measures_its_captions_once_across_pages() {
  let captions = (0..40).map(|_| div("caption h20", [])).collect::<Vec<_>>();
  let boxes = render(root([div("table", captions)]), "");
  let mut layout = PagedLayout::new(&boxes, page(100.0), usize::MAX);
  while layout.next_page().unwrap() {}
  assert_eq!(layout.page_count(), 8);
  assert_eq!(layout.tree().caption_measures, 40);
}

#[test]
fn a_positioned_box_resolves_its_offset_only_when_found_and_when_it_starts() {
  let mut children = (0..40)
    .rev()
    .map(|i| div(format!("absolute h10 item{i}"), []))
    .collect::<Vec<_>>();
  children.push(div("block spacer", []));
  let positions: String = (0..40)
    .map(|i| format!(".item{i} {{top:{}px}}", i * 100 + 5))
    .collect();
  let boxes = render(
    root([div("block rel", children)]),
    &format!("{positions}.spacer {{height:4000px}}"),
  );
  let mut layout = PagedLayout::new(&boxes, page(100.0), usize::MAX);
  while layout.next_page().unwrap() {}
  assert_eq!(layout.page_count(), 40);
  assert_eq!(layout.tree().positioned_offsets, 79);
}

#[cfg(feature = "html")]
#[test]
fn doubling_nesting_depth_bounds_layout_work() {
  const GRID: &str = "display:grid";
  const AUTO: &str = "display:grid;grid-template-columns:auto auto";
  const FR: &str = "display:grid;grid-template-columns:1fr 1fr";
  const SUBGRID: &str = "display:grid;grid-template-columns:subgrid;grid-template-rows:subgrid";
  const RATIO: &str = "aspect-ratio:2";
  const FLEX_RATIO: &str = "display:flex;aspect-ratio:1;min-height:0";
  const TEXT: &str = "<div>aa bbbb c</div>";
  const FLOAT: &str = r#"<div style="float:left">ff f</div>"#;
  const TALL: &str = r#"<div style="height:120px">tall</div>"#;
  const PERCENT: &str = r#"<div style="width:50%;height:50%">p p</div>"#;

  // A page repeats its ancestors. A changed row height can change every nested ratio's minimum.
  let mut failures = Vec::new();
  for (styles, sibling, paged, quadratic) in [
    (["display:table-cell;height:100%"; 2], FLOAT, false, false),
    (["display:flex;flex-wrap:wrap"; 2], TEXT, true, false),
    ([GRID; 2], TEXT, true, false),
    (["display:inline-grid"; 2], FLOAT, true, false),
    (
      ["display:grid;grid-template-columns:min-content"; 2],
      TEXT,
      true,
      false,
    ),
    (
      ["display:grid;grid-template-columns:max-content"; 2],
      FLOAT,
      true,
      false,
    ),
    ([GRID; 2], TALL, true, true),
    ([SUBGRID, FLEX_RATIO], TEXT, false, true),
    ([AUTO, FLEX_RATIO], TEXT, false, true),
    ([FR, FLEX_RATIO], FLOAT, false, true),
    ([GRID, RATIO], FLOAT, false, true),
    ([AUTO, RATIO], PERCENT, false, true),
    ([SUBGRID, RATIO], TALL, true, true),
    ([AUTO, FLEX_RATIO], TALL, true, true),
    ([SUBGRID, FLEX_RATIO], TEXT, true, true),
  ] {
    let calls = |depth: usize| {
      let mut html = String::from("xx yy");
      for level in (0..depth).rev() {
        html = format!(
          r#"<div style="{}">{sibling}{html}</div>"#,
          styles[level % 2]
        );
      }
      let root = crate::html::from_html(&html, Default::default()).unwrap();
      let boxes = render(root, "");
      if paged {
        let mut layout = PagedLayout::new(&boxes, page(200.0), 500).with_release();
        let mut calls = 0;
        while layout.next_page().unwrap() {
          calls += layout.tree().layout_calls();
        }
        calls
      } else {
        let mut tree = LayoutTree::new(&boxes);
        tree.compute_layout(Size::all(crate::geometry::AvailableSpace::Definite(200.0)));
        tree.layout_calls()
      }
    };
    let depth = if styles[0].starts_with("display:table-cell") {
      32
    } else {
      8
    };
    let small = calls(depth);
    let large = calls(depth * 2);
    let factor = if quadratic { 9 } else { 5 };
    if 2 * large > factor * small {
      failures.push((styles, sibling, small, large));
    }
  }
  assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn a_paged_flex_line_uses_the_baseline_of_a_nested_line() {
  let text = div("flex baseline", [Node::text("xx yy")]).with_id("text");
  let item = div("flex", [text]).with_id("item");
  let boxes = render(
    root([div("flex baseline", [item])]),
    ".baseline { align-items: baseline; font: 16px/20px Geist }",
  );
  let (fragments, _) = pages(&boxes, 200.0);
  assert_eq!(fragments["item"][0].origin.y, 0.0);
  assert_eq!(fragments["text"][0].origin.y, 0.0);
}
