//! Backend-agnostic paint scene: the stacking-context tree that decides paint order, grouping, and
//! bounds.

#[cfg(all(test, feature = "fragmentation"))]
use crate::layout::tree::OrderedChild;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
  context::ResolvedStyle,
  error::{Error, Result},
  font_style::SizedFontStyle,
  geometry::{ComputedLayout, NodeId, Point, Size, transformed_rect_extents},
  layout::{
    decoration::OutlineGeometry,
    inline::{FragmentItems, InkBox, OutlineOrder},
    layout_view::LayoutView,
    tree::{ContainingBlocks, LayoutResults, RenderNode, StitchedFragment},
  },
  paint_chunk::PaintChunk,
  paint_property::{
    ClipId, ContainerContents, EffectKind, LineClampFloatClip, NodeProperties, PropertyState,
    PropertyTrees,
  },
  painter::{BoxPainter, OverflowClip, OwnContent},
  shadow::SizedShadow,
  sort_key::{sort_by, sort_by_key},
  style::{Affine, BlurType, ComputedStyle, Display, Float, SizingContext, expand_filter_bounds},
  viewport::Viewport,
};
#[cfg(feature = "fragmentation")]
use crate::{
  layout::page_sizes::{PageSizer, PageSizes},
  paint_chunk::ChunkPart,
  painter::LineItem,
};

/// A node's resolved paint inputs.
#[derive(Clone)]
pub struct NodePaint {
  /// The box and its descendants in preorder, including boxes on inline layers.
  pub subtree: std::ops::Range<usize>,
  /// Layout id of the node.
  pub node_id: NodeId,
  /// Which of the node's fragments it paints.
  pub fragment_index: usize,
  /// The fragment index of the root of the stacking context it paints in, which tells the roots
  /// of a fragmented root box apart.
  pub(crate) context_fragment: usize,
  /// Accumulated transform applied when painting.
  pub transform: Affine,
  /// Blink's paint offset of the border box: where it sits in the space paint snaps to pixels in.
  pub paint_offset: Point<f32>,
  /// Where the page the fragment was laid out on starts, `0.0` without pages.
  pub page_top: f32,
  /// Containing-block size; `None` on an axis is indefinite.
  pub container_size: Size<Option<f32>>,
  /// Device-space bounds of the paint output, if any.
  pub paint_bounds: Option<SceneBounds>,
  /// The clips and effects it paints under.
  pub properties: NodeProperties,
  /// What it paints of its block's inline content when it is a `display: inline` element painting
  /// as a layer of its own; `node_id` and `fragment_index` then name its block's fragment.
  pub inline_layer: Option<InlineLayer>,
  /// When the inline content it paints holds an outlined element, the order of each
  /// block-in-inline in the content and where the outline phase paints its outline among the
  /// elements'.
  pub(crate) inline_outlines: Option<Vec<(usize, OutlineOrder)>>,
  /// Whether it paints an outline of its own, which an inline layer paints among its inline
  /// content's.
  pub(crate) outline: bool,
  /// The canvas it paints instead of its box, when its node is the root element.
  pub(crate) canvas: Option<PaintedCanvas>,
}

/// The canvas a root element's background covers: the viewport, or the area of a page.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PaintedCanvas {
  size: Size<f32>,
  /// The root element's box, in the space paint snaps to pixels in, which positions the background.
  pub(crate) root: StitchedFragment,
}

impl PaintedCanvas {
  /// The canvas as a box at `location`.
  pub(crate) fn layout(self, location: Point<f32>) -> ComputedLayout {
    ComputedLayout {
      location,
      size: self.size,
      ..ComputedLayout::default()
    }
  }
}

/// A `display: inline` element painting as a layer of its own, as Blink paints the self-painting
/// `PaintLayer` of a `LayoutInline`.
///
/// Approximate: its box is the union of its fragments' border boxes on its block's lines, where
/// Blink places each fragment on its own.
#[derive(Clone, Copy, Debug)]
pub struct InlineLayer {
  /// The element's decoration id among the spans its block's inline content opens.
  pub(crate) span: usize,
  pub(crate) block_order: usize,
  #[cfg(feature = "paint-tree")]
  /// How far the element's path runs past its block's.
  pub(crate) span_depth: usize,
  /// The union of its fragments' border boxes, placed in its block's border box.
  pub(crate) layout: ComputedLayout,
  /// The layout of its block's fragment, whose inline content it paints part of.
  pub(crate) block: ComputedLayout,
}

impl RenderNode {
  pub(crate) fn paint_layout(
    &self,
    parent: Point<f32>,
    mut layout: ComputedLayout,
  ) -> ComputedLayout {
    let style = &self.context.style;
    let local = style.local_transform(layout.size.width, layout.size.height, &self.context.sizing);
    layout.location = style.paint_offset_after_translation(parent + layout.location, local);
    layout
  }
}

impl NodePaint {
  /// The box this paint belongs to, including a span on an inline layer.
  pub fn resolve<'a>(&self, root: &'a RenderNode) -> Option<&'a RenderNode> {
    root.box_at(self.subtree.start)
  }

  /// The child indices of this box in a serialized document.
  pub fn path_in(&self, root: &RenderNode) -> Vec<usize> {
    root
      .inline_child_path(self.subtree.start)
      .unwrap_or_default()
      .into_vec()
  }

  /// The fragment's layout with its border box in the space that paint snaps to pixels in.
  pub fn layout(&self, results: LayoutView<'_>) -> Result<ComputedLayout> {
    if let Some(canvas) = self.canvas {
      return Ok(canvas.layout(self.paint_offset));
    }

    Ok(ComputedLayout {
      location: self.paint_offset,
      ..match self.inline_layer {
        Some(layer) => layer.layout,
        None => results.fragment_layout(self.node_id, self.fragment_index)?,
      }
    })
  }

  /// Visits the named border boxes this paint owns, with the line of each inline fragment.
  #[cfg(feature = "fragmentation")]
  pub fn for_each_named_rect(
    &self,
    scene: SceneView<'_>,
    mut visit: impl FnMut(&str, Point<f32>, Size<f32>, Option<(LineItem, f32)>),
  ) {
    let Some(node) = self.resolve(scene.root) else {
      return;
    };
    let Ok(layout) = self.layout(scene.results) else {
      return;
    };
    if self.inline_layer.is_none()
      && node.context.style.is_visible()
      && let Some(id) = node.node.as_ref().and_then(|source| source.id())
    {
      visit(id, Point::ZERO, layout.size, None);
    }
    if self.inline_layer.is_some() || node.should_create_inline_layout() {
      let content = OwnContent::of_paint(scene, node, self);
      let font_style = content.font_style(&node.context);
      if let Some(items) = content.fragment_items(&font_style) {
        for (id, origin, size, line) in items.named_rects(&content) {
          visit(id, origin, size, Some((line, layout.size.width)));
        }
      }
    }
  }

  /// The fragment it paints placed in its box's fragments stitched together, from `results`.
  pub(crate) fn stitched_fragment(&self, results: LayoutView<'_>) -> Result<StitchedFragment> {
    let mut fragment = match self.inline_layer {
      Some(layer) => StitchedFragment::unbroken(layer.layout),
      None => results.stitched_fragment(self.node_id, self.fragment_index)?,
    };
    fragment.layout.location = self.paint_offset;
    Ok(fragment)
  }
}

/// Device-space integer bounds of a node or stacking context's paint output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneBounds {
  /// Left edge, inclusive; negative past the canvas's left edge.
  pub left: i32,
  /// Top edge, inclusive; negative past the canvas's top edge.
  pub top: i32,
  /// Right edge, exclusive.
  pub right: i32,
  /// Bottom edge, exclusive.
  pub bottom: i32,
}

impl SceneBounds {
  /// The pixels a rectangle of `size` at the origin covers under `transform`.
  pub fn of_rect(size: Size<f32>, transform: Affine) -> Option<Self> {
    let (min_x, min_y, max_x, max_y) = transformed_rect_extents(Point::ZERO, size, transform)?;
    // Empty bounds mean "paints nothing"; None means "unknown" and forces full-viewport isolation.
    Some(Self::enclosing(min_x, min_y, max_x, max_y))
  }

  /// The pixels these bounds cover once `transform` moves them.
  pub fn mapped(self, transform: Affine) -> Option<Self> {
    Self::of_rect(
      Size {
        width: self.right as f32 - self.left as f32,
        height: self.bottom as f32 - self.top as f32,
      },
      transform * Affine::translation(self.left as f32, self.top as f32),
    )
  }

  /// Whether the bounds enclose zero area.
  pub fn is_empty(self) -> bool {
    self.left >= self.right || self.top >= self.bottom
  }

  /// The pixels a rectangle from `(left, top)` to `(right, bottom)` touches, as
  /// `gfx::ToEnclosingRect` rounds it.
  pub fn enclosing(left: f32, top: f32, right: f32, bottom: f32) -> Self {
    Self {
      left: left.floor() as i32,
      top: top.floor() as i32,
      right: right.ceil() as i32,
      bottom: bottom.ceil() as i32,
    }
  }

  /// The smallest bounds holding both, as `gfx::Rect::Union` builds them.
  pub fn union(self, other: Self) -> Self {
    Self {
      left: self.left.min(other.left),
      top: self.top.min(other.top),
      right: self.right.max(other.right),
      bottom: self.bottom.max(other.bottom),
    }
  }
}

/// What a [`PaintItem`] paints.
#[derive(Clone)]
pub enum PaintItemKind {
  /// A single node's paint inputs.
  Node(NodePaint),
  /// Index of a nested stacking context.
  Context(usize),
  /// A table's collapsed borders, which paint once its cells' backgrounds have, as Blink paints
  /// them in the descendant block backgrounds phase.
  CollapsedBorders(NodePaint),
}

