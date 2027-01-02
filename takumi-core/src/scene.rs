//! Backend-agnostic paint scene: the stacking-context tree that decides paint order, grouping, and
//! bounds.

mod bounds;
#[cfg(feature = "fragmentation")]
mod pages;
mod stacking_context;
#[cfg(feature = "fragmentation")]
mod window;
#[cfg(not(feature = "fragmentation"))]
#[path = "scene/window_stub.rs"]
mod window;

#[cfg(feature = "fragmentation")]
use std::cmp::Reverse;

use rustc_hash::{FxHashMap, FxHashSet};
#[cfg(feature = "fragmentation")]
use smallvec::SmallVec;

#[cfg(feature = "native-motion")]
use crate::style::{has_3d_transform, resolve_3d_transform, warn_preserve_3d};
use crate::{
  error::Result,
  geometry::{ComputedLayout, Point, Size},
  layout::{
    inline::{FragmentItems, OutlineOrder},
    tree::{BoxId, BoxRef, Boxes, ContainingBlocks, LayoutBox, LayoutResults, StitchedFragment},
  },
  paint_chunk::{ChunkPart, PaintChunk},
  paint_property::{
    BoxGeometry, ClipId, ContainerContents, LineClampFloatClip, NodeProperties, PropertyState,
    PropertyTrees,
  },
  painter::OwnContent,
  painter::{BoxPainter, OverflowClip},
  sort_key::{sort_by, sort_by_key},
  style::{Affine, Display},
  viewport::Viewport,
};
#[cfg(feature = "fragmentation")]
use crate::{geometry::transformed_rect_extents, painter::LineItem};
pub use bounds::SceneBounds;
pub(crate) use bounds::text_ink_reach;
#[cfg(feature = "fragmentation")]
pub(crate) use bounds::{box_ink_reach, has_inline_paint_content};
use bounds::{
  compute_node_paint_bounds, filter_bounds, inline_outlines, merge_bounds, set_effect_bounds,
};
#[cfg(feature = "fragmentation")]
pub(crate) use pages::scrollable_block_end;
#[cfg(feature = "fragmentation")]
pub use pages::{PageWindows, PagedScene, SceneRef};
use stacking_context::PaintBucket;
pub(crate) use stacking_context::{BoxPart, PaintPhase};
pub use stacking_context::{PaintItem, PaintItemKind, StackingContextNode};
#[cfg(feature = "fragmentation")]
pub use window::LineFrame;
pub use window::{ChunkWindows, PageWindow};

/// A node's resolved paint inputs.
#[derive(Clone)]
pub struct NodePaint {
  /// The box and its descendants in preorder, including boxes on inline layers.
  pub subtree: std::ops::Range<usize>,
  /// Layout id of the node.
  pub node_id: BoxId,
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
  #[cfg(feature = "fragmentation")]
  pub page_top: f32,
  /// This fragment of a positioned subtree fits within its sheet’s bleed.
  #[cfg(feature = "fragmentation")]
  pub in_bleed: bool,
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
  pub(crate) inline_outlines: Option<Vec<(BoxId, OutlineOrder)>>,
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
  pub(crate) span: BoxId,
  /// The union of its fragments' border boxes, placed in its block's border box.
  pub(crate) layout: ComputedLayout,
  /// The layout of its block's fragment, whose inline content it paints part of.
  pub(crate) block: ComputedLayout,
}

impl LayoutBox {
  pub(crate) fn paint_layout(
    &self,
    parent: Point<f32>,
    mut layout: ComputedLayout,
  ) -> ComputedLayout {
    let style = &self.context.style;
    let local = self
      .context
      .local_transform(layout.size.width, layout.size.height);
    layout.location = style.paint_offset_after_translation(parent + layout.location, local);
    layout
  }
}

