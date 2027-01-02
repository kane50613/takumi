//! Layout of an independent node tree: the main content or a header/footer band.

use std::mem::take;

use takumi_core::{
  RenderOptions,
  context::BoxStyle,
  geometry::Size,
  layout::{
    node::{Node, NodeKind},
    omissions,
    page_sizes::{PageSizer, PageSizes},
    paged_layout::PagedLayout,
    tree::{BoxBuilder, Boxes, LayoutResults},
  },
  painter::OwnContent,
  scene::{Scene, SceneView},
  style::{Display, LengthUnit, Position, Style, ZIndex},
  viewport::Viewport,
};

use crate::{
  bands::{FixedTemplate, Repeatable, RepeatedBoxes},
  counters::{has_page_counters, substitute_page_counters, substitute_target_counters},
  options::PdfError,
  page::PageFrames,
  pagination::MAX_PAGES,
};

/// Optional prebuilt print box tree and animation-settling hook held by [`TreeInputs`].
///
/// Without `page-scenes` this is a zero-sized type so its hooks constant-fold away in builds such
/// as `takumi-pdf-wasm`.
#[derive(Default)]
pub struct PrintPrep {
  #[cfg(feature = "page-scenes")]
  pub(crate) prebuilt: Option<(Viewport, u64, Boxes)>,
  #[cfg(feature = "page-scenes")]
  pub(crate) settle: Option<fn(&[&Boxes]) -> u64>,
  #[cfg(feature = "page-scenes")]
  pub(crate) unculled: bool,
}

impl PrintPrep {
  #[inline]
  fn take_boxes(&mut self, _viewport: Viewport, _time_ms: u64) -> Option<Boxes> {
    #[cfg(feature = "page-scenes")]
    if self.prebuilt.as_ref().is_some_and(|(vp, t, boxes)| {
      *vp == _viewport && *t == _time_ms && (self.unculled || !boxes.has_timed_elements())
    }) {
      return self.prebuilt.take().map(|(_, _, boxes)| boxes);
    } else {
      self.prebuilt = None;
    }
    None
  }

  #[inline]
  fn take_settle(&mut self) -> Option<fn(&[&Boxes]) -> u64> {
    #[cfg(feature = "page-scenes")]
    {
      self.settle.take()
    }
    #[cfg(not(feature = "page-scenes"))]
    None
  }

  #[inline]
  fn is_unculled(&self) -> bool {
    #[cfg(feature = "page-scenes")]
    {
      self.unculled
    }
    #[cfg(not(feature = "page-scenes"))]
    false
  }

  #[inline]
  fn set_unculled(&mut self, _unculled: bool) {
    #[cfg(feature = "page-scenes")]
    {
      self.unculled = _unculled;
    }
  }
}

/// What every tree of a document lays out with: the main content or a header/footer band.
pub(crate) struct TreeInputs<'g> {
  pub(crate) document: RenderOptions<'g>,
  pub(crate) prep: PrintPrep,
}