/// A paint entry plus its z-index and source order, which together order it uniquely.
#[derive(Clone)]
pub struct PaintItem {
  /// The node or nested stacking context to paint.
  pub kind: PaintItemKind,
  z_index: i32,
  source_order: usize,
  /// Whether an in-flow item paints whole with the content, as a flex or grid item does.
  atomic: bool,
}

impl PaintItem {
  fn z_order(&self) -> (i32, usize) {
    (self.z_index, self.source_order)
  }

  /// What the item paints in a phase painting `part`: a nested context paints whole once.
  pub(crate) fn part_in(&self, part: BoxPart) -> Option<BoxPart> {
    match (&self.kind, part) {
      (PaintItemKind::Node(_), part) => Some(part),
      (PaintItemKind::CollapsedBorders(_), BoxPart::Content) => None,
      (PaintItemKind::CollapsedBorders(_), part) => Some(part),
      (PaintItemKind::Context(_), BoxPart::Whole) => Some(BoxPart::Whole),
      (PaintItemKind::Context(_), BoxPart::Decorations) => (!self.atomic).then_some(BoxPart::Whole),
      (PaintItemKind::Context(_), BoxPart::Content) => self.atomic.then_some(BoxPart::Whole),
    }
  }
}

#[derive(Clone, Copy)]
/// The buckets of [CSS 2.1 Appendix E](https://www.w3.org/TR/CSS21/zindex.html) paint order.
enum PaintBucket {
  /// Negative `z-index`.
  Negative,
  /// In-flow, non-positioned boxes.
  InFlow,
  /// Non-positioned floats.
  Float,
  /// Positioned boxes and stacking contexts at `z-index: auto` or `0`, in tree order.
  Positioned,
  /// Positive `z-index`.
  Positive,
}

#[derive(Default)]
struct StackingBuckets {
  negative: Vec<PaintItem>,
  in_flow: Vec<PaintItem>,
  floats: Vec<PaintItem>,
  positioned: Vec<PaintItem>,
  positive: Vec<PaintItem>,
}

impl StackingBuckets {
  fn push(&mut self, bucket: PaintBucket, item: PaintItem) {
    match bucket {
      PaintBucket::Negative => self.negative.push(item),
      PaintBucket::InFlow => self.in_flow.push(item),
      PaintBucket::Float => self.floats.push(item),
      PaintBucket::Positioned => self.positioned.push(item),
      PaintBucket::Positive => self.positive.push(item),
    }
  }

  /// Orders the z-indexed buckets; the others are pushed in tree order already.
  fn sort(&mut self) {
    sort_by_key(&mut self.negative, PaintItem::z_order);
    sort_by_key(&mut self.positive, PaintItem::z_order);
  }

  /// Frees the room the buckets grew past their items: most boxes paint one item or none, and a
  /// scene keeps them all until the render ends.
  fn shrink_to_fit(&mut self) {
    self.negative.shrink_to_fit();
    self.in_flow.shrink_to_fit();
    self.floats.shrink_to_fit();
    self.positioned.shrink_to_fit();
    self.positive.shrink_to_fit();
  }

  fn in_paint_order(&self) -> [&[PaintItem]; 5] {
    [
      &self.negative,
      &self.in_flow,
      &self.floats,
      &self.positioned,
      &self.positive,
    ]
  }
}

/// Which part of a box a [`PaintPhase`] paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BoxPart {
  /// Everything the box paints.
  Whole,
  /// Its shadows, background and border.
  Decorations,
  /// Its text, replaced content and outline.
  Content,
}

/// One phase of painting a stacking context.
#[derive(Clone, Copy)]
pub(crate) enum PaintPhase<'a> {
  /// The context root's own content.
  RootContent,
  /// Items, each painting what [`PaintItem::part_in`] says for `part`.
  Items(&'a [PaintItem], BoxPart),
  /// The outlines of the in-flow boxes, then the root's own, before the children painting as
  /// layers of their own, as Blink's `PaintLayerPainter::PaintLayerContents` paints them.
  Outlines,
}

/// One stacking context: an optional root node and its descendants bucketed into CSS paint order.
pub struct StackingContextNode {
  /// The node that owns this context, one paint per fragment for the root of a paged scene.
  roots: Vec<NodePaint>,
  /// The canvas of each fragment of the root element, which only the scene's first context holds.
  canvases: Vec<NodePaint>,
  buckets: StackingBuckets,
  paint_bounds: Option<SceneBounds>,
}

impl StackingContextNode {
  /// The node that owns this context, if any (the synthetic root has none).
  pub fn root(&self) -> Option<&NodePaint> {
    self.roots.first()
  }

  /// Each fragment of the node that owns this context, in page order.
  pub fn roots(&self) -> &[NodePaint] {
    &self.roots
  }

  /// The canvases the root element's background paints, in page order.
  pub(crate) fn canvases(&self) -> &[NodePaint] {
    &self.canvases
  }

  /// The context's device-space paint bounds, once computed.
  pub fn paint_bounds(&self) -> Option<SceneBounds> {
    self.paint_bounds
  }

  /// Paint items grouped by stacking layer in paint order.
  pub fn in_paint_order(&self) -> [&[PaintItem]; 5] {
    self.buckets.in_paint_order()
  }

  /// The phases after the root's decorations, in [CSS 2.1 Appendix E](https://www.w3.org/TR/CSS21/zindex.html) order.
  pub(crate) fn paint_phases(&self) -> [PaintPhase<'_>; 8] {
    let buckets = &self.buckets;

    [
      PaintPhase::Items(&buckets.negative, BoxPart::Whole),
      PaintPhase::Items(&buckets.in_flow, BoxPart::Decorations),
      PaintPhase::Items(&buckets.floats, BoxPart::Whole),
      PaintPhase::RootContent,
      PaintPhase::Items(&buckets.in_flow, BoxPart::Content),
      PaintPhase::Outlines,
      PaintPhase::Items(&buckets.positioned, BoxPart::Whole),
      PaintPhase::Items(&buckets.positive, BoxPart::Whole),
    ]
  }

  fn with_root(root: Option<NodePaint>) -> Self {
    Self {
      roots: root.into_iter().collect(),
      canvases: Vec::new(),
      buckets: StackingBuckets::default(),
      paint_bounds: None,
    }
  }

  fn push_item(
    &mut self,
    bucket: PaintBucket,
    kind: PaintItemKind,
    z_index: i32,
    source_order: usize,
    atomic: bool,
  ) {
    self.buckets.push(
      bucket,
      PaintItem {
        kind,
        z_index,
        source_order,
        atomic,
      },
    );
  }
}

/// Where a box's children start: the device transform and Blink's paint offset of the space
/// their layout locations are measured in.
#[derive(Clone, Copy)]
struct ChildBase {
  transform: Affine,
  paint_offset: Point<f32>,
  page_top: f32,
}

struct StackingContextBuildVisit<'a> {
  current: &'a RenderNode,
  node_id: NodeId,
  fragment_index: usize,
  base: ChildBase,
  container_size: Size<Option<f32>>,
  /// The clip and effect the box starts from: its parent's contents state, with the clip of its
  /// containing block's contents when it is hoisted there.
  state: PropertyState,
  /// The context in-flow boxes and floats paint in.
  context_id: usize,
  /// The fragment index of that context's root.
  context_fragment: usize,
  /// The nearest stacking context, where positioned boxes paint.
  stacking_id: usize,
  /// The clip the nearest line-clamp container gives the floats it clips.
  line_clamp_float_clip: Option<LineClampFloatClip>,
  parent_display: Option<Display>,
  is_root: bool,
  /// What the visit of an inline layer carries besides its box.
  inline_layer: Option<Box<LayerVisit<'a>>>,
}

/// A visit of a `display: inline` element painting as a layer of its own.
struct LayerVisit<'a> {
  layer: InlineLayer,
  /// Its block's paint bounds, which hold its ink.
  bounds: Option<SceneBounds>,
  /// The clip its block's children start from, which the boxes inside it start from instead.
  block_clip: Option<ClipId>,
  /// The visits of the boxes inside it, as its block's children made them.
  inner: Vec<StackingContextBuildVisit<'a>>,
}

impl PaintBucket {
  /// The bucket a child with `style` paints in, and its z-index there.
  fn of(
    style: &ComputedStyle,
    is_flex_or_grid_item: bool,
    creates_stacking_context: bool,
  ) -> (Self, i32) {
    let z = style.paint_order_z(is_flex_or_grid_item);

    if z < 0 {
      (Self::Negative, z)
    } else if z > 0 {
      (Self::Positive, z)
    } else if creates_stacking_context
      || style.participates_in_positioned_paint_bucket(is_flex_or_grid_item)
    {
      (Self::Positioned, 0)
    } else if style.base_data.float != Float::None && !is_flex_or_grid_item {
      (Self::Float, 0)
    } else {
      (Self::InFlow, 0)
    }
  }

  /// Whether the bucket belongs to the nearest stacking context, not the nearest atomic box.
  fn lifts(&self) -> bool {
    matches!(self, Self::Negative | Self::Positioned | Self::Positive)
  }
}

/// What a scene is built from.
#[derive(Clone, Copy)]
pub struct SceneRequest<'a> {
  /// The tree to paint.
  pub root: &'a RenderNode,
  /// Its layout.
  pub layout_results: &'a LayoutResults,
  /// The size percentages of the root resolve against.
  pub container_size: Size<Option<f32>>,
  /// Whether to compute each node's paint bounds, which the raster and SVG backends clip and cull by.
  pub paint_bounds: bool,
}

impl SceneRequest<'_> {
  /// Flattens the node tree into CSS-ordered stacking contexts for painting.
  pub fn build(self) -> Result<SceneLayers> {
    build_layers(
      self.root,
      self.layout_results.view(),
      self.paint_bounds,
      &[RootFragment {
        fragment_index: 0,
        paint_offset: Point::ZERO,
        container_size: self.container_size,
      }],
      #[cfg(feature = "fragmentation")]
      None,
    )
  }
}