impl NodePaint {
  /// The box this paint belongs to, including a span on an inline layer.
  pub fn resolve<'a>(&self, boxes: &'a Boxes) -> BoxRef<'a> {
    boxes.get(BoxId::new(self.subtree.start))
  }

  /// The fragment's layout with its border box in the space that paint snaps to pixels in.
  pub fn layout(&self, results: &LayoutResults) -> Result<ComputedLayout> {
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
    let node = self.resolve(scene.boxes);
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
      if let Some(items) = content.fragment_items_for_size(node.context.font_size()) {
        for (id, origin, size, line) in items.named_rects(&content) {
          visit(id, origin, size, Some((line, layout.size.width)));
        }
      }
    }
  }

  /// The fragment it paints placed in its box's fragments stitched together, from `results`.
  pub(crate) fn stitched_fragment(&self, results: &LayoutResults) -> Result<StitchedFragment> {
    let mut fragment = match self.inline_layer {
      Some(layer) => StitchedFragment::unbroken(layer.layout),
      None => results.stitched_fragment(self.node_id, self.fragment_index)?,
    };
    fragment.layout.location = self.paint_offset;
    Ok(fragment)
  }
}

/// Where a box's children start: the device transform and Blink's paint offset of the space
/// their layout locations are measured in.
#[derive(Clone, Copy)]
struct ChildBase {
  transform: Affine,
  paint_offset: Point<f32>,
  #[cfg(feature = "fragmentation")]
  page_top: f32,
  #[cfg(feature = "fragmentation")]
  bleed_end: Option<f32>,
  #[cfg(feature = "fragmentation")]
  in_bleed: bool,
}

#[derive(Clone)]
struct StackingContextBuildVisit<'a> {
  current: BoxRef<'a>,
  node_id: BoxId,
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
#[derive(Clone)]
struct LayerVisit<'a> {
  layer: InlineLayer,
  /// Its block's paint bounds, which hold its ink.
  bounds: Option<SceneBounds>,
  /// The clip its block's children start from, which the boxes inside it start from instead.
  block_clip: Option<ClipId>,
  /// The visits of the boxes inside it, as its block's children made them.
  inner: Vec<StackingContextBuildVisit<'a>>,
}

/// What a scene build saw of the out-of-flow boxes and their containing blocks.
#[cfg(feature = "fragmentation")]
#[derive(Default)]
struct BuildTrace {
  /// The fragments visited of boxes that positioned out-of-flow boxes as their containing block.
  containing_blocks: Vec<(BoxId, usize)>,
  /// The boxes with out-of-flow children among the fragments visited.
  parents: Vec<BoxId>,
}

/// One of the root's fragments a scene paints, at its offset in the scene.
#[derive(Clone, Copy)]
struct RootFragment {
  #[cfg(feature = "fragmentation")]
  bleed_end: Option<f32>,
  fragment_index: usize,
  paint_offset: Point<f32>,
  /// The size percentages of the root resolve against in this fragment.
  container_size: Size<Option<f32>>,
}

