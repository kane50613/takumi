//! Inline items flattened from a render subtree: text, spacers and boxes.

use std::{borrow::Cow, iter::successors};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::{
  metrics::{InlineBoxKind, VisualInlineBox},
  outline::InlineOutline,
};
use crate::{
  context::BoxId,
  geometry::{ComputedLayout, Point, Rect, Size},
  layout::{border::BorderProperties, tree::RenderNode},
  style::{Color, Direction, Float, Length, Position, SpacePair},
};

/// An out-of-flow box inside inline content.
#[derive(Clone)]
pub(crate) struct InlineOutOfFlow<'n> {
  /// Child-index path from the inline formatting context's root.
  pub(crate) path: SmallVec<[usize; 2]>,
  pub(crate) node: &'n RenderNode,
  /// The inline span that is its containing block, if one is.
  pub(crate) container: Option<&'n RenderNode>,
}

/// The innermost inline spans around a point in inline content that contain out-of-flow boxes.
#[derive(Clone, Copy, Default)]
struct InlineContainers<'n> {
  absolute: Option<&'n RenderNode>,
  fixed: Option<&'n RenderNode>,
}

impl<'n> InlineContainers<'n> {
  /// The containers inside `span`.
  fn within(self, span: &'n RenderNode) -> Self {
    Self {
      absolute: span
        .contains_absolute_as_inline()
        .then_some(span)
        .or(self.absolute),
      fixed: span
        .contains_fixed_as_inline()
        .then_some(span)
        .or(self.fixed),
    }
  }

  /// The span containing the out-of-flow `node`.
  fn of(self, node: &RenderNode) -> Option<&'n RenderNode> {
    match node.context.style.base_data.position {
      Position::Fixed => self.fixed,
      _ => self.absolute,
    }
  }
}

impl RenderNode {
  /// Whether an out-of-flow box sits among the inline content this node lays out, found the way
  /// [`InlineNode::collect_inlines`](super::inline_node::InlineNode::collect_inlines) walks it.
  pub(crate) fn holds_inline_out_of_flow(&self) -> bool {
    self.children.iter().flatten().any(|child| {
      child.is_out_of_flow() || (child.is_inline_span() && child.holds_inline_out_of_flow())
    })
  }

  /// The out-of-flow boxes among the inline content this node lays out, found the way
  /// [`InlineNode::collect_inlines`](super::inline_node::InlineNode::collect_inlines) walks it.
  pub(crate) fn inline_out_of_flow(&self) -> Vec<InlineOutOfFlow<'_>> {
    fn visit<'n>(
      node: &'n RenderNode,
      path: &mut SmallVec<[usize; 2]>,
      containers: InlineContainers<'n>,
      found: &mut Vec<InlineOutOfFlow<'n>>,
    ) {
      for (index, child) in node.children.iter().flatten().enumerate() {
        path.push(index);
        if child.is_out_of_flow() {
          found.push(InlineOutOfFlow {
            path: path.clone(),
            node: child,
            container: containers.of(child),
          });
        } else if child.is_inline_span() {
          visit(child, path, containers.within(child), found);
        }
        path.pop();
      }
    }

    let mut found = Vec::new();

    visit(
      self,
      &mut SmallVec::new(),
      InlineContainers::default(),
      &mut found,
    );
    found
  }

  /// Whether it is an atomic inline, a float, an outside marker, or a block-in-inline.
  pub(crate) fn is_inline_content_box(&self) -> bool {
    self.participates_as_inline_box() || self.is_block_in_inline
  }

  /// The child-index path from this node to each box among its inline content, through the inline
  /// spans holding it.
  pub(crate) fn inline_child_paths(&self) -> FxHashMap<BoxId, SmallVec<[usize; 2]>> {
    let mut paths = FxHashMap::default();

    self.collect_inline_child_paths(&mut SmallVec::new(), &mut paths);
    paths
  }

  fn collect_inline_child_paths(
    &self,
    path: &mut SmallVec<[usize; 2]>,
    paths: &mut FxHashMap<BoxId, SmallVec<[usize; 2]>>,
  ) {
    for (index, child) in self.children.iter().flatten().enumerate() {
      path.push(index);
      if child.is_inline_span() {
        child.collect_inline_child_paths(path, paths);
      } else {
        paths.insert(child.context.box_id(), path.clone());
      }
      path.pop();
    }
  }

  /// Whether the node is an inline box whose content joins its parent's lines rather than an
  /// atomic box of its own.
  pub(crate) fn is_inline_span(&self) -> bool {
    self.context.style.base_data.display.is_inline() && !self.participates_as_inline_box()
  }

  /// Whether this inline span is the containing block of fixed-position descendants, as Blink's
  /// `LayoutObject::ComputeIsFixedContainer` decides for a box that is not atomic.
  pub(crate) fn contains_fixed_as_inline(&self) -> bool {
    let style = &self.context.style;

    !style.misc1_data.filter.is_empty() || !style.misc1_data.backdrop_filter.is_empty()
  }

  /// Whether this inline span is the containing block of absolutely positioned descendants, as
  /// Blink's `LayoutObject::ComputeIsAbsoluteContainer` decides.
  pub(crate) fn contains_absolute_as_inline(&self) -> bool {
    self.context.style.base_data.position.is_positioned() || self.contains_fixed_as_inline()
  }

  /// How the box standing in for this node sits in its line.
  pub(super) fn inline_box_kind(&self) -> InlineBoxKind {
    if self.context.style.base_data.position.is_out_of_flow() {
      InlineBoxKind::OutOfFlow
    } else if self.context.style.base_data.float != Float::None {
      InlineBoxKind::Float
    } else {
      InlineBoxKind::InFlow
    }
  }
}