/// What a scene build saw of the out-of-flow boxes and their containing blocks.
#[cfg(feature = "fragmentation")]
#[derive(Default)]
struct BuildTrace {
  /// The fragments visited of boxes that positioned out-of-flow boxes as their containing block.
  containing_blocks: Vec<(NodeId, usize)>,
  /// The out-of-flow boxes among the children of the fragments visited, with their parents.
  out_of_flow: Vec<(NodeId, NodeId)>,
}

/// One of the root's fragments a scene paints, at its offset in the scene.
#[derive(Clone, Copy)]
struct RootFragment {
  fragment_index: usize,
  paint_offset: Point<f32>,
  /// The size percentages of the root resolve against in this fragment.
  container_size: Size<Option<f32>>,
}

/// The scene layers of the root fragments `roots` names, laid out as `layout_results` says.
fn build_layers(
  root: &RenderNode,
  layout_results: LayoutView<'_>,
  paint_bounds: bool,
  roots: &[RootFragment],
  #[cfg(feature = "fragmentation")] mut trace: Option<&mut BuildTrace>,
) -> Result<SceneLayers> {
  let mut contexts = vec![StackingContextNode::with_root(None)];
  let mut source_order = 0usize;
  let mut containing_blocks = ContainingBlocks::default();
  let mut properties = PropertyTrees::default();
  let mut contents: FxHashMap<NodeId, ContainerContents> = FxHashMap::default();
  let mut hoisted = HoistedFragments::default();
  // Each table with collapsed borders being visited: the context its boxes paint in, and its paint.
  let mut collapsed_borders: AfterVisits<(usize, NodePaint)> = AfterVisits::default();
  // The first root fragment pops first, so its page paints first.
  let mut visits: Vec<StackingContextBuildVisit<'_>> = roots
    .iter()
    .rev()
    .map(
      |&RootFragment {
         fragment_index,
         paint_offset,
         container_size,
       }| StackingContextBuildVisit {
        current: root,
        node_id: NodeId::ROOT,
        fragment_index,
        base: ChildBase {
          transform: Affine::translation(paint_offset.x, paint_offset.y),
          paint_offset,
          page_top: paint_offset.y,
        },
        container_size,
        state: PropertyState::default(),
        context_id: 0,
        context_fragment: fragment_index,
        stacking_id: 0,
        line_clamp_float_clip: None,
        parent_display: None,
        is_root: true,
        inline_layer: None,
      },
    )
    .collect();

  loop {
    // A table's collapsed borders follow every box inside it, once the last has been visited.
    while let Some((context_id, borders)) = collapsed_borders.pop_done(visits.len()) {
      contexts[context_id].push_item(
        PaintBucket::InFlow,
        PaintItemKind::CollapsedBorders(borders),
        0,
        source_order,
        false,
      );
      source_order += 1;
    }

    // A containing block's fragment visits the hoisted fragments it holds that no parent did,
    // once the last box inside it has been visited.
    while let Some((cb, deferred)) = hoisted.finished(visits.len()) {
      for mut visit in deferred.into_iter().rev() {
        let Some(container) = contents.get(&cb) else {
          continue;
        };

        (visit.base, visit.container_size) =
          containing_blocks.base_for(Some(cb), visit.base, visit.container_size);
        let clip = properties.positioned_clip(visit.state.clip, container.clip);
        properties.release_escaped_effects(visit.state.effect, container, clip);
        visit.state.clip = clip;
        visits.push(visit);
      }
    }

    let Some(visit) = visits.pop() else {
      break;
    };
    let current = visit.current;
    let layer = visit.inline_layer.as_deref();
    let layout = match layer {
      Some(layer) => layer.layer.layout,
      None => layout_results.fragment_layout(visit.node_id, visit.fragment_index)?,
    };
    if current.context.style.is_invisible() || layout_results.is_hidden_for_paint(visit.node_id) {
      continue;
    }

    let placed = visit.base.paint_offset + layout.location;
    // A transform or containment applies to no box that is not atomic.
    let local_transform = if layer.is_some() {
      Affine::IDENTITY
    } else {
      current.context.style.local_transform(
        layout.size.width,
        layout.size.height,
        &current.context.sizing,
      )
    };
    let mut current_transform = visit.base.transform;
    current_transform *= Affine::translation(layout.location.x, layout.location.y);
    current_transform *= local_transform;
    let child_base = ChildBase {
      transform: current_transform,
      paint_offset: if layer.is_some() {
        placed
      } else {
        current
          .context
          .style
          .paint_offset_after_translation(placed, local_transform)
      },
      page_top: visit.base.page_top,
    };
    let state = match visit.line_clamp_float_clip {
      Some(clip) if layout_results.is_line_clamp_clipped_float(visit.node_id) => {
        clip.apply(&mut properties, visit.state, &current.subtree())
      }
      _ => visit.state,
    };
    let line_clamp_float_clip = LineClampFloatClip::of(&current.context, layout, current_transform)
      .or(visit.line_clamp_float_clip);
    let overflow_clip = if layer.is_none()
      && current
        .context
        .style
        .resolve_overflows()
        .should_clip_content()
    {
      OverflowClip::for_fragment(
        &current.context,
        layout_results,
        visit.node_id,
        visit.fragment_index,
        child_base.paint_offset,
      )?
    } else {
      None
    };
    let node_properties = NodeProperties::build(
      &mut properties,
      state,
      &current.subtree(),
      &current.context,
      layout,
      current_transform,
      overflow_clip,
    );

    let items = layout_results.fragment_items(visit.node_id, visit.fragment_index);
    let node_paint = NodePaint {
      subtree: current.subtree(),
      context_fragment: visit.context_fragment,
      node_id: visit.node_id,
      fragment_index: visit.fragment_index,
      transform: current_transform,
      paint_offset: child_base.paint_offset,
      page_top: child_base.page_top,
      container_size: visit.container_size,
      paint_bounds: match layer {
        Some(layer) => layer.bounds,
        None => paint_bounds
          .then(|| {
            compute_node_paint_bounds(
              current,
              items,
              layout,
              current_transform,
              child_base.paint_offset,
            )
          })
          .flatten(),
      },
      properties: node_properties,
      inline_layer: layer.map(|layer| layer.layer),
      inline_outlines: inline_outlines(current, items, layer.map(|layer| layer.layer.span)),
      outline: layer.is_none()
        && BoxPainter::new(&current.context, layout)
          .outline()
          .is_some(),
      canvas: None,
    };

    // Blink's `ViewPainter` paints the canvas under the root element's effects and clips, at its
    // offset but not its transform.
    if current.canvas_background.is_some()
      && let Some(page) = roots
        .iter()
        .find(|page| page.fragment_index == visit.context_fragment)
    {
      let root_size = layout_results
        .fragment_layout(NodeId::ROOT, page.fragment_index)?
        .size;
      let size = page.container_size.zip_map(root_size, Option::unwrap_or);
      let mut root = layout_results.stitched_fragment(visit.node_id, visit.fragment_index)?;

      root.layout.location = placed;
      contexts[0].canvases.push(NodePaint {
        transform: Affine::translation(page.paint_offset.x, page.paint_offset.y),
        paint_offset: page.paint_offset,
        paint_bounds: paint_bounds.then(|| {
          SceneBounds::enclosing(
            page.paint_offset.x,
            page.paint_offset.y,
            page.paint_offset.x + size.width,
            page.paint_offset.y + size.height,
          )
        }),
        canvas: Some(PaintedCanvas { size, root }),
        ..node_paint.clone()
      });
    }

    if !current_transform.is_invertible() {
      continue;
    }

    // An inline layer shares its block's node, whose placement and contents stay the block's.
    if layer.is_none() {
      containing_blocks.record_placement(visit.node_id, child_base);
      contents.insert(
        visit.node_id,
        ContainerContents {
          clip: node_properties.contents.clip,
          order: current.order,
          fragment_index: visit.fragment_index,
        },
      );
      hoisted.enter((visit.node_id, visit.fragment_index), visits.len());
    }
    #[cfg(feature = "fragmentation")]
    if let Some(trace) = trace.as_deref_mut()
      && layer.is_none()
      && layout_results
        .hoisted_children(visit.node_id)
        .next()
        .is_some()
    {
      trace
        .containing_blocks
        .push((visit.node_id, visit.fragment_index));
    }

    let block_bounds = node_paint.paint_bounds;
    let table_borders = (layer.is_none()
      && layout_results
        .table_fragment(visit.node_id, visit.fragment_index)
        .is_some_and(|fragment| fragment.borders.is_some()))
    .then(|| node_paint.clone());

    let is_flex_or_grid_item = visit
      .parent_display
      .is_some_and(|display| display.should_blockify_children());

    let style = &current.context.style;
    let creates_stacking_context = visit.is_root
      || match layer {
        Some(_) => style.creates_inline_stacking_context(),
        None => style.creates_stacking_context(is_flex_or_grid_item),
      };

    let mut context_id = visit.context_id;
    let mut context_fragment = visit.context_fragment;
    let mut stacking_id = visit.stacking_id;

    if visit.is_root {
      contexts[0].roots.push(node_paint);
    } else {
      let (bucket, z_index) = PaintBucket::of(
        &current.context.style,
        is_flex_or_grid_item,
        creates_stacking_context,
      );
      let parent = if bucket.lifts() {
        visit.stacking_id
      } else {
        visit.context_id
      };
      // Atomic boxes paint as if stacking contexts, but lift positioned descendants to the real one.
      let atomic = !matches!(bucket, PaintBucket::InFlow)
        || is_flex_or_grid_item
        || current.participates_as_inline_box();

      if creates_stacking_context || atomic {
        let child_context = contexts.len();

        contexts.push(StackingContextNode::with_root(Some(node_paint)));
        contexts[parent].push_item(
          bucket,
          PaintItemKind::Context(child_context),
          z_index,
          source_order,
          atomic,
        );
        context_id = child_context;
        context_fragment = visit.fragment_index;
        if creates_stacking_context {
          stacking_id = child_context;
        }
      } else {
        contexts[parent].push_item(
          bucket,
          PaintItemKind::Node(node_paint),
          z_index,
          source_order,
          false,
        );
      }
      source_order += 1;
    }

    // The boxes inside an inline layer paint in it, under its clip and effect.
    if let Some(layer) = visit.inline_layer {
      let LayerVisit {
        block_clip, inner, ..
      } = *layer;

      for mut inner in in_visit_order(inner) {
        if inner.state.clip == block_clip {
          inner.state.clip = node_properties.contents.clip;
        }
        inner.state.effect = node_properties.contents.effect;
        inner.context_id = context_id;
        inner.stacking_id = stacking_id;
        visits.push(inner);
      }
      continue;
    }

    if current.children.is_none() {
      continue;
    }

    // An inline formatting context paints its text, and its children paint as boxes.
    if let Some(borders) = table_borders {
      collapsed_borders.push(visits.len(), (context_id, borders));
    }

    let layout_children = layout_results.box_children(visit.node_id)?;
    // A box broken across pages visits only the children each of its fragments holds.
    #[cfg(feature = "fragmentation")]
    let mut held = layout_results.linked_children(visit.node_id, visit.fragment_index);
    #[cfg(not(feature = "fragmentation"))]
    let mut held: Option<Vec<usize>> = None;
    // Flex and grid items paint in order-modified document order, where an out-of-flow child
    // counts as `order: 0`.
    let display = current.context.style.base_data.display;
    let order_of = |position: usize| {
      let index = layout_children[position].render_index;

      current
        .children
        .as_deref()
        .and_then(|children| children.get(index))
        .filter(|child| !child.context.style.base_data.position.is_out_of_flow())
        .map_or(0, |child| child.context.style.misc3_data.order.0)
    };
    if (display.is_flex() || display.is_grid())
      && (0..layout_children.len()).any(|position| order_of(position) != 0)
    {
      let positions = held.get_or_insert_with(|| (0..layout_children.len()).collect());
      sort_by_key(positions, |&position| order_of(position));
    }
    let len = held.as_ref().map_or(layout_children.len(), Vec::len);
    let positions = (0..len)
      .rev()
      .map(|i| held.as_ref().map_or(i, |positions| positions[i]));
    let child_container_size = Size {
      width: Some(layout.content_box_width()),
      height: Some(layout.content_box_height()),
    };
    containing_blocks.record_content_box(visit.node_id, child_container_size);

    let layers = inline_layer_visits(
      current,
      items,
      ComputedLayout {
        location: child_base.paint_offset,
        ..layout
      },
      |owner, layer| StackingContextBuildVisit {
        current: owner,
        node_id: visit.node_id,
        fragment_index: visit.fragment_index,
        base: child_base,
        container_size: child_container_size,
        state: node_properties.contents,
        context_id,
        context_fragment,
        stacking_id,
        line_clamp_float_clip,
        parent_display: Some(current.context.style.base_data.display),
        is_root: false,
        inline_layer: Some(Box::new(LayerVisit {
          layer,
          bounds: block_bounds,
          block_clip: node_properties.contents.clip,
          inner: Vec::new(),
        })),
      },
    );
    let mut children = Vec::new();

    for position in positions {
      let child = &layout_children[position];
      let hoisted_cb = child.hoisted_cb;
      // A hoisted box belongs to the fragment of its containing block that positioned it.
      let container_fragment_index = hoisted_cb
        .and_then(|cb| contents.get(&cb))
        .map_or(visit.fragment_index, |container| container.fragment_index);
      let child_order = root.order + usize::from(child.node_id);
      let child_node = current
        .children
        .as_deref()
        .and_then(|children| children.get(child.render_index))
        .and_then(|owner| owner.box_at(child_order))
        .ok_or(Error::InvalidLayoutNode(child.node_id.into()))?;

      #[cfg(feature = "fragmentation")]
      if let Some(trace) = trace.as_deref_mut()
        && child_node.context.style.base_data.position.is_out_of_flow()
      {
        trace.out_of_flow.push((child.node_id, visit.node_id));
      }

      let child_visit = |fragment_index, base, container_size, clip| StackingContextBuildVisit {
        current: child_node,
        node_id: child.node_id,
        fragment_index,
        base,
        container_size,
        state: PropertyState {
          clip,
          effect: node_properties.contents.effect,
        },
        context_id,
        context_fragment,
        stacking_id,
        line_clamp_float_clip,
        parent_display: Some(current.context.style.base_data.display),
        is_root: false,
        inline_layer: None,
      };

      for child_fragment_index in
        layout_results.fragments_in(child.node_id, container_fragment_index)
      {
        if hoisted_cb.is_some() && !hoisted.claim(child.node_id, child_fragment_index) {
          continue;
        }

        let (base, base_container) =
          containing_blocks.base_for(hoisted_cb, child_base, child_container_size);
        let clip = match hoisted_cb.and_then(|cb| contents.get(&cb)) {
          Some(container) => {
            let clip = properties.positioned_clip(node_properties.contents.clip, container.clip);
            properties.release_escaped_effects(node_properties.contents.effect, container, clip);
            clip
          }
          None => node_properties.contents.clip,
        };

        children.push(child_visit(
          child_fragment_index,
          base,
          base_container,
          clip,
        ));
      }
      #[cfg(feature = "fragmentation")]
      if let Some(cb) = hoisted_cb
        && contents.contains_key(&cb)
      {
        for (child_fragment_index, cb_fragment_index) in layout_results
          .fragment_containers(child.node_id)
          .filter(|&(_, index)| index > container_fragment_index)
        {
          hoisted.defer(
            (cb, cb_fragment_index),
            child_visit(child_fragment_index, child_base, child_container_size, None),
          );
        }
      }
    }
    visits.extend(nest_in_layers(layers, children));
  }

  for context in &mut contexts {
    context.buckets.sort();
    context.buckets.shrink_to_fit();
  }
  contexts.shrink_to_fit();

  let mut layers = SceneLayers {
    contexts,
    properties,
  };

  if paint_bounds {
    layers.set_bounds(root);
  }
  Ok(layers)
}