/// The scene layers of the root fragments `roots` names, laid out as `layout_results` says.
fn build_layers<'a>(
  boxes: &'a Boxes,
  layout_results: &LayoutResults,
  paint_bounds: bool,
  roots: &[RootFragment],
  #[cfg(feature = "fragmentation")] mut trace: Option<&mut BuildTrace>,
) -> Result<SceneLayers> {
  let mut contexts = vec![StackingContextNode::with_root(None)];
  let mut source_order = 0usize;
  let mut containing_blocks = ContainingBlocks::default();
  let mut properties = PropertyTrees::default();
  let mut contents: FxHashMap<BoxId, ContainerContents> = FxHashMap::default();
  let mut hoisted = HoistedFragments::default();
  // Each table with collapsed borders being visited: the context its boxes paint in, and its paint.
  let mut collapsed_borders: AfterVisits<(usize, NodePaint)> = AfterVisits::default();
  // The first root fragment pops first, so its page paints first.
  let mut visits: Vec<StackingContextBuildVisit<'_>> = roots
    .iter()
    .rev()
    .map(
      |&RootFragment {
         #[cfg(feature = "fragmentation")]
         bleed_end,
         fragment_index,
         paint_offset,
         container_size,
       }| StackingContextBuildVisit {
        current: boxes.root(),
        node_id: BoxId::ROOT,
        fragment_index,
        base: ChildBase {
          transform: Affine::translation(paint_offset.x, paint_offset.y),
          paint_offset,
          #[cfg(feature = "fragmentation")]
          page_top: paint_offset.y,
          #[cfg(feature = "fragmentation")]
          bleed_end,
          #[cfg(feature = "fragmentation")]
          in_bleed: false,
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
    while let Some((cb, deferred)) = hoisted.finished(visits.len(), boxes, layout_results) {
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

    #[cfg(feature = "native-motion")]
    warn_preserve_3d(&current.context);

    let placed = visit.base.paint_offset + layout.location;
    #[cfg(feature = "native-motion")]
    let mut projective_layer = None;
    let (current_transform, next_paint_offset) = {
      #[cfg(feature = "native-motion")]
      let is_3d = layer.is_none() && has_3d_transform(&current.context.style);
      #[cfg(not(feature = "native-motion"))]
      let is_3d = false;
      if is_3d {
        #[cfg(feature = "native-motion")]
        {
          let Some((current_t, next_off, proj)) =
            resolve_3d_transform(current, layout, layout_results, visit.base.transform)
          else {
            continue;
          };
          projective_layer = proj;
          (current_t, next_off)
        }
        #[cfg(not(feature = "native-motion"))]
        {
          (visit.base.transform, placed)
        }
      } else {
        // A transform or containment applies to no box that is not atomic.
        let local_transform = if layer.is_some() {
          Affine::IDENTITY
        } else {
          current
            .context
            .local_transform(layout.size.width, layout.size.height)
        };
        let mut current_transform = visit.base.transform;
        current_transform *= Affine::translation(layout.location.x, layout.location.y);
        current_transform *= local_transform;
        let offset = if layer.is_some() {
          placed
        } else {
          current
            .context
            .style
            .paint_offset_after_translation(placed, local_transform)
        };
        (current_transform, offset)
      }
    };
    let child_base = ChildBase {
      transform: current_transform,
      paint_offset: next_paint_offset,
      #[cfg(feature = "fragmentation")]
      page_top: visit.base.page_top,
      #[cfg(feature = "fragmentation")]
      bleed_end: visit.base.bleed_end,
      #[cfg(feature = "fragmentation")]
      in_bleed: visit.base.bleed_end.is_some_and(|end| {
        (visit.base.in_bleed || current.is_out_of_flow())
          && transformed_rect_extents(Point::ZERO, layout.size, current_transform)
            .is_some_and(|(_, _, _, bottom)| bottom <= end)
      }),
    };
    let state = match visit.line_clamp_float_clip {
      Some(clip) if layout_results.is_line_clamp_clipped_float(visit.node_id) => {
        clip.apply(&mut properties, visit.state, &current.subtree())
      }
      _ => visit.state,
    };
    #[cfg(feature = "native-motion")]
    let state = if let Some(proj_layer) = projective_layer {
      let mut state = state;
      state.effect = Some(properties.add_projective_effect(
        proj_layer,
        state.effect,
        state.clip,
        current.subtree(),
      ));
      state
    } else {
      state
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
      BoxGeometry {
        layout,
        transform: current_transform,
        paint_offset: child_base.paint_offset,
      },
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
      #[cfg(feature = "fragmentation")]
      page_top: child_base.page_top,
      #[cfg(feature = "fragmentation")]
      in_bleed: child_base.in_bleed,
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
    if current.canvas_background().is_some()
      && let Some(page) = roots
        .iter()
        .find(|page| page.fragment_index == visit.context_fragment)
    {
      let root_size = layout_results
        .fragment_layout(BoxId::ROOT, page.fragment_index)?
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
          node: visit.node_id,
          fragment_index: visit.fragment_index,
        },
      );
      hoisted.enter(
        (visit.node_id, visit.fragment_index),
        visits.len(),
        layout_results,
      );
    }
    #[cfg(feature = "fragmentation")]
    if let Some(trace) = trace.as_deref_mut()
      && layer.is_none()
      && !layout_results
        .hoisted_children((visit.node_id, visit.fragment_index))
        .is_empty()
    {
      trace
        .containing_blocks
        .push((visit.node_id, visit.fragment_index));
    }

    let block_bounds = node_paint.paint_bounds;
    let table_borders = (layer.is_none()
      && layout_results
        .table_fragment(visit.node_id, visit.fragment_index)
        .is_some_and(|fragment| !fragment.column_edges.is_empty()))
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

    // A table without parts still paints its collapsed borders.
    if !current.has_children() && table_borders.is_none() {
      continue;
    }

    // An inline formatting context paints its text, and its children paint as boxes.
    if let Some(borders) = table_borders {
      collapsed_borders.push(visits.len(), (context_id, borders));
    }

    // A box broken across pages visits only the children each of its fragments holds, a hoisted one
    // from the fragment of its containing block that positioned it.
    let container_index = |cb: BoxId| {
      contents
        .get(&cb)
        .map_or(visit.fragment_index, |container| container.fragment_index)
    };
    let mut children = layout_results.children_in(current, visit.fragment_index, container_index);
    // Flex and grid items paint in order-modified document order, where an out-of-flow child
    // counts as `order: 0`.
    let display = current.context.style.base_data.display;

    if display.is_flex() || display.is_grid() {
      sort_by_key(&mut children, |child| {
        if child.is_out_of_flow() {
          0
        } else {
          child.context.style.misc3_data.order.0
        }
      });
    }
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
    let first_child = visits.len();
    let child_visit = |child: BoxRef<'a>| StackingContextBuildVisit {
      current: child,
      node_id: child.id,
      fragment_index: 0,
      base: child_base,
      container_size: child_container_size,
      state: PropertyState {
        clip: None,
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

    #[cfg(feature = "fragmentation")]
    {
      let containers = layout_results.child_containers(visit.node_id);

      if !containers.is_empty() {
        hoisted.note_parent(
          child_visit(current),
          containers
            .iter()
            .filter_map(|cb| Some((*cb, contents.get(cb)?.fragment_index)))
            .collect(),
        );
      }
      if let Some(trace) = trace.as_deref_mut()
        && (!containers.is_empty() || children.iter().any(|child| child.is_out_of_flow()))
      {
        trace.parents.push(visit.node_id);
      }
    }

    for child in children.into_iter().rev() {
      let hoisted_cb = layout_results.hoisted_cb(child.id);
      let container_fragment_index = hoisted_cb.map_or(visit.fragment_index, container_index);

      for child_fragment_index in layout_results.fragments_in(child.id, container_fragment_index) {
        if hoisted_cb.is_some() && !hoisted.claim(child.id, child_fragment_index) {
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

        visits.push(StackingContextBuildVisit {
          fragment_index: child_fragment_index,
          base,
          container_size: base_container,
          state: PropertyState {
            clip,
            effect: node_properties.contents.effect,
          },
          ..child_visit(child)
        });
      }
    }
    if !layers.is_empty() {
      let children = visits.split_off(first_child);
      visits.extend(nest_in_layers(layers, children));
    }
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
    layers.set_bounds(boxes);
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
  fn set_bounds(&mut self, boxes: &Boxes) {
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
      if let Some(root_paint) = self.contexts[context_id].roots.first() {
        let context = &root_paint.resolve(boxes).get().context;

        paint_bounds = filter_bounds(paint_bounds, context, root_paint.transform);
      }
      self.contexts[context_id].paint_bounds = if unknown { None } else { paint_bounds };
    }

    set_effect_bounds(boxes, &self.contexts, &mut self.properties);
  }
}

/// A render tree laid out, with the stacking contexts that paint it.
pub struct Scene {
  /// Its boxes.
  pub boxes: Boxes,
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
  /// Lays `boxes` out in `viewport` and builds its scene at the origin.
  pub fn lay_out(boxes: Boxes, viewport: Viewport, paint_bounds: bool) -> Result<Self> {
    let results = LayoutResults::compute_for_paint(&boxes, viewport.into());
    results.check_limits()?;
    let container_size = Size::from(viewport.size);
    let size = container_size.zip_map(results.layout(BoxId::ROOT).size, Option::unwrap_or);

    log::debug!(target: "takumi::layout", "laid out a {}x{}px canvas", size.width, size.height);

    let layers = build_layers(
      &boxes,
      &results,
      paint_bounds,
      &[RootFragment {
        #[cfg(feature = "fragmentation")]
        bleed_end: None,
        fragment_index: 0,
        paint_offset: Point::ZERO,
        container_size,
      }],
      #[cfg(feature = "fragmentation")]
      None,
    )?;

    Ok(Self::new(boxes, results, layers, size))
  }

  /// The scene of `boxes` laid out as `results` and stacked as `layers`.
  pub(crate) fn new(
    boxes: Boxes,
    results: LayoutResults,
    layers: SceneLayers,
    size: Size<f32>,
  ) -> Self {
    let SceneLayers {
      contexts,
      properties,
    } = layers;

    Self {
      boxes,
      results,
      contexts,
      properties,
      size,
    }
  }

  /// The scene as the painters read it.
  pub fn view(&self) -> SceneView<'_> {
    SceneView {
      boxes: &self.boxes,
      results: &self.results,
      contexts: &self.contexts,
      properties: &self.properties,
    }
  }
}

/// A scene as the painters read it: the scene of a whole tree, or a window of a paged layout.
#[derive(Clone, Copy)]
pub struct SceneView<'a> {
  /// The boxes.
  pub boxes: &'a Boxes,
  /// The layout.
  pub results: &'a LayoutResults,
  /// The stacking contexts; the first is the synthetic root.
  pub contexts: &'a [StackingContextNode],
  /// The clips and effects the boxes paint under.
  pub properties: &'a PropertyTrees,
}

impl SceneView<'_> {
  /// The characters of the scene's text that no font it can use draws, each once, in paint order.
  pub fn uncovered_characters(self) -> Vec<char> {
    self.uncovered_characters_in(PageWindow::default())
  }

  /// Like [`Self::uncovered_characters`], restricted to the runs the painters keep through
  /// `window`.
  pub fn uncovered_characters_in(self, window: PageWindow) -> Vec<char> {
    let mut characters = Vec::new();
    let mut seen = FxHashSet::default();
    let chunks = PaintChunk::in_paint_order(self.contexts);
    #[cfg(feature = "fragmentation")]
    let owners = PaintChunk::effect_owners(&chunks, self.properties);
    #[cfg(not(feature = "fragmentation"))]
    let owners: [Option<&NodePaint>; 0] = [];
    let visible = window.visible_chunks(&chunks, &owners, self);

    for (index, chunk) in chunks.iter().enumerate() {
      if chunk.part != ChunkPart::Content {
        continue;
      }
      let Some(chunk_window) = visible.window_for(index) else {
        continue;
      };
      let node = chunk.node.resolve(self.boxes);
      let content = OwnContent::of_paint(self, node, chunk.node);
      let font_style = content.font_style(&node.context);
      let Ok(layout) = chunk.node.layout(self.results) else {
        continue;
      };
      let Some(Ok(painted)) = content.lay_out_inline(&font_style, layout) else {
        continue;
      };
      let keep = painted.line_filter(chunk_window, chunk.node.transform);
      for character in painted.uncovered_characters(keep) {
        if seen.insert(character) {
          characters.push(character);
        }
      }
    }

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
  /// The parents visited of boxes other boxes positioned.
  parents: FxHashMap<BoxId, HoistingParent<'a>>,
  claimed: FxHashSet<(BoxId, usize)>,
  /// The fragments of containing blocks being visited.
  entered: AfterVisits<(BoxId, usize)>,
}

/// The first visit of a box whose children other boxes positioned.
#[cfg(feature = "fragmentation")]
struct HoistingParent<'a> {
  /// How many such boxes were visited before it.
  order: usize,
  /// What a visit of such a child takes from it.
  visit: StackingContextBuildVisit<'a>,
  /// The fragments of the children's containing blocks being visited then. It visits the children
  /// they hold itself, and leaves those of later ones to them.
  containers: SmallVec<[(BoxId, usize); 2]>,
}

#[cfg(feature = "fragmentation")]
impl<'a> HoistedFragments<'a> {
  /// Whether the fragment `fragment_index` of `node` is still to visit, which it then no longer is.
  fn claim(&mut self, node: BoxId, fragment_index: usize) -> bool {
    self.claimed.insert((node, fragment_index))
  }

  fn note_parent(
    &mut self,
    visit: StackingContextBuildVisit<'a>,
    containers: SmallVec<[(BoxId, usize); 2]>,
  ) {
    let order = self.parents.len();

    self.parents.entry(visit.node_id).or_insert(HoistingParent {
      order,
      visit,
      containers,
    });
  }

  fn enter(&mut self, container: (BoxId, usize), visits_left: usize, results: &LayoutResults) {
    if !results.hoisted_children(container).is_empty() {
      self.entered.push(visits_left, container);
    }
  }

  /// The containing block whose boxes are done with `visits_len` visits left, and the visits of
  /// the boxes its fragment positioned that no parent claimed, each from its parent's.
  fn finished(
    &mut self,
    visits_len: usize,
    boxes: &'a Boxes,
    results: &LayoutResults,
  ) -> Option<(BoxId, Vec<StackingContextBuildVisit<'a>>)> {
    let container = self.entered.pop_done(visits_len)?;
    let mut deferred = Vec::new();

    for &id in results.hoisted_children(container) {
      let child = boxes.get(id);
      let Some(HoistingParent { order, visit, .. }) = child
        .layout_parent()
        .and_then(|parent| self.parents.get(&parent.id))
        .filter(|parent| {
          parent
            .containers
            .iter()
            .any(|&(cb, index)| cb == container.0 && index < container.1)
        })
      else {
        continue;
      };

      for fragment_index in results.fragments_in(id, container.1) {
        if self.claimed.insert((id, fragment_index)) {
          deferred.push((
            *order,
            StackingContextBuildVisit {
              current: child,
              node_id: id,
              fragment_index,
              ..visit.clone()
            },
          ));
        }
      }
    }
    sort_by_key(&mut deferred, |(order, visit)| {
      (*order, Reverse(visit.node_id))
    });
    Some((
      container.0,
      deferred.into_iter().map(|(_, visit)| visit).collect(),
    ))
  }
}

#[cfg(not(feature = "fragmentation"))]
#[derive(Default)]
struct HoistedFragments {}

#[cfg(not(feature = "fragmentation"))]
impl HoistedFragments {
  fn claim(&mut self, _node: BoxId, _fragment_index: usize) -> bool {
    true
  }

  fn enter(&mut self, _container: (BoxId, usize), _visits_left: usize, _results: &LayoutResults) {}

  fn finished<'a>(
    &mut self,
    _visits_len: usize,
    _boxes: &'a Boxes,
    _results: &LayoutResults,
  ) -> Option<(BoxId, Vec<StackingContextBuildVisit<'a>>)> {
    None
  }
}

