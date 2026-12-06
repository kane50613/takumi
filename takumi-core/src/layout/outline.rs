//! The rects a box's outline encloses, collected as Blink's
//! [`PhysicalBoxFragment::AddSelfOutlineRects`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/physical_box_fragment.cc)
//! collects them once layout has placed every box.

use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::{
  context::BoxId,
  geometry::{ComputedLayout, NodeId, Point, Rect, Size},
  layout::{
    inline::{FragmentItems, OutlinePath},
    layout_view::LayoutView,
    tree::{NodeOrigin, OrderedChild, RenderNode},
  },
  layout_unit::{LayoutUnit, UnitOffset, UnitRect},
  style::{Affine, OutlineStyle},
};

/// Blink's `OutlineType`: which rects an outline encloses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutlineType {
  /// `kDontIncludeBlockInkOverflow`: the box's own, for an outline of lines.
  BorderBox,
  /// `kIncludeBlockInkOverflow`: with the text and boxes inside, for a focus ring.
  InkOverflow,
  /// `kIncludeBlockInkOverflowForAnchor`: with the out-of-flow boxes too, for a focus ring around
  /// a link.
  AnchorInkOverflow,
}

impl OutlineType {
  /// Blink's `OutlineRectsShouldIncludeBlockInkOverflow`: ink overflow for a focus ring.
  fn of(node: &RenderNode) -> Self {
    if node.context.style.misc_data.outline_style == OutlineStyle::Auto {
      Self::InkOverflow
    } else {
      Self::BorderBox
    }
  }

  /// Blink's `ShouldIncludeBlockInkOverflow`.
  fn includes_ink_overflow(self) -> bool {
    self != Self::BorderBox
  }

  /// The type for `node`'s own rects, which a link raises to take in its out-of-flow boxes, as
  /// `AddSelfOutlineRects` does.
  fn for_self(self, node: &RenderNode) -> Self {
    if self.includes_ink_overflow() && node.is_anchor() {
      Self::AnchorInkOverflow
    } else {
      self
    }
  }
}

/// The rects an outline encloses, in the border-box space of the box it belongs to.
#[derive(Clone, Debug, Default)]
pub struct OutlineRects(Vec<UnitRect>);

impl OutlineRects {
  /// The rects of `fragment`'s outline, as Blink's `FragmentPainter::PaintOutline` collects them:
  /// its border box first, then for a focus ring the text and boxes inside.
  pub(crate) fn of_box(fragment: OutlineFragment<'_>) -> Self {
    let mut rects = Vec::new();

    fragment.add_self_rects(OutlineType::of(fragment.node), &mut rects);
    Self(rects)
  }

  /// The border box of `size` alone, the outline of a box with nothing inside.
  pub fn border_box(size: Size<f32>) -> Self {
    Self(vec![UnitRect::nearest(Point::ZERO, size)])
  }

  /// The rects, the box's border box first unless it is anonymous.
  pub(crate) fn rects(&self) -> &[UnitRect] {
    &self.0
  }

  /// The rect around them all, as Blink's `UnionOutlineRectCollector` unites them.
  pub(crate) fn union(&self) -> Option<Rect<f32>> {
    self
      .0
      .iter()
      .map(|rect| rect.to_rect())
      .reduce(|a, b| Rect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
      })
  }
}

/// A fragment of a box, as the finished layout placed it.
#[derive(Clone, Copy)]
pub(crate) struct OutlineFragment<'a> {
  pub(crate) node: &'a RenderNode,
  pub(crate) node_id: NodeId,
  pub(crate) fragment_index: usize,
  pub(crate) layout: ComputedLayout,
  pub(crate) results: LayoutView<'a>,
}

impl<'a> OutlineFragment<'a> {
  /// Blink's `AddSelfOutlineRects`: [`Self::add_rects`] with a link's type raised.
  fn add_self_rects(self, outline_type: OutlineType, rects: &mut Vec<UnitRect>) {
    self.add_rects(outline_type.for_self(self.node), rects);
  }

  /// Blink's `AddOutlineRects` for a box: its border box unless it is an anonymous block, then for
  /// ink overflow the rects of what it holds, unless it clips its overflow.
  fn add_rects(self, outline_type: OutlineType, rects: &mut Vec<UnitRect>) {
    if !self.node.is_anonymous_block_flow() {
      rects.push(self.border_box());
    }
    if !outline_type.includes_ink_overflow() || self.node.context.style.clips_overflow() {
      return;
    }

    self.add_rects_for_normal_children(outline_type, rects);
    if outline_type == OutlineType::AnchorInkOverflow {
      for child in self.positioned_children() {
        self.add_rects_for_descendant(child, outline_type, OutlinePath::Fragments, rects);
      }
    }
  }