/// A scene's stacking contexts and the property trees their boxes paint under.
pub struct SceneLayers {
  /// The stacking contexts; the first is the synthetic root.
  pub contexts: Vec<StackingContextNode>,
  /// The clips and effects.
  pub properties: PropertyTrees,
}

impl SceneLayers {
  fn set_bounds(&mut self, root: &RenderNode) {
    // `None` means "unknown extent" and poisons the union; dropping it would
    // under-report the context and clip or cull visible paint.
    for context_id in (0..self.contexts.len()).rev() {
      let mut paint_bounds = None;
      let mut unknown = false;
      let context = &self.contexts[context_id];

      for root in context.roots.iter().chain(&context.canvases) {
        match root.paint_bounds {
          Some(bounds) => paint_bounds = merge_bounds(paint_bounds, Some(bounds)),
          None => unknown = true,
        }
      }
      for bucket in self.contexts[context_id].buckets.in_paint_order() {
        for item in bucket {
          let item_bounds = match &item.kind {
            PaintItemKind::Node(node_paint) | PaintItemKind::CollapsedBorders(node_paint) => {
              node_paint.paint_bounds
            }
            PaintItemKind::Context(child_context_id) => {
              self.contexts[*child_context_id].paint_bounds
            }
          };
          match item_bounds {
            Some(bounds) => paint_bounds = merge_bounds(paint_bounds, Some(bounds)),
            None => unknown = true,
          }
        }
      }
      if let Some(root_paint) = self.contexts[context_id].roots.first()
        && let Some(root_node) = root_paint.resolve(root)
      {
        paint_bounds = filter_bounds(paint_bounds, &root_node.context, root_paint.transform);
      }
      self.contexts[context_id].paint_bounds = if unknown { None } else { paint_bounds };
    }

    set_effect_bounds(root, &self.contexts, &mut self.properties);
  }
}

/// A render tree laid out, with the stacking contexts that paint it.
pub struct Scene {
  /// The tree.
  pub root: RenderNode,
  /// Its layout.
  pub results: LayoutResults,
  /// Its stacking contexts; the first is the synthetic root.
  pub contexts: Vec<StackingContextNode>,
  /// The clips and effects its boxes paint under.
  pub properties: PropertyTrees,
  /// The size it paints at: the viewport on a definite axis, the root's border box otherwise.
  pub size: Size<f32>,
}

impl Scene {
  /// Lays `root` out in `viewport` and builds its scene at the origin.
  pub fn lay_out(root: RenderNode, viewport: Viewport, paint_bounds: bool) -> Result<Self> {
    let results = LayoutResults::compute_for_paint(&root, viewport.into());
    let container_size = Size::from(viewport.size);
    let size = container_size.zip_map(results.layout(NodeId::ROOT)?.size, Option::unwrap_or);

    log::debug!(target: "takumi::layout", "laid out a {}x{}px canvas", size.width, size.height);

    let layers = SceneRequest {
      root: &root,
      layout_results: &results,
      container_size,
      paint_bounds,
    }
    .build()?;

    Ok(Self::new(root, results, layers, size))
  }

  /// The scene of `root` laid out as `results` and stacked as `layers`.
  pub(crate) fn new(
    root: RenderNode,
    results: LayoutResults,
    layers: SceneLayers,
    size: Size<f32>,
  ) -> Self {
    let SceneLayers {
      contexts,
      properties,
    } = layers;

    Self {
      root,
      results,
      contexts,
      properties,
      size,
    }
  }
}