/// The visits of the `display: inline` elements painting as layers of their own on the lines of
/// the block's fragment, in tree order.
fn inline_layer_visits<'a>(
  block: BoxRef<'a>,
  items: Option<&FragmentItems>,
  layout: ComputedLayout,
  visit: impl Fn(BoxRef<'a>, InlineLayer) -> StackingContextBuildVisit<'a>,
) -> Vec<StackingContextBuildVisit<'a>> {
  let Some(items) = items.filter(|items| !items.inline_layers().is_empty()) else {
    return Vec::new();
  };

  items
    .inline_layers()
    .iter()
    .map(|rect| {
      let owner = block.boxes().get(rect.span);
      let layer = InlineLayer {
        span: rect.span,
        layout: ComputedLayout::new(
          rect.origin,
          rect.size,
          owner.border_px(),
          owner.padding_px(items.content_box.width()),
        ),
        block: layout,
      };

      visit(owner, layer)
    })
    .collect()
}

/// `children`, a block's child visits, with each box inside one of `layers` moved into the
/// innermost such layer's visit, and the layers among them, in the order a visit pushes them.
fn nest_in_layers<'a>(
  layers: Vec<StackingContextBuildVisit<'a>>,
  children: Vec<StackingContextBuildVisit<'a>>,
) -> Vec<StackingContextBuildVisit<'a>> {
  let mut visits = children;
  let mut outside = Vec::new();
  // The layers that hold the next box in tree order, outermost first.
  let mut open: Vec<StackingContextBuildVisit<'a>> = Vec::new();
  let place = |visit, open: &mut [StackingContextBuildVisit<'a>], outside: &mut Vec<_>| match open
    .last_mut()
    .and_then(|layer| layer.inline_layer.as_mut())
  {
    Some(layer) => layer.inner.push(visit),
    None => outside.push(visit),
  };

  visits.extend(layers);
  // Stable, so a layer's own box comes before the layer, which does not hold it.
  sort_by_key(&mut visits, |visit| visit.current.id);
  for visit in visits {
    while let Some(layer) = open.pop_if(|layer| !layer.current.holds(visit.current.id)) {
      place(layer, &mut open, &mut outside);
    }
    if visit.inline_layer.is_some() {
      open.push(visit);
    } else {
      place(visit, &mut open, &mut outside);
    }
  }
  while let Some(layer) = open.pop() {
    place(layer, &mut open, &mut outside);
  }

  in_visit_order(outside)
}

