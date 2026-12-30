//! Checks run on every document of the fragmentation tests: paged layout stepped a page at a time
//! agrees with the layout driven to the end, and so does the view of it while it steps.

use rustc_hash::FxHashMap;

use crate::{
  geometry::Size,
  layout::{
    page_sizes::PageSizer,
    paged_layout::PagedLayout,
    tree::{BoxId, Boxes, LayoutResults},
  },
  paint_chunk::PaintChunk,
  scene::{PageWindows, PagedScene, SceneBounds, SceneRef, StackingContextNode},
};

/// What `view` answers for every box, as text, with the pages up to `page_count` to ask about.
fn answers(boxes: &Boxes, view: &LayoutResults, page_count: usize) -> Vec<String> {
  view
    .ids()
    .map(|node| {
      let fragment_count = view.fragment_containers(node).count();
      let mut answer = format!("{:?}", view.layout(node));

      for fragment in 0..=fragment_count {
        answer += &format!(
          " {:?} {} {:?}",
          view.fragment_layout(node, fragment),
          view.is_repeated_fragment(node, fragment),
          view.table_fragment(node, fragment)
        );
      }
      answer += &format!(
        " {:?} {} {}",
        view.fragment_containers(node).collect::<Vec<_>>(),
        view.is_hidden_for_paint(node),
        view.is_line_clamp_clipped_float(node),
      );
      for child in view.children_of(boxes.get(node)) {
        answer += &format!(" ({:?} {:?})", child.id, view.hoisted_cb(child.id));
      }
      for container in 0..=page_count {
        answer += &format!(
          " {:?} {:?}",
          view.fragments_in(node, container).collect::<Vec<_>>(),
          view
            .children_in(boxes.get(node), container, |_| container)
            .iter()
            .map(|child| child.id)
            .collect::<Vec<_>>()
        );
      }
      answer
    })
    .collect()
}

fn snapshot(results: &LayoutResults) -> Vec<String> {
  results
    .ids()
    .map(|node| {
      format!(
        "{:?} {:?}",
        results.fragments(node),
        results.hoisted_cb(node)
      )
    })
    .collect()
}

/// Lays `root` out a page at a time and to the end, and checks that they agree and that each page
/// paints from its window.
pub(crate) fn check(root: &Boxes, page_size: Size<f32>) {
  check_pages(root, page_size, true);
}

/// [`check`] for a document whose pages paint from their windows only once every page is laid out.
pub(crate) fn check_when_finished(root: &Boxes, page_size: Size<f32>) {
  check_pages(root, page_size, false);
}

fn check_pages(root: &Boxes, page_size: Size<f32>, streams: bool) {
  let (expected, sizes) =
    LayoutResults::compute_pages(root, PageSizer::uniform(page_size), usize::MAX)
      .expect("pages lay out");
  let expected_pages = sizes.len();
  let mut layout = PagedLayout::new(root, PageSizer::uniform(page_size), usize::MAX);
  let mut finalized = Vec::new();

  while layout.next_page().expect("page lays out") {
    let finalized_pages = layout.finalized_pages();

    assert!(finalized_pages <= layout.page_count());
    assert!(
      finalized_pages >= finalized.len(),
      "a page that was final stays final"
    );
    finalized = (0..finalized_pages)
      .map(|page| layout.results().fragment_in(BoxId::ROOT, page))
      .collect();
    assert_child_links(root, layout.results());
  }

  assert!(layout.is_finished());
  assert_eq!(layout.page_count(), expected_pages);

  assert_hoisting(&layout);
  assert_windows(root, page_size, streams);

  let live = answers(root, layout.results(), expected_pages);
  let (results, _) = layout.into_results();

  assert_eq!(snapshot(&results), snapshot(&expected));
  assert_eq!(
    live,
    answers(root, &results, expected_pages),
    "the live view and the finished results agree"
  );
  for (page, fragment) in finalized.into_iter().enumerate() {
    assert_eq!(fragment, results.fragment_in(BoxId::ROOT, page));
  }
}