impl Scene {
  /// The scene as the painters read it.
  pub fn view(&self) -> SceneView<'_> {
    SceneView {
      root: &self.root,
      results: self.results.view(),
      contexts: &self.contexts,
      properties: &self.properties,
    }
  }
}

/// A scene as the painters read it: the scene of a whole tree, or a window of a paged layout.
#[derive(Clone, Copy)]
pub struct SceneView<'a> {
  /// The tree.
  pub root: &'a RenderNode,
  /// The layout.
  pub results: LayoutView<'a>,
  /// The stacking contexts; the first is the synthetic root.
  pub contexts: &'a [StackingContextNode],
  /// The clips and effects the boxes paint under.
  pub properties: &'a PropertyTrees,
}

impl SceneView<'_> {
  /// The characters of the scene's text that no font it can use draws, each once, in paint order.
  pub fn uncovered_characters(self) -> Vec<char> {
    let mut characters = Vec::new();
    let mut seen = FxHashSet::default();

    self.for_each_paint(|paint| {
      let Some(items) = self
        .results
        .fragment_items(paint.node_id, paint.fragment_index)
      else {
        return;
      };

      for character in items.uncovered_characters() {
        if seen.insert(character) {
          characters.push(character);
        }
      }
    });

    characters
  }

  /// Visits every node paint of the scene, in paint order.
  pub fn for_each_paint(self, mut visit: impl FnMut(&NodePaint)) {
    fn walk(view: SceneView<'_>, id: usize, visit: &mut impl FnMut(&NodePaint)) {
      let Some(context) = view.contexts.get(id) else {
        return;
      };

      for paint in context.roots() {
        visit(paint);
      }
      for bucket in context.in_paint_order() {
        for item in bucket {
          match &item.kind {
            PaintItemKind::Node(paint) => visit(paint),
            PaintItemKind::Context(child) => walk(view, *child, visit),
            PaintItemKind::CollapsedBorders(_) => {}
          }
        }
      }
    }

    walk(self, 0, &mut visit);
  }
}

/// What to release once the visits left fall back to the count recorded with it.
struct AfterVisits<T>(Vec<(usize, T)>);

impl<T> AfterVisits<T> {
  fn push(&mut self, visits_left: usize, item: T) {
    self.0.push((visits_left, item));
  }

  fn pop_done(&mut self, visits_len: usize) -> Option<T> {
    if self.0.last()?.0 < visits_len {
      return None;
    }
    self.0.pop().map(|(_, item)| item)
  }
}

impl<T> Default for AfterVisits<T> {
  fn default() -> Self {
    Self(Vec::new())
  }
}

/// The fragments of hoisted boxes a scene visits once each, as Blink's `FragmentedOofInCb` places
/// them.
#[cfg(feature = "fragmentation")]
#[derive(Default)]
struct HoistedFragments<'a> {
  /// By containing block fragment, the visits its hoisted fragments take there.
  deferred: FxHashMap<(NodeId, usize), Vec<StackingContextBuildVisit<'a>>>,
  claimed: FxHashSet<(NodeId, usize)>,
  /// The containing block fragments with deferred visits being visited.
  entered: AfterVisits<(NodeId, usize)>,
}

#[cfg(feature = "fragmentation")]
impl<'a> HoistedFragments<'a> {
  /// Whether the fragment `fragment_index` of `node` is still to visit, which it then no longer is.
  fn claim(&mut self, node: NodeId, fragment_index: usize) -> bool {
    self.claimed.insert((node, fragment_index))
  }

  fn defer(&mut self, container: (NodeId, usize), visit: StackingContextBuildVisit<'a>) {
    self.deferred.entry(container).or_default().push(visit);
  }

  fn enter(&mut self, container: (NodeId, usize), visits_left: usize) {
    if self.deferred.contains_key(&container) {
      self.entered.push(visits_left, container);
    }
  }

  /// The containing block whose boxes are done with `visits_len` visits left, and the visits
  /// deferred to its fragment that no parent claimed.
  fn finished(
    &mut self,
    visits_len: usize,
  ) -> Option<(NodeId, Vec<StackingContextBuildVisit<'a>>)> {
    let container = self.entered.pop_done(visits_len)?;
    let mut deferred = self.deferred.remove(&container).unwrap_or_default();

    deferred.retain(|visit| self.claimed.insert((visit.node_id, visit.fragment_index)));
    Some((container.0, deferred))
  }
}

#[cfg(not(feature = "fragmentation"))]
#[derive(Default)]
struct HoistedFragments {}

#[cfg(not(feature = "fragmentation"))]
impl HoistedFragments {
  fn claim(&mut self, _node: NodeId, _fragment_index: usize) -> bool {
    true
  }

  fn enter(&mut self, _container: (NodeId, usize), _visits_left: usize) {}

  fn finished<'a>(
    &mut self,
    _visits_len: usize,
  ) -> Option<(NodeId, Vec<StackingContextBuildVisit<'a>>)> {
    None
  }
}

/// A fragmented box's children by the fragment of it that holds them, as positions among its box
/// children, and its hoisted children, which belong to the fragment of their containing block.
#[cfg(all(test, feature = "fragmentation"))]
pub(crate) struct FragmentChildren {
  held: Vec<Vec<usize>>,
  hoisted: Vec<usize>,
}

#[cfg(all(test, feature = "fragmentation"))]
impl FragmentChildren {
  pub(crate) fn of(results: LayoutView<'_>, children: &[OrderedChild]) -> Self {
    let mut held: Vec<Vec<usize>> = Vec::new();
    let mut hoisted = Vec::new();

    for (position, child) in children.iter().enumerate() {
      if child.hoisted_cb.is_some() {
        hoisted.push(position);
        continue;
      }
      for (_, container) in results.fragment_containers(child.node_id) {
        if held.len() <= container {
          held.resize_with(container + 1, Vec::new);
        }
        if held[container].last() != Some(&position) {
          held[container].push(position);
        }
      }
    }
    Self { held, hoisted }
  }

  /// The positions the box's fragment `fragment_index` visits, in child order.
  pub(crate) fn in_fragment(&self, fragment_index: usize) -> Vec<usize> {
    let mut positions: Vec<usize> = self
      .held
      .get(fragment_index)
      .into_iter()
      .flatten()
      .chain(&self.hoisted)
      .copied()
      .collect();

    positions.sort_unstable();
    positions
  }
}

/// The scene of every page stacked, which the windows of [`SceneRef`] are checked against.
#[cfg(feature = "fragmentation")]
pub struct PagedScene {
  scene: Scene,
  page_count: usize,
}

#[cfg(feature = "fragmentation")]
impl PagedScene {
  /// Lays `root` out on at most `max_pages` pages sized as `sizer` says and builds the scene of
  /// them all.
  pub fn lay_out(
    root: RenderNode,
    sizer: PageSizer,
    max_pages: usize,
    paint_bounds: bool,
  ) -> Result<Self> {
    let (results, sizes) = LayoutResults::compute_pages(&root, sizer, max_pages)?;
    let page_count = sizes.len();
    // A page the root starts after holds none of it.
    let roots = page_roots(results.view(), &sizes, &(0..page_count).collect::<Vec<_>>());
    let layers = build_layers(&root, results.view(), paint_bounds, &roots, None)?;
    let scene = Scene::new(root, results, layers, sizes.size(0));

    Ok(Self { scene, page_count })
  }

  /// The number of pages.
  pub fn page_count(&self) -> usize {
    self.page_count
  }

  /// The scene of every page stacked.
  pub fn into_scene(self) -> Scene {
    self.scene
  }
}

/// The scene of some of a paged layout's root fragments, built from the layout so far. It borrows
/// the tree and the layout instead of owning them, so painting one page does not keep the rest.
#[cfg(feature = "fragmentation")]
pub struct SceneRef<'a> {
  /// The tree.
  pub root: &'a RenderNode,
  /// The layout.
  pub results: LayoutView<'a>,
  /// Its stacking contexts; the first is the synthetic root.
  pub contexts: Vec<StackingContextNode>,
  /// The clips and effects its boxes paint under.
  pub properties: PropertyTrees,
}

#[cfg(feature = "fragmentation")]
impl<'a> SceneRef<'a> {
  /// The scene of the root's fragments on `pages`, which stack as in [`PagedScene`], provided
  /// `pages` holds every page [`PageWindows`] names for it.
  pub fn window(
    root: &'a RenderNode,
    layout: LayoutView<'a>,
    sizes: &PageSizes,
    pages: &[usize],
    paint_bounds: bool,
  ) -> Result<Self> {
    let layers = build_layers(
      root,
      layout,
      paint_bounds,
      &page_roots(layout, sizes, pages),
      None,
    )?;

    Ok(Self::of_layers(root, layout, layers))
  }

  /// The scene `layers` stacks.
  pub(crate) fn of_layers(
    root: &'a RenderNode,
    layout: LayoutView<'a>,
    layers: SceneLayers,
  ) -> Self {
    let SceneLayers {
      contexts,
      properties,
    } = layers;

    Self {
      root,
      results: layout,
      contexts,
      properties,
    }
  }

  /// The scene as the painters read it.
  pub fn view(&self) -> SceneView<'_> {
    SceneView {
      root: self.root,
      results: self.results,
      contexts: &self.contexts,
      properties: &self.properties,
    }
  }
}