/// `visits` in the order a visit pushes its children: the last in tree order first, so the first
/// pops first.
fn in_visit_order<'a>(
  mut visits: Vec<StackingContextBuildVisit<'a>>,
) -> Vec<StackingContextBuildVisit<'a>> {
  sort_by(&mut visits, |a, b| b.current.id.cmp(&a.current.id));
  visits
}

#[cfg(test)]
mod tests {
  #[cfg(feature = "fragmentation")]
  use super::{PageWindows, pages::PageReach};
  use super::{Scene, SceneBounds, merge_bounds};
  #[cfg(feature = "fragmentation")]
  use crate::layout::page_sizes::PageSizes;
  use crate::{
    geometry::{AvailableSpace, Point, Size},
    layout::{
      inline::testing::render_tree,
      node::Node,
      tree::{BoxId, HOLDS_ASKED, LayoutResults},
    },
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
        .fragment_items(BoxId::ROOT, 0)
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
    let item = scene.boxes.root().child(0);
    item.marker().expect("marker");
    let mut marker_offset = None;
    scene.view().for_each_paint(|paint| {
      if paint.subtree.start == usize::from(item.id) {
        let layout = paint.layout(&scene.results).expect("host layout");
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
  fn each_inline_layer_reads_only_its_own_runs() {
    let spans: [Node; 64] =
      std::array::from_fn(|_| Node::container([Node::text("a ")]).with_class_name("span"));
    let root = render_tree(spans, ".span { display: inline; position: relative }");
    let scene = Scene::lay_out(root, Viewport::new((200, 200)), false).expect("scene lays out");
    let view = scene.view();
    let read = std::cell::Cell::new(0);
    let mut painted = 0;
    view.for_each_paint(|paint| {
      let node = paint.resolve(view.boxes);
      let content = OwnContent::of_paint(view, node, paint);
      let style = content.font_style(&node.context);
      let layout = paint.layout(&scene.results).expect("paint layout");
      if let Some(inline) = content.lay_out_inline(&style, layout) {
        let inline = inline.expect("resolved runs");
        let lines = inline.lines(|_| {
          read.set(read.get() + 1);
          true
        });
        painted += lines.runs().len();
      }
    });
    assert_eq!((painted, read.get()), (64, 64));
  }

  #[test]
  fn nesting_in_inline_layers_asks_each_box_a_few_times() {
    let spans: [Node; 64] = std::array::from_fn(|_| {
      Node::container([Node::container([]).with_class_name("atom")]).with_class_name("span")
    });
    let root = render_tree(
      spans,
      ".span { display: inline; position: relative } .atom { display: inline-block; width: 1px }",
    );
    HOLDS_ASKED.set(0);
    Scene::lay_out(root, Viewport::new((200, 200)), false).expect("scene lays out");
    let asked = HOLDS_ASKED.get();

    // 64 layers and the 64 boxes in them.
    assert!((64..=4 * 128).contains(&asked), "{asked}");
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
