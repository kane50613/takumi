//! Inline items flattened from a render subtree: text, spacers and boxes.

use std::borrow::Cow;

use super::{
  metrics::{InlineBoxKind, VisualInlineBox},
  outline::InlineOutline,
};
use crate::{
  geometry::{ComputedLayout, Point, Rect, Size},
  layout::{
    border::BorderProperties,
    tree::{BoxFlags, BoxRef, LayoutBox},
  },
  style::{Color, Direction, Float, Length, SpacePair},
};

impl LayoutBox {
  /// Whether it is an atomic inline, a float, an outside marker, or a block-in-inline.
  pub(crate) fn is_inline_content_box(&self) -> bool {
    self.participates_as_inline_box() || self.flags.contains(BoxFlags::BLOCK_IN_INLINE)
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

/// The inline box a `display: inline` span opens: what its line fragments paint and how far it
/// grows the lines it is open on, resolved from its computed style.
pub(crate) struct InlineDecoration<'c> {
  /// The span, whose fragments also bound the out-of-flow boxes it contains.
  pub(crate) owner: BoxRef<'c>,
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
        .used_px(self.owner.context.zoom(), width, height);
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

impl<'c> BoxRef<'c> {
  pub(super) fn inline_decoration(self, containing_block_width: f32) -> InlineDecoration<'c> {
    let style = &self.context.style;
    let color = style
      .background_data
      .background_color
      .resolve(self.context.current_color())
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
    node: BoxRef<'_>,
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