/// Blink's `BlockEndScrollableOverflow` of page `page`'s root fragment, which the paginated root
/// adds pages for: how far down its boxes' border boxes reach once transformed, leaving out the
/// boxes inside one that clips its overflow, and their line boxes with them. `None` when the page
/// holds no root fragment.
#[cfg(feature = "fragmentation")]
pub(crate) fn scrollable_block_end(
  root: &RenderNode,
  layout: LayoutView<'_>,
  sizes: &PageSizes,
  page: usize,
) -> Result<Option<f32>> {
  let roots = page_roots(layout, sizes, &[page]);

  if roots.is_empty() {
    return Ok(None);
  }

  let layers = build_layers(root, layout, false, &roots, None)?;
  let mut seen = FxHashSet::default();
  let mut end = None::<f32>;

  for chunk in PaintChunk::in_paint_order(&layers.contexts) {
    let node = chunk.node;

    if !seen.insert((node.node_id, node.fragment_index)) {
      continue;
    }

    let mut clip = node.properties.border_box.clip;
    let mut clipped = false;

    while let Some(id) = clip {
      let clip_node = layers.properties.clip(id);

      clipped |= clip_node.clips_block_end();
      clip = clip_node.parent;
    }
    if clipped {
      continue;
    }

    let fragment = layout.fragment_layout(node.node_id, node.fragment_index)?;
    let content = fragment.content_box_offset();
    let lines = layout
      .fragment_items(node.node_id, node.fragment_index)
      .and_then(|items| {
        let (first, last) = (items.line_boxes().first()?.0, items.line_boxes().last()?.1);

        Some((
          Point::new(content.x, content.y + first),
          Size {
            width: fragment.content_box_width(),
            height: last - first,
          },
        ))
      });
    let reaches = [(Point::ZERO, fragment.size)]
      .into_iter()
      .chain(lines)
      .filter_map(|(origin, size)| transformed_rect_extents(origin, size, node.transform))
      .map(|(_, _, _, bottom)| bottom);

    for bottom in reaches {
      end = Some(end.map_or(bottom, |end| end.max(bottom)));
    }
  }

  Ok(end)
}

#[cfg(feature = "fragmentation")]
fn page_roots(layout: LayoutView<'_>, sizes: &PageSizes, pages: &[usize]) -> Vec<RootFragment> {
  pages
    .iter()
    .filter_map(|&page| {
      layout
        .fragment_in(NodeId::ROOT, page)
        .map(|fragment_index| RootFragment {
          fragment_index,
          paint_offset: sizes.origin(page),
          container_size: sizes.size(page).map(Some),
        })
    })
    .collect()
}

#[cfg(feature = "fragmentation")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageReach {
  Empty,
  /// It paints between two heights.
  Span {
    top: i32,
    bottom: i32,
  },
  /// A chunk's bounds are unknown, so it may paint on any page.
  Unbounded,
}

#[cfg(feature = "fragmentation")]
impl PageReach {
  /// A point on a page boundary must reach both pages until the page window assigns it.
  fn marker(y: f32) -> Self {
    Self::Span {
      top: (y.floor() as i32).saturating_sub(1),
      bottom: (y.ceil() as i32).saturating_add(1),
    }
  }

  fn union(self, other: Self) -> Self {
    match (self, other) {
      (Self::Empty, reach) | (reach, Self::Empty) => reach,
      (Self::Unbounded, _) | (_, Self::Unbounded) => Self::Unbounded,
      (
        Self::Span { top, bottom },
        Self::Span {
          top: other_top,
          bottom: other_bottom,
        },
      ) => Self::Span {
        top: top.min(other_top),
        bottom: bottom.max(other_bottom),
      },
    }
  }

  fn intersects(self, top: f32, bottom: f32) -> bool {
    match self {
      Self::Empty => false,
      Self::Span {
        top: reach_top,
        bottom: reach_bottom,
      } => (reach_top as f32) < bottom && (reach_bottom as f32) > top,
      Self::Unbounded => true,
    }
  }
}

#[cfg(feature = "fragmentation")]
impl SceneLayers {
  /// How far down the scene paints. A chunk under a filter paints as far as the filter spreads it,
  /// which the bounds of the effects around it hold.
  fn reach(&self, markers: Option<(&RenderNode, LayoutView<'_>)>) -> PageReach {
    let mut reach = PageReach::Empty;

    for chunk in PaintChunk::in_paint_order(&self.contexts) {
      let mut effect = chunk.state().effect;
      let mut bounds = vec![chunk.node.paint_bounds];
      if let Some((root, layout)) = markers
        && chunk.part == ChunkPart::Content
      {
        let scene = SceneView {
          root,
          results: layout,
          contexts: &self.contexts,
          properties: &self.properties,
        };

        chunk.node.for_each_named_rect(scene, |_, origin, size, _| {
          if !size.has_area() {
            let (_, y) = chunk.node.transform.transform_point(origin.x, origin.y);
            reach = reach.union(PageReach::marker(y));
          }
        });
      }

      while let Some(id) = effect {
        let node = self.properties.effect(id);

        bounds.push(node.bounds);
        effect = node.parent;
      }
      for bounds in bounds {
        match bounds {
          None => return PageReach::Unbounded,
          Some(bounds) if bounds.is_empty() => {}
          Some(bounds) => {
            reach = reach.union(PageReach::Span {
              top: bounds.top,
              bottom: bounds.bottom,
            });
          }
        }
      }
    }
    reach
  }
}

/// Which root fragments paint on each page of a paged layout, kept up to date by [`Self::refresh`].
#[cfg(feature = "fragmentation")]
#[derive(Default)]
pub struct PageWindows {
  /// Whether a page also reaches the pages its named boxes without area land on.
  markers: bool,
  /// How far each page's root fragment paints.
  reaches: Vec<PageReach>,
  /// The pages each page's scene needs to paint the boxes they defer to its containing blocks.
  needs: Vec<Vec<usize>>,
  /// By out-of-flow box, the parents whose fragments pages visited, with those pages.
  parents: FxHashMap<NodeId, Vec<(NodeId, usize)>>,
  /// How many of the first pages were added once their fragments could no longer change.
  stable: usize,
  /// The layers that measured the last two pages, which the scene painting one of them is built
  /// from instead of stacking the same boxes again.
  measured: Vec<(usize, SceneLayers)>,
}

#[cfg(feature = "fragmentation")]
impl PageWindows {
  /// Whether to keep a page for the named boxes without area that a transform moves to another,
  /// which only a caller that reports where they are needs.
  pub fn with_markers(mut self, markers: bool) -> Self {
    self.markers = markers;
    self
  }

  /// Brings the pages up to the `sizes` laid out in `layout`, measuring again those added before
  /// their fragments were final.
  pub fn refresh(
    &mut self,
    root: &RenderNode,
    layout: LayoutView<'_>,
    sizes: &PageSizes,
    final_pages: usize,
  ) -> Result<()> {
    let laid = sizes.len();
    let stable = self.stable.min(self.reaches.len());

    self.reaches.truncate(stable);
    self.needs.truncate(stable);
    self.measured.retain(|(page, _)| *page < stable);
    self.parents.retain(|_, parents| {
      parents.retain(|&(_, page)| page < stable);
      !parents.is_empty()
    });
    while self.reaches.len() < laid {
      self.add_page(root, layout, sizes)?;
    }
    self.stable = final_pages.min(laid);
    Ok(())
  }

  /// How many pages are added.
  pub fn page_count(&self) -> usize {
    self.reaches.len()
  }

  /// Measures how far the next page's root fragment paints.
  fn add_page(
    &mut self,
    root: &RenderNode,
    layout: LayoutView<'_>,
    sizes: &PageSizes,
  ) -> Result<()> {
    let page = self.reaches.len();
    let mut trace = BuildTrace::default();
    let layers = build_layers(
      root,
      layout,
      true,
      &page_roots(layout, sizes, &[page]),
      Some(&mut trace),
    )?;
    let markers = self.markers.then_some((root, layout));
    let mut reach = layers.reach(markers);
    // Every fragment of a parent visits the boxes it hoists, so this page reaches those of the
    // parents it visits itself.
    let reached: FxHashSet<NodeId> = trace.out_of_flow.iter().map(|&(child, _)| child).collect();
    // A box an earlier page's parent of it hoisted to a fragment of its containing block this page
    // visited paints with this page, wherever the parent is.
    let mut needs: Vec<usize> = trace
      .containing_blocks
      .iter()
      .flat_map(|&(container, fragment_index)| {
        let reached = &reached;

        layout
          .hoisted_children(container)
          .filter(move |&child| {
            !reached.contains(&child) && layout.fragments_in(child, fragment_index).next().is_some()
          })
          .filter_map(|child| self.parents.get(&child))
          .flatten()
          .filter(move |&&(parent, _)| parent != container)
          .map(|&(_, source)| source)
      })
      .collect();

    for (child, parent) in trace.out_of_flow {
      self.parents.entry(child).or_default().push((parent, page));
    }
    needs.sort_unstable();
    needs.dedup();
    self.needs.push(needs);

    if !self.needs[page].is_empty() {
      let pages = self.pages_of(page);

      reach = reach.union(
        build_layers(root, layout, true, &page_roots(layout, sizes, &pages), None)?.reach(markers),
      );
    } else {
      let measured = &mut self.measured;

      if measured.len() == 2 {
        measured.remove(0);
      }
      measured.push((page, layers));
    }
    self.reaches.push(reach);
    Ok(())
  }

  /// Hands over the layers that measured the only page of `pages`, when they are still held.
  pub(crate) fn take_measured(&mut self, pages: &[usize]) -> Option<SceneLayers> {
    let &[page] = pages else {
      return None;
    };
    let measured = &mut self.measured;
    let at = measured.iter().position(|&(held, _)| held == page)?;

    Some(measured.remove(at).1)
  }