impl TreeInputs<'_> {
  pub(crate) fn context(&self, viewport: Viewport) -> BoxStyle {
    let mut style = self.document.root_style(viewport);
    if self.prep.is_unculled() {
      style.disable_timed_culling();
    }
    style
  }

  /// Builds with `build`, asks the optional animation-settling hook once across the styled trees
  /// it produced, and rebuilds once if the settled timestamp differs or timed subtrees need culling.
  pub(crate) fn with_settled<T>(
    &mut self,
    node: Node,
    mut build: impl FnMut(&mut Self, Node) -> Result<T, PdfError>,
    collect_trees: impl for<'a> Fn(&'a T, &mut Vec<&'a Boxes>),
  ) -> Result<T, PdfError> {
    let Some(settle) = self.prep.take_settle() else {
      return build(self, node);
    };
    let retry = node.clone();
    self.prep.set_unculled(true);
    let built = build(self, node)?;
    self.prep.set_unculled(false);
    let mut trees = Vec::new();
    collect_trees(&built, &mut trees);
    let any_timed = trees.iter().any(|boxes| boxes.has_timed_elements());
    let target = settle(&trees);
    if target == self.document.time_ms && !any_timed {
      return Ok(built);
    }
    self.document.time_ms = target;
    build(self, retry)
  }

  pub(crate) fn prepare(&self, node: Node, viewport: Viewport) -> Result<PreparedTree, PdfError> {
    let node = fill_root(node, viewport);
    let boxes = Boxes::from_initial_containing_block(&self.context(viewport), node);

    omissions::report(&boxes);
    PreparedTree::lay_out(boxes, viewport)
  }

  /// Lays out a band template with the given counter values.
  pub(crate) fn prepare_band(
    &self,
    template: &Node,
    page: usize,
    pages: usize,
    viewport: Viewport,
  ) -> Result<PreparedTree, PdfError> {
    let mut node = template.clone();

    substitute_page_counters(&mut node, page, pages);
    // A band's target hooks name no page, so they empty.
    substitute_target_counters(&mut node, None, &|_: &str| None, &mut Vec::new());
    self.prepare(node, viewport)
  }

  /// The content laid out across pages, and the `fixed` subtrees attached to the initial
  /// containing block.
  pub(crate) fn prepare_paged(
    &mut self,
    node: Node,
    frames: &PageFrames,
  ) -> Result<(PagedContent, RepeatedBoxes), PdfError> {
    let (boxes, repeated) = self.prepare_root(node, frames)?;

    Ok((PagedContent::lay_out(boxes, frames.page_sizer())?, repeated))
  }

  /// The content tree to lay out across pages, and the `fixed` subtrees taken out of it. Those
  /// repeat on every page, so they lay out against each page area on their own.
  pub(crate) fn prepare_root(
    &mut self,
    node: Node,
    frames: &PageFrames,
  ) -> Result<(Boxes, RepeatedBoxes), PdfError> {
    let viewport = frames.first().column();
    let node = fill_root(node, viewport);
    // A repeated box holding a counter lays out again per page, from the subtree
    // its preorder position names in the tree it was taken from.
    let source = has_page_counters(&node).then(|| node.clone());
    let boxes = self
      .prep
      .take_boxes(viewport, self.document.time_ms)
      .unwrap_or_else(|| Boxes::from_initial_containing_block(&self.context(viewport), node));

    omissions::report(&boxes);

    let (boxes, fixed) = take_repeating_fixed(boxes);
    let repeated = frames.try_map_shared(
      |frame| frame.page_area,
      |frame| {
        let page_context = self.context(frame.page_area);

        fixed
          .iter()
          .map(|(node, parent)| {
            let template = source
              .as_ref()
              .zip(node.root().source_order())
              .and_then(|(source, index)| Some((index, node_in_source_order(source, index)?)))
              .filter(|(_, template)| has_page_counters(template))
              .map(|(source_order, template)| FixedTemplate {
                node: template.clone(),
                parent: parent.clone(),
                source_order,
              });
            let prepared =
              PreparedTree::lay_out(page_root(&page_context, node.clone()), frame.page_area)?;

            Ok(Repeatable::fixed(prepared, template))
          })
          .collect::<Result<Vec<_>, PdfError>>()
      },
    )?;

    Ok((boxes, repeated))
  }
}

/// Whether a node's own content draws anything, i.e. whether a tagged content sequence around it
/// would be non-empty.
pub(crate) fn draws(content: &OwnContent<'_>) -> bool {
  match content {
    OwnContent::Inline(..) | OwnContent::InlineLayer(..) => true,
    OwnContent::Image(_) => cfg!(feature = "images"),
    OwnContent::None => false,
  }
}

/// A node tree taken through layout and scene building, ready to emit.
pub(crate) struct PreparedTree {
  pub(crate) scene: Scene,
}

impl PreparedTree {
  pub(crate) fn lay_out(boxes: Boxes, viewport: Viewport) -> Result<Self, PdfError> {
    Ok(Self {
      scene: Scene::lay_out(boxes, viewport, true)?,
    })
  }

  /// The size the caller's node laid out at, inside [`fill_root`]'s page-wide box.
  pub(crate) fn content_size(&self) -> Size<f32> {
    let results = &self.scene.results;

    results
      .children_of(self.scene.boxes.root())
      .next()
      .map_or(self.scene.size, |child| results.layout(child.id).size)
  }

  /// Whether a repeated box paints under the content, which is what a negative
  /// `z-index` asks for.
  pub(crate) fn paints_below(&self) -> bool {
    self.scene.boxes.root().children().next().is_some_and(
      |child| matches!(child.context.style.box_data.z_index, ZIndex::Integer(index) if index < 0),
    )
  }