  /// Blink's `AddOutlineRectsForNormalChildren`: its inline content's text items, then each box
  /// inside it in flow, the way the fragment items or `LayoutInline` reach it.
  fn add_rects_for_normal_children(self, outline_type: OutlineType, rects: &mut Vec<UnitRect>) {
    let items = self.items();
    let content = items.as_deref().map(FragmentItems::content_outline);

    if let Some(content) = content {
      rects.extend_from_slice(&content.rects);
    }
    for child in self.in_flow_children() {
      let id = child.node.context.box_id();
      let path = if content.is_some_and(|content| content.children_boxes.contains(&id)) {
        OutlinePath::Children
      } else {
        OutlinePath::Fragments
      };

      self.add_rects_for_descendant(child, outline_type, path, rects);
    }
  }

  /// Blink's `AddOutlineRectsForDescendant`, or `LayoutBoxModelObject::AddOutlineRectsForDescendant`
  /// once `path` passes through an inline box's children: `child`'s rects, mapped into this box's
  /// border-box space through where it sits and its transform. An outside list marker adds none.
  fn add_rects_for_descendant(
    self,
    child: Self,
    outline_type: OutlineType,
    path: OutlinePath,
    rects: &mut Vec<UnitRect>,
  ) {
    if child.node.is_outside_list_marker() {
      return;
    }

    let mut child_rects = Vec::new();

    match path {
      OutlinePath::Fragments if child.node.has_layer() => {
        child.add_rects(outline_type, &mut child_rects);
      }
      OutlinePath::Fragments => child.add_self_rects(outline_type, &mut child_rects),
      // `LayoutBlockFlow::AddOutlineRects` hands a block with inline content to its fragment.
      OutlinePath::Children if child.items().is_some() => {
        child.add_self_rects(outline_type, &mut child_rects);
      }
      OutlinePath::Children => child.add_children_rects(outline_type, &mut child_rects),
    }

    rects.extend(child_rects.into_iter().map(|rect| child.placed(rect)));
  }

  /// Blink's `LayoutBlock::AddOutlineRects`, which a box without inline content reached through an
  /// inline box's children takes: its border box unless it is anonymous, then for ink overflow
  /// the rects of the boxes inside it in flow, reached the same way.
  fn add_children_rects(self, outline_type: OutlineType, rects: &mut Vec<UnitRect>) {
    if self.node.origin != NodeOrigin::Anonymous {
      rects.push(self.border_box());
    }
    if !outline_type.includes_ink_overflow() || self.node.context.style.clips_overflow() {
      return;
    }
    for child in self.in_flow_children() {
      self.add_rects_for_descendant(child, outline_type, OutlinePath::Children, rects);
    }
  }

  /// The border box, at the origin.
  fn border_box(self) -> UnitRect {
    UnitRect::nearest(Point::ZERO, self.layout.size)
  }

  /// `rect`, in this box's border-box space, mapped into its parent's as Blink's
  /// `LocalToAncestorRect` maps it through a transform, or moved by its offset.
  fn placed(self, rect: UnitRect) -> UnitRect {
    let Size { width, height } = self.layout.size;
    let location = self.layout.location;
    let context = &self.node.context;
    let transform = context
      .style
      .local_transform(width, height, &context.sizing);

    if transform.is_identity() {
      return UnitRect {
        offset: UnitOffset {
          left: rect.x() + LayoutUnit::from_float_round(location.x),
          top: rect.y() + LayoutUnit::from_float_round(location.y),
        },
        size: rect.size,
      };
    }

    rect
      .to_rect()
      .transformed(Affine::translation(location.x, location.y) * transform)
      .map_or(rect, UnitRect::enclosing)
  }

  /// Its inline content, laid out.
  fn items(self) -> Option<Rc<FragmentItems>> {
    self
      .node
      .fragment_items_of(self.fragment_index, self.layout)
  }

  /// Each fragment this fragment holds of a box child `keep` accepts.
  fn children(self, keep: impl Fn(&OrderedChild, &RenderNode) -> bool) -> Vec<Self> {
    let Ok(children) = self.results.box_children(self.node_id) else {
      return Vec::new();
    };

    children
      .iter()
      .filter_map(|child| Some((child, child.node_in(self.node)?)))
      .filter(|(child, node)| keep(child, node))
      .flat_map(|(child, node)| self.fragments_of(child.node_id, node))
      .collect()
  }

