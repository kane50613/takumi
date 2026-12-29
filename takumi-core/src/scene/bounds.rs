//! The pixels a box, its text and its effects can reach.

use super::stacking_context::StackingContextNode;
use crate::{
  context::ResolvedStyle,
  font_style::SizedFontStyle,
  geometry::{ComputedLayout, Point, Size, transformed_rect_extents},
  layout::{
    decoration::OutlineGeometry,
    inline::{FragmentItems, InkBox, OutlineOrder},
    tree::RenderNode,
  },
  paint_chunk::PaintChunk,
  paint_property::{EffectKind, PropertyTrees},
  painter::OwnContent,
  shadow::SizedShadow,
  style::{Affine, BlurType, SizingContext, expand_filter_bounds},
};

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

/// Bounds each effect of `properties` by what paints under it, nested effects grown by their
/// owners' filters first.
pub(super) fn set_effect_bounds(
  root: &RenderNode,
  contexts: &[StackingContextNode],
  properties: &mut PropertyTrees,
) {
  if properties.effect_count() == 0 {
    return;
  }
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
pub(super) fn filter_bounds(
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

pub(super) fn compute_node_paint_bounds(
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
pub(super) fn inline_outlines(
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

pub(super) fn merge_bounds(
  left: Option<SceneBounds>,
  right: Option<SceneBounds>,
) -> Option<SceneBounds> {
  match (left, right) {
    // Empty bounds paint nothing, so they never expand the union.
    (Some(left), Some(right)) if left.is_empty() => Some(right),
    (Some(left), Some(right)) if right.is_empty() => Some(left),
    (Some(left), Some(right)) => Some(left.union(right)),
    (Some(bounds), None) | (None, Some(bounds)) => Some(bounds),
    (None, None) => None,
  }
}