  pub(crate) fn view(&self) -> SceneView<'_> {
    self.scene.view()
  }
}

pub(crate) struct PagedContent {
  pub(crate) boxes: Boxes,
  results: LayoutResults,
  pub(crate) sizes: PageSizes,
}

impl PagedContent {
  pub(crate) fn lay_out(boxes: Boxes, sizer: PageSizer) -> Result<Self, PdfError> {
    let mut layout = PagedLayout::new(&boxes, sizer, MAX_PAGES);

    while layout.next_page()? {}

    let (results, sizes) = layout.into_results();

    Ok(Self {
      boxes,
      results,
      sizes,
    })
  }

  pub(crate) fn layout(&self) -> &LayoutResults {
    &self.results
  }

  pub(crate) fn into_parts(self) -> (Boxes, LayoutResults, PageSizes) {
    (self.boxes, self.results, self.sizes)
  }
}

// The root fills the content box like a browser body, and keeps the margins of what it holds
// inside it.
pub(crate) fn fill_root(node: Node, viewport: Viewport) -> Node {
  let mut style = Style::default()
    .display(Display::FlowRoot)
    .width(100.0.percent());

  if viewport.size.height.is_some() {
    style = style.height(100.0.percent());
  }

  Node::container([node]).with_style(style)
}

/// The node at a source order, counted the way the render tree numbers the
/// source tree it is built from.
fn node_in_source_order(node: &Node, index: usize) -> Option<&Node> {
  fn walk<'n>(node: &'n Node, index: usize, cursor: &mut usize) -> Option<&'n Node> {
    if *cursor == index {
      return Some(node);
    }
    *cursor += 1;
    let NodeKind::Container { children } = &node.kind else {
      return None;
    };

    children.iter().find_map(|child| walk(child, index, cursor))
  }

  walk(node, index, &mut 0)
}

// ponytail: a repeated box with no insets paints at the page area's origin.
// Blink keeps the box's hypothetical static position instead
// (`out_of_flow_layout_part.cc`), which needs the offset the box had in the
// flow it was taken out of.
/// Takes out the `fixed` boxes the initial containing block holds, each with the context of the box
/// it was in. A box that establishes a containing block of its own keeps its `fixed` descendants,
/// which stay in the flow and paginate with it.
fn take_repeating_fixed(boxes: Boxes) -> (Boxes, Vec<(Boxes, BoxStyle)>) {
  if !boxes
    .root()
    .descendants()
    .any(|node| node.context.style.base_data.position == Position::Fixed)
  {
    return (boxes, Vec::new());
  }

  let mut builder = BoxBuilder::default();
  let root = builder.reopen(boxes);
  let mut fixed = Vec::new();
  let mut parents = Vec::new();
  let mut pending = vec![(root, root)];

  while let Some((parent, id)) = pending.pop() {
    let style = &builder[id].context.style;

    if id != root && style.base_data.position == Position::Fixed {
      fixed.push(id);
      parents.push(parent);
    } else if id == root || !style.contains_fixed_descendants() {
      pending.extend(builder.children(id).iter().rev().map(|&child| (id, child)));
    }
  }

  let contexts: Vec<BoxStyle> = parents
    .iter()
    .map(|&parent| builder[parent].context.clone())
    .collect();

  parents.dedup();
  for parent in parents {
    let mut children = take(builder.children_mut(parent));

    children.retain(|&child| builder[child].context.style.base_data.position != Position::Fixed);
    *builder.children_mut(parent) = children;
  }

  let (boxes, fixed) = builder.finish_apart(root, &fixed);

  (boxes, fixed.into_iter().zip(contexts).collect())
}

/// The page area a repeated box positions against, as a layout root ignores its own insets.
pub(crate) fn page_root(context: &BoxStyle, child: Boxes) -> Boxes {
  let area = Node::container([]).with_style(
    Style::default()
      .display(Display::Block)
      .width(100.0.percent())
      .height(100.0.percent()),
  );
  let mut builder = BoxBuilder::default();
  let area = builder.reopen(Boxes::from_node(context, area));
  let child = builder.reopen(child);

  builder.children_mut(area).push(child);
  builder.finish(area)
}