  /// The pages, in order, whose root fragments a scene needs to paint page `page` as the scene of
  /// every page would. A page not laid out yet has none.
  pub fn pages_reaching(&self, sizes: &PageSizes, page: usize) -> Vec<usize> {
    if page >= sizes.len() {
      return Vec::new();
    }

    let top = sizes.top(page);
    let bottom = top + sizes.size(page).height;
    let reaching = self
      .reaches
      .iter()
      .enumerate()
      .filter(|(_, reach)| reach.intersects(top, bottom))
      .map(|(page, _)| page);

    self.with_needs(reaching)
  }

  /// How many of the first `drawn` pages no later scene paints from.
  pub fn releasable_pages(
    &mut self,
    sizes: &PageSizes,
    released: usize,
    drawn: usize,
    is_complete: impl Fn(NodeId) -> bool,
  ) -> usize {
    self.parents.retain(|&child, _| !is_complete(child));

    let below = sizes.top(drawn.min(sizes.len()));
    // [`Self::refresh`] measures the pages from `stable` on again.
    let drawn = drawn.min(self.stable).min(self.reaches.len());
    // A laid-out page can still need an earlier parent after the hoisted box ended.
    let reaches = self.reaches.get(released..).unwrap_or_default();
    let reaching = reaches
      .iter()
      .enumerate()
      .filter(|(_, reach)| reach.intersects(below, f32::INFINITY))
      .map(|(page, _)| released + page);
    let parents = self.parents.values().flatten().map(|&(_, page)| page);

    self
      .with_needs(reaching.chain(parents))
      .first()
      .map_or(drawn, |&first| first.min(drawn))
  }

  /// The pages whose root fragments a scene needs to paint the root fragment of `page`.
  pub fn pages_of(&self, page: usize) -> Vec<usize> {
    self.with_needs([page])
  }

  /// `pages` and every page their scenes need, in order.
  fn with_needs(&self, pages: impl IntoIterator<Item = usize>) -> Vec<usize> {
    let mut visited = vec![false; self.needs.len()];
    let mut included = Vec::new();
    let mut stack: Vec<usize> = pages.into_iter().collect();

    while let Some(page) = stack.pop() {
      if !visited[page] {
        visited[page] = true;
        included.push(page);
        stack.extend(&self.needs[page]);
      }
    }

    included.sort_unstable();
    included
  }
}

/// Bounds each effect of `properties` by what paints under it, nested effects grown by their
/// owners' filters first.
fn set_effect_bounds(
  root: &RenderNode,
  contexts: &[StackingContextNode],
  properties: &mut PropertyTrees,
) {
  let chunks = PaintChunk::in_paint_order(contexts);
  let owners = PaintChunk::effect_owners(&chunks, properties);
  let mut bounds = vec![(None, false); properties.effect_count()];

  for chunk in &chunks {
    if let Some(id) = chunk.state().effect {
      let (union, unknown) = &mut bounds[id.index()];

      match chunk.node.paint_bounds {
        Some(node_bounds) => *union = merge_bounds(*union, Some(node_bounds)),
        None => *unknown = true,
      }
    }
  }

  let ids: Vec<_> = properties.effect_ids().collect();

  for &id in ids.iter().rev() {
    let (union, unknown) = bounds[id.index()];
    let grown = if properties.effect(id).kind == EffectKind::Filter {
      match owners[id.index()].and_then(|owner| Some((owner, owner.resolve(root)?))) {
        Some((owner, node)) => filter_bounds(union, &node.context, owner.transform),
        None => union,
      }
    } else {
      union
    };

    if let Some(parent) = properties.effect(id).parent {
      let (parent_union, parent_unknown) = &mut bounds[parent.index()];

      *parent_union = merge_bounds(*parent_union, grown);
      *parent_unknown |= unknown;
    }

    properties.set_effect_bounds(
      id,
      (!unknown).then_some(grown).flatten(),
      (!unknown).then_some(union).flatten(),
    );
  }
}

/// How far a shadow's ink reaches past the shape that casts it.
fn shadow_reach(shadow: &SizedShadow) -> f32 {
  shadow.offset_x.abs().max(shadow.offset_y.abs())
    + shadow.spread_radius.max(0.0)
    + BlurType::Shadow.extent(shadow.blur_radius)
}

/// `bounds` grown by what the node's filters write and read past them under `transform`, each
/// axis outset in the layer the filters run in and mapped back through the transform left over.
fn filter_bounds(
  bounds: Option<SceneBounds>,
  context: &ResolvedStyle,
  transform: Affine,
) -> Option<SceneBounds> {
  let filters = &context.style.misc1_data.filter;

  bounds.map(|bounds| expand_filter_bounds(filters, bounds, &context.sizing, transform))
}

/// How far box shadows and the outline reach past the border box, in local px.
pub(crate) fn box_ink_reach(
  context: &ResolvedStyle,
  sizing: &SizingContext,
  size: Size<f32>,
) -> f32 {
  let shadows = context.style.misc1_data.box_shadow.iter().flatten();
  let shadow_reach = shadows
    .filter(|shadow| !shadow.inset)
    .map(|shadow| {
      shadow_reach(&SizedShadow::from_box_shadow(
        shadow,
        sizing,
        context.current_color,
        size,
      ))
    })
    .fold(0.0_f32, f32::max);
  let outline_reach = OutlineGeometry::dimensions(&context.style, sizing, size)
    .map_or(0.0, |(width, offset)| (width + offset).max(0.0));

  shadow_reach.max(outline_reach)
}

/// How far text shadows and the text stroke reach past glyph ink, in local px.
pub(crate) fn text_ink_reach(font_style: &SizedFontStyle) -> f32 {
  text_shadow_reach(&font_style.text_shadow, font_style.stroke_width)
}

pub(crate) fn text_shadow_reach(shadows: &[SizedShadow], stroke: f32) -> f32 {
  shadows
    .iter()
    .map(shadow_reach)
    .fold(stroke.max(0.0), f32::max)
}

/// Grows `bounds` by `reach` local px on every side, taking the transform's per-axis envelope.
fn outset_bounds(
  bounds: Option<SceneBounds>,
  reach: f32,
  transform: Affine,
) -> Option<SceneBounds> {
  let mut bounds = bounds?;
  if reach <= 0.0 {
    return Some(bounds);
  }

  let pad_x = (reach * (transform.a.abs() + transform.c.abs())).ceil() as i32;
  let pad_y = (reach * (transform.b.abs() + transform.d.abs())).ceil() as i32;
  bounds.left = bounds.left.saturating_sub(pad_x);
  bounds.top = bounds.top.saturating_sub(pad_y);
  bounds.right = bounds.right.saturating_add(pad_x);
  bounds.bottom = bounds.bottom.saturating_add(pad_y);
  Some(bounds)
}

/// The visits of the `display: inline` elements painting as layers of their own on the lines of
/// the block's fragment, in tree order.
fn inline_layer_visits<'a>(
  block: &'a RenderNode,
  items: Option<&FragmentItems>,
  layout: ComputedLayout,
  visit: impl Fn(&'a RenderNode, InlineLayer) -> StackingContextBuildVisit<'a>,
) -> Vec<StackingContextBuildVisit<'a>> {
  let Some(items) = items.filter(|items| !items.inline_layers().is_empty()) else {
    return Vec::new();
  };

  items
    .inline_layers()
    .iter()
    .filter_map(|rect| {
      let owner = block.box_at(rect.span)?;
      #[cfg(feature = "paint-tree")]
      let span_depth = block.box_path(owner.order).skip(1).count();
      let layer = InlineLayer {
        span: rect.span,
        block_order: block.order,
        #[cfg(feature = "paint-tree")]
        span_depth,
        layout: ComputedLayout::new(
          rect.origin,
          rect.size,
          owner.border_px(),
          owner.padding_px(items.content_box.width()),
        ),
        block: layout,
      };

      Some(visit(owner, layer))
    })
    .collect()
}

/// `children`, a block's child visits in the order its visit pushes them, with each box inside one
/// of `layers` moved into the innermost such layer's visit, and the layers among them.
fn nest_in_layers<'a>(
  layers: Vec<StackingContextBuildVisit<'a>>,
  children: Vec<StackingContextBuildVisit<'a>>,
) -> Vec<StackingContextBuildVisit<'a>> {
  if layers.is_empty() {
    return children;
  }

  let mut layers: Vec<Option<StackingContextBuildVisit<'a>>> =
    layers.into_iter().map(Some).collect();
  let innermost = |layers: &[Option<StackingContextBuildVisit<'a>>], order: usize| {
    layers
      .iter()
      .enumerate()
      .filter_map(|(index, layer)| {
        let layer = layer.as_ref()?;

        (layer.current.order < order && layer.current.subtree().contains(&order))
          .then_some((index, layer.current.order))
      })
      .max_by_key(|&(_, length)| length)
      .map(|(index, _)| index)
  };
  let nest = |layers: &mut [Option<StackingContextBuildVisit<'a>>],
              visit: StackingContextBuildVisit<'a>| {
    match innermost(layers, visit.current.order)
      .and_then(|index| layers[index].as_mut()?.inline_layer.as_mut())
    {
      Some(layer) => {
        layer.inner.push(visit);
        None
      }
      None => Some(visit),
    }
  };
  let mut outside: Vec<StackingContextBuildVisit<'a>> = children
    .into_iter()
    .filter_map(|child| nest(&mut layers, child))
    .collect();
  let mut by_depth: Vec<usize> = (0..layers.len()).collect();

  sort_by_key(&mut by_depth, |&index| {
    layers[index]
      .as_ref()
      .map_or(0, |layer| layer.current.order)
  });
  for index in by_depth.into_iter().rev() {
    if let Some(layer) = layers[index].take() {
      outside.extend(nest(&mut layers, layer));
    }
  }

  in_visit_order(outside)
}