impl RenderNode {
  /// The path from this block to one of its boxes, including both ends.
  pub(crate) fn box_path(&self, order: usize) -> impl Iterator<Item = &Self> {
    successors(Some(self), move |node| {
      if node.order == order {
        return None;
      }
      let children = node.children.as_deref()?;
      let end = children.partition_point(|child| child.order <= order);
      children[..end].last()
    })
  }

  pub(crate) fn box_at(&self, order: usize) -> Option<&Self> {
    self.box_path(order).find(|node| node.order == order)
  }

  /// The inline boxes enclosing this item, outermost first.
  pub(crate) fn inline_ancestors(&self, order: usize) -> impl Iterator<Item = &Self> {
    self
      .box_path(order)
      .skip(1)
      .filter(|node| node.opens_inline())
  }

  pub(crate) fn inline_layer(&self, order: usize) -> Option<usize> {
    self
      .inline_ancestors(order)
      .filter(|node| node.context.style.paints_inline_layer())
      .last()
      .map(|node| node.order)
  }
}

/// The inline box a `display: inline` span opens: what its line fragments paint and how far it
/// grows the lines it is open on, resolved from its computed style.
pub(crate) struct InlineDecoration<'c> {
  /// The span, whose fragments also bound the out-of-flow boxes it contains.
  pub(crate) owner: &'c RenderNode,
  /// Whether the fragments paint, which a span kept only as a containing block does not.
  pub(crate) paints: bool,
  pub(crate) color: Color,
  pub(crate) padding: Rect<f32>,
  /// The border's widths, colours and styles; each fragment resolves its radii against its size.
  pub(crate) border: BorderProperties,
  pub(crate) outline: Option<InlineOutline>,
  /// Whether the span paints as a layer of its own; see [`ComputedStyle::paints_inline_layer`](crate::style::ComputedStyle::paints_inline_layer).
  pub(crate) layer: bool,
  /// The span's direction, which puts its start edge on the left or right.
  pub(crate) direction: Direction,
}

impl InlineDecoration<'_> {
  pub(super) fn corners(&self) -> [&SpacePair<Length>; 4] {
    let style = &self.owner.context.style.surround_data;
    [
      &style.border_top_left_radius,
      &style.border_top_right_radius,
      &style.border_bottom_right_radius,
      &style.border_bottom_left_radius,
    ]
  }

  pub(super) fn radii(&self, width: f32, height: f32) -> [(f32, f32); 4] {
    self.corners().map(|corner| {
      let radius = corner
        .clone()
        .to_px(&self.owner.context.sizing, width, height);
      (radius.x, radius.y)
    })
  }

  /// How far the span's fragments and outline reach past its glyph boxes.
  pub(crate) fn reach(&self) -> f32 {
    if !self.paints {
      return 0.0;
    }

    let widths = self.border.width;
    let edge = [
      self.padding.top + widths.top,
      self.padding.right + widths.right,
      self.padding.bottom + widths.bottom,
      self.padding.left + widths.left,
    ]
    .into_iter()
    .fold(0.0_f32, f32::max);

    edge + self.outline.map_or(0.0, |outline| outline.reach().max(0.0))
  }
}

impl RenderNode {
  pub(super) fn inline_decoration(&self, containing_block_width: f32) -> InlineDecoration<'_> {
    let style = &self.context.style;
    let color = style
      .background_data
      .background_color
      .resolve(self.context.current_color)
      .to_rgba8();
    let border = BorderProperties::from_context(&self.context, Size::ZERO, self.border_px());
    let outline = InlineOutline::of(&self.context);
    let has_images = style
      .background_data
      .background_image
      .as_deref()
      .is_some_and(|images| !images.is_empty());
    let paints = style.is_visible()
      && (color.0[3] != 0 || has_images || border.has_visible_sides() || outline.is_some());

    InlineDecoration {
      owner: self,
      paints,
      color,
      padding: self.padding_px(containing_block_width),
      border,
      outline,
      layer: style.paints_inline_layer(),
      direction: style.inherited_data.direction,
    }
  }
}

pub(crate) enum InlineContentKind<'c> {
  Text(Cow<'c, str>),
  Box,
}

impl VisualInlineBox {
  /// The border box inside the margin box placed by the line.
  pub(crate) fn placed_border_box(
    &self,
    node: &RenderNode,
    container: ComputedLayout,
  ) -> ComputedLayout {
    let width = container.content_box_size().width;
    let margin = node.margin_px(width);
    ComputedLayout::new(
      container.content_box_offset() + Point::new(self.x + margin.left, self.y + margin.top),
      Size::new(
        (self.width - margin.horizontal()).max(0.0),
        (self.height - margin.vertical()).max(0.0),
      ),
      node.border_px(),
      node.padding_px(width),
    )
  }
}
