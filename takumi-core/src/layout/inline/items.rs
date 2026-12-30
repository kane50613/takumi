//! Inline items flattened from a render subtree: text, spacers and boxes.

use std::borrow::Cow;

use super::outline::InlineOutline;
use crate::{
  geometry::{Rect, Size},
  layout::{
    border::BorderProperties,
    tree::{BoxFlags, BoxRef, LayoutBox},
  },
  style::{Direction, Sides, SpacePair},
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
}

/// The inline box a `display: inline` span opens: what its line fragments paint and how far it
/// grows the lines it is open on, resolved from its computed style.
pub(crate) struct InlineDecoration<'c> {
  /// The span, whose fragments also bound the out-of-flow boxes it contains.
  pub(crate) owner: BoxRef<'c>,
  /// Whether the fragments paint, which a span kept only as a containing block does not.
  pub(crate) paints: bool,
  /// Whether it has a background color or image.
  pub(super) has_background: bool,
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
  /// Blink's `ComputedStyle::HasBorderRadius`, which looks at the horizontal radii alone.
  pub(super) fn has_border_radius(&self) -> bool {
    let style = &self.owner.context.style.surround_data;

    [
      &style.border_top_left_radius,
      &style.border_top_right_radius,
      &style.border_bottom_right_radius,
      &style.border_bottom_left_radius,
    ]
    .iter()
    .any(|corner| !corner.x.is_zero())
  }

  /// The corner radii of a fragment of `size`.
  pub(super) fn radii(&self, size: Size<f32>) -> Sides<SpacePair<f32>> {
    BorderProperties::resolve_radius_part(&self.owner.context, size)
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
    let border = BorderProperties::from_context(&self.context, Size::ZERO, self.border_px());
    let outline = InlineOutline::of(&self.context);
    let color = style
      .background_data
      .background_color
      .resolve(self.context.current_color());
    let has_background = color.to_rgba8().0[3] != 0
      || style
        .background_data
        .background_image
        .as_deref()
        .is_some_and(|images| !images.is_empty());
    let paints =
      style.is_visible() && (has_background || border.has_visible_sides() || outline.is_some());

    InlineDecoration {
      owner: self,
      paints,
      has_background,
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