/// Checks that the children each fragment of a broken box links are those a scan of every child
/// finds there.
fn assert_child_links(boxes: &Boxes, view: &LayoutResults) {
  for node in view.ids() {
    let fragments: Vec<usize> = view
      .fragment_containers(node)
      .map(|(index, _)| index)
      .collect();

    if fragments.len() < 2 {
      continue;
    }

    for fragment in fragments {
      let held: Vec<_> = view
        .children_of(boxes.get(node))
        .filter(|child| {
          view
            .fragment_containers(child.id)
            .any(|(_, container)| container == fragment)
        })
        .collect();

      assert!(
        view
          .children_in(boxes.get(node), fragment, |_| fragment)
          .to_vec()
          == held,
        "the links of {node:?}'s fragment {fragment}"
      );
    }
  }
}

/// Checks the view names the box that positioned each box the way the finished layout did: the
/// last node in layout order whose hoisted children hold it, unless that is the box's parent.
fn assert_hoisting(layout: &PagedLayout<'_>) {
  let tree = layout.tree();
  let view = layout.results();
  let mut containing_blocks = FxHashMap::default();

  for (&(container, _), children) in &tree.results.hoisted_children {
    for &child in children {
      let last = containing_blocks.entry(usize::from(child)).or_insert(0);
      *last = (*last).max(usize::from(container));
    }
  }
  for node in tree.results.ids() {
    let index = usize::from(node);

    for child in view.children_of(tree.layout_box(node)) {
      assert_eq!(
        view.hoisted_cb(child.id),
        containing_blocks
          .get(&usize::from(child.id))
          .filter(|&&container| container != index)
          .map(|&container| BoxId::new(container)),
      );
    }
  }
}

fn page_chunks(
  contexts: &[StackingContextNode],
  page: usize,
  page_height: f32,
) -> Vec<(PaintChunk<'_>, String)> {
  let (top, bottom) = (page as f32 * page_height, (page + 1) as f32 * page_height);
  let reaches = |bounds: Option<SceneBounds>| {
    bounds.is_none_or(|bounds| {
      !bounds.is_empty() && (bounds.top as f32) < bottom && (bounds.bottom as f32) > top
    })
  };

  PaintChunk::in_paint_order(contexts)
    .into_iter()
    .filter(|chunk| reaches(chunk.node.paint_bounds))
    .map(|chunk| {
      let paint = chunk.node;
      let text = format!(
        "{:?} {} {:?} {:?} {:?} {:?} {:?}",
        paint.subtree,
        paint.fragment_index,
        chunk.part,
        paint.transform,
        paint.paint_bounds,
        paint.paint_offset,
        paint.container_size
      );

      (chunk, text)
    })
    .collect()
}

/// Compares each window's chunks and fragment layouts with the scene of every page.
fn assert_windows(root: &Boxes, page_size: Size<f32>, streams: bool) {
  let whole = PagedScene::lay_out(
    root.clone(),
    PageSizer::uniform(page_size),
    usize::MAX,
    true,
  )
  .expect("pages lay out")
  .into_scene();
  let mut layout = PagedLayout::new(root, PageSizer::uniform(page_size), usize::MAX);
  let mut windows = PageWindows::default();
  let mut emitted = 0;

  loop {
    let stepped = layout.next_page().expect("page lays out");

    windows
      .refresh(
        root,
        layout.results(),
        layout.sizes(),
        layout.finalized_pages(),
      )
      .expect("pages refresh");

    let ready = if layout.is_finished() {
      layout.page_count()
    } else if streams {
      layout.settled_pages()
    } else {
      0
    };

    for page in emitted..ready {
      let pages = windows.pages_reaching(layout.sizes(), page);
      let window = SceneRef::window(root, layout.results(), layout.sizes(), &pages, true)
        .expect("window builds");
      let expected = page_chunks(&whole.contexts, page, page_size.height);

      let actual = page_chunks(&window.contexts, page, page_size.height);
      assert_eq!(actual.len(), expected.len(), "chunks on page {page}");
      for ((window_chunk, actual), (whole_chunk, expected)) in actual.iter().zip(&expected).rev() {
        assert_eq!(actual, expected, "page {page} from {pages:?}");
        assert_eq!(
          window_chunk
            .node
            .layout(window.results)
            .expect("window layout"),
          whole_chunk
            .node
            .layout(&whole.results)
            .expect("whole layout"),
          "fragment on page {page}"
        );
      }
    }
    emitted = emitted.max(ready);
    if !stepped {
      break;
    }
  }
  assert_eq!(emitted, layout.page_count());
}