  /// The fragments of the box `node_id` this fragment holds.
  fn fragments_of(self, node_id: NodeId, node: &'a RenderNode) -> Vec<Self> {
    self
      .results
      .fragments_in(node_id, self.fragment_index)
      .filter_map(|fragment_index| {
        Some(Self {
          node,
          node_id,
          fragment_index,
          layout: self.results.fragment_layout(node_id, fragment_index).ok()?,
          results: self.results,
        })
      })
      .collect()
  }

  /// Its box children in flow.
  fn in_flow_children(self) -> Vec<Self> {
    self.children(|_, node| !node.is_out_of_flow())
  }

  /// Blink's `ContainerForAbsolutePosition` of the box `child` when it is an inline box of this
  /// block's inline content: the innermost inline box around it that contains absolutely
  /// positioned boxes.
  fn containing_span(self, child: &OrderedChild) -> Option<&'a RenderNode> {
    let mut path = Vec::new();

    child.extend_path(&mut path);
    (1..path.len())
      .rev()
      .filter_map(|depth| self.node.node_at_path(&path[..depth]))
      .find(|span| span.contains_absolute_as_inline())
  }

  /// The out-of-flow boxes it positions, children or deeper, as Blink's fragment holds them.
  fn positioned_children(self) -> Vec<Self> {
    let mut found = Vec::new();
    let mut open = vec![(self.node, self.node_id)];

    while let Some((node, node_id)) = open.pop() {
      let Ok(children) = self.results.box_children(node_id) else {
        continue;
      };

      for child in children {
        let Some(child_node) = child.node_in(node) else {
          continue;
        };
        let container = self.results.hoisted_cb(node_id, child).unwrap_or(node_id);

        if child_node.is_out_of_flow() && container == self.node_id {
          found.extend(self.fragments_of(child.node_id, child_node));
        }
        open.push((child_node, child.node_id));
      }
    }
    found
  }
}

/// The rects a focus ring around an element of a block's inline content takes in past those its
/// lines gave it.
#[derive(Clone, Debug)]
pub struct InlineFocusRing {
  /// The element, by its decoration id.
  pub(crate) owner: usize,
  /// How far the ring reaches past the rects.
  pub(crate) reach: f32,
  /// The rects, in the block's border-box space.
  pub(crate) rects: OutlineRects,
}

/// The focus rings of the elements of `block`'s inline content that `layer` paints, each with what
/// each box inside the element adds, and for a link, the out-of-flow boxes the element contains,
/// as Blink's `AddOutlineRectsForInlineBox` adds them.
pub(crate) fn inline_focus_rings(
  block: OutlineFragment<'_>,
  items: &FragmentItems,
  layer: Option<usize>,
) -> Vec<InlineFocusRing> {
  let owners: FxHashMap<usize, f32> = items
    .outline_rects_in(layer)
    .iter()
    .filter_map(|rect| Some((rect.owner, rect.outline.focus_ring?.reach())))
    .collect();

  if owners.is_empty() {
    return Vec::new();
  }

  let spans = block.node.inline_spans(items);
  let elements: FxHashMap<usize, &RenderNode> = spans
    .decorations()
    .filter(|decoration| owners.contains_key(&decoration.id))
    .map(|decoration| (decoration.id, decoration.owner))
    .collect();
  let children: FxHashMap<BoxId, OutlineFragment<'_>> = block
    .children(|_, _| true)
    .into_iter()
    .map(|child| (child.node.context.box_id(), child))
    .collect();
  let mut rects: FxHashMap<usize, Vec<UnitRect>> = FxHashMap::default();

  for focus_ring_box in items.focus_ring_boxes() {
    let (Some(element), Some(&child)) = (
      elements.get(&focus_ring_box.owner),
      children.get(&focus_ring_box.id),
    ) else {
      continue;
    };

    block.add_rects_for_descendant(
      child,
      OutlineType::InkOverflow.for_self(element),
      focus_ring_box.path,
      rects.entry(focus_ring_box.owner).or_default(),
    );
  }

  for (&owner, element) in &elements {
    if !element.is_anchor() {
      continue;
    }

    for child in block.children(|child, node| {
      node.is_out_of_flow()
        && block.results.hoisted_cb(block.node_id, child).is_none()
        && block
          .containing_span(child)
          .is_some_and(|span| span.context.box_id() == element.context.box_id())
    }) {
      block.add_rects_for_descendant(
        child,
        OutlineType::AnchorInkOverflow,
        OutlinePath::Fragments,
        rects.entry(owner).or_default(),
      );
    }
  }

  rects
    .into_iter()
    .map(|(owner, rects)| InlineFocusRing {
      owner,
      reach: owners[&owner],
      rects: OutlineRects(rects),
    })
    .collect()
}