/// `visits` in the order a visit pushes its children: the last in tree order first, so the first
/// pops first.
fn in_visit_order<'a>(
  mut visits: Vec<StackingContextBuildVisit<'a>>,
) -> Vec<StackingContextBuildVisit<'a>> {
  sort_by(&mut visits, |a, b| b.current.order.cmp(&a.current.order));
  visits
}

/// Blink's `BoxFragmentPainter::VisualRect`: the box's ink overflow at `paint_offset`, enclosed in
/// whole pixels of the space the box paints in, mapped to the canvas. `transform` maps the box's
/// origin, so the box paints in `transform` moved back by `paint_offset`.
/// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/box_fragment_painter.cc>
fn box_visual_rect(
  size: Size<f32>,
  reach: f32,
  paint_offset: Point<f32>,
  transform: Affine,
) -> Option<SceneBounds> {
  let reach = reach.max(0.0);
  let left = (paint_offset.x - reach).floor();
  let top = (paint_offset.y - reach).floor();
  let right = (paint_offset.x + size.width + reach).ceil();
  let bottom = (paint_offset.y + size.height + reach).ceil();
  let (min_x, min_y, max_x, max_y) = transformed_rect_extents(
    Point { x: left, y: top },
    Size {
      width: right - left,
      height: bottom - top,
    },
    transform * Affine::translation(-paint_offset.x, -paint_offset.y),
  )?;

  Some(SceneBounds::enclosing(min_x, min_y, max_x, max_y))
}

fn compute_node_paint_bounds(
  node: &RenderNode,
  items: Option<&FragmentItems>,
  layout: ComputedLayout,
  transform: Affine,
  paint_offset: Point<f32>,
) -> Option<SceneBounds> {
  let mut bounds = box_visual_rect(
    layout.size,
    box_ink_reach(&node.context, &node.context.sizing, layout.size),
    paint_offset,
    transform,
  );
  if !has_inline_paint_content(node) {
    return bounds;
  }

  let font_style = SizedFontStyle::from_style(&node.context.style, &node.context);
  if font_style.sizing.font_size == 0.0 {
    return bounds;
  }

  let content_offset = layout.content_box_offset();
  let inline_transform = Affine::translation(content_offset.x, content_offset.y) * transform;

  let Some(items) = items else {
    return bounds;
  };
  let placed = |ink: Option<InkBox>, transform| {
    let (origin, size) = ink?.rect();

    bounds_for_placed_rect(origin, size, transform)
  };

  bounds = merge_bounds(bounds, placed(items.ink.content, inline_transform));
  bounds = merge_bounds(bounds, placed(items.ink.decorations, transform));

  outset_bounds(
    bounds,
    items.span_ink_reach.max(text_ink_reach(&font_style)),
    inline_transform,
  )
}

pub(crate) fn has_inline_paint_content(node: &RenderNode) -> bool {
  matches!(OwnContent::of(node), OwnContent::Inline(..))
}

/// The outlines of this block or the inline layer it contains.
fn inline_outlines(
  node: &RenderNode,
  items: Option<&FragmentItems>,
  span: Option<usize>,
) -> Option<Vec<(usize, OutlineOrder)>> {
  let items = items?;
  items.outline_rects_in(span).first()?;

  let block_in_inlines = items.block_in_inline_outlines();

  // A layer paints only the block-in-inlines inside its own span.
  Some(
    block_in_inlines
      .iter()
      .copied()
      .filter(|(id, _)| node.subtree().contains(id))
      .collect(),
  )
}

/// [`SceneBounds::of_rect`] for a rect at `origin` in `transform`'s space.
fn bounds_for_placed_rect(
  origin: Point<f32>,
  size: Size<f32>,
  transform: Affine,
) -> Option<SceneBounds> {
  SceneBounds::of_rect(size, Affine::translation(origin.x, origin.y) * transform)
}

fn merge_bounds(left: Option<SceneBounds>, right: Option<SceneBounds>) -> Option<SceneBounds> {
  match (left, right) {
    // Empty bounds paint nothing, so they never expand the union.
    (Some(left), Some(right)) if left.is_empty() => Some(right),
    (Some(left), Some(right)) if right.is_empty() => Some(left),
    (Some(left), Some(right)) => Some(left.union(right)),
    (Some(bounds), None) | (None, Some(bounds)) => Some(bounds),
    (None, None) => None,
  }
}

#[cfg(test)]
mod tests {
  #[cfg(feature = "fragmentation")]
  use super::{PageReach, PageSizes, PageWindows};
  use super::{Scene, SceneBounds, merge_bounds};
  use crate::{
    geometry::{AvailableSpace, NodeId, Point, Size},
    layout::{inline::testing::render_tree, node::Node, tree::LayoutResults},
    painter::OwnContent,
    style::Affine,
    viewport::Viewport,
  };

  #[cfg(feature = "fragmentation")]
  #[test]
  fn an_undrawn_page_keeps_the_pages_its_scene_needs() {
    let sizes = PageSizes::uniform(
      Size {
        width: 100.0,
        height: 100.0,
      },
      3,
    );
    let mut windows = PageWindows {
      reaches: vec![
        PageReach::Empty,
        PageReach::Empty,
        PageReach::Span {
          top: 200,
          bottom: 300,
        },
      ],
      needs: vec![vec![], vec![0], vec![1]],
      stable: 3,
      ..Default::default()
    };

    assert_eq!(windows.releasable_pages(&sizes, 0, 2, |_| true), 0);
    assert_eq!(windows.releasable_pages(&sizes, 0, 3, |_| true), 3);
  }

  #[test]
  fn a_second_layout_leaves_the_first_layouts_lines_intact() {
    let root = render_tree(
      [Node::text("one two three four five six")],
      ".container { font-size: 16px }",
    );
    let lay_out = |width| {
      LayoutResults::compute_document(
        &root,
        Size {
          width: AvailableSpace::Definite(width),
          height: AvailableSpace::MaxContent,
        },
      )
    };
    let narrow = lay_out(55.0);
    let wide = lay_out(500.0);
    let lines = |layout: &LayoutResults| {
      layout
        .view()
        .fragment_items(NodeId::ROOT, 0)
        .unwrap()
        .line_boxes()
        .len()
    };
    assert_eq!(lines(&wide), 1);
    assert!(lines(&narrow) > lines(&wide));
  }

  #[cfg(feature = "fragmentation")]
  #[test]
  fn a_marker_keeps_its_source_page_until_the_destination_is_drawn() {
    let sizes = PageSizes::uniform(Size::new(320.0, 192.0), 3);
    let mut windows = PageWindows {
      reaches: vec![PageReach::marker(192.0), PageReach::Empty, PageReach::Empty],
      needs: vec![Vec::new(); 3],
      stable: 3,
      ..PageWindows::default()
    };

    assert_eq!(windows.pages_reaching(&sizes, 0), [0]);
    assert_eq!(windows.pages_reaching(&sizes, 1), [0]);
    assert_eq!(windows.releasable_pages(&sizes, 0, 1, |_| true), 0);
    assert_eq!(windows.releasable_pages(&sizes, 0, 2, |_| true), 2);
  }

  #[test]
  fn a_marker_paints_at_its_host_offset() {
    let root = render_tree(
      [Node::container([Node::text("item")]).with_class_name("item")],
      ".container { padding: 10.5px; list-style-type: decimal } .item { display: list-item; list-style-position: inside }",
    );
    let scene = Scene::lay_out(root, Viewport::new((200, 200)), false).expect("scene lays out");
    let item = &scene.root.children.as_deref().expect("children")[0];
    item.marker().expect("marker");
    let mut marker_offset = None;
    scene.view().for_each_paint(|paint| {
      if paint.subtree.start == item.order {
        let layout = paint.layout(scene.results.view()).expect("host layout");
        let content = OwnContent::of_paint(scene.view(), item, paint);
        let style = content.font_style(&item.context);
        let inline = content
          .lay_out_inline(&style, layout)
          .expect("inline content")
          .expect("resolved runs");
        marker_offset = inline
          .lines(|_| true)
          .runs()
          .first()
          .map(|run| run.paint_offset);
      }
    });
    assert_eq!(marker_offset, Some(Point { x: 10.5, y: 10.5 }));
  }

  #[test]
  fn containment_moves_no_layer_of_a_span() {
    let root = render_tree(
      [Node::container([Node::text("note")]).with_class_name("note")],
      ".container { padding: 10.5px } .note { display: inline; position: relative; contain: paint }",
    );
    let scene = Scene::lay_out(root, Viewport::new((200, 200)), false).expect("scene lays out");
    let mut left = None;
    scene.view().for_each_paint(|paint| {
      if paint.inline_layer.is_some() {
        left = Some(paint.paint_offset.x);
      }
    });
    assert_eq!(left, Some(10.5));
  }

  #[test]
  fn zero_sized_rect_produces_empty_bounds() {
    let bounds = SceneBounds::of_rect(
      Size {
        width: 0.0,
        height: 100.0,
      },
      Affine::translation(50.0, 50.0),
    );

    assert!(
      bounds.is_some_and(SceneBounds::is_empty),
      "zero-sized rect should produce empty bounds, got {:?}",
      bounds.map(|bounds| (bounds.left, bounds.top, bounds.right, bounds.bottom))
    );
  }

  #[test]
  fn merge_bounds_ignores_empty_bounds() {
    let empty = SceneBounds {
      left: 0,
      top: 5,
      right: 0,
      bottom: 10,
    };
    let real = SceneBounds {
      left: 1000,
      top: 0,
      right: 1200,
      bottom: 50,
    };

    for (left, right) in [(empty, real), (real, empty)] {
      let merged = merge_bounds(Some(left), Some(right));
      assert!(
        merged.is_some_and(
          |bounds| (bounds.left, bounds.top, bounds.right, bounds.bottom)
            == (real.left, real.top, real.right, real.bottom)
        ),
        "empty bounds must not expand the union"
      );
    }
  }
}
