//! `use` instances, `symbol` viewports, and nested `svg` elements, after Blink's
//! `SVGUseElement::BuildShadowTree` and `LayoutSVGViewportContainer`.

use std::rc::Rc;

use cssparser::Parser;

use super::{
  Scope, Styled, SvgLayout,
  object::{Container, ContextSource, LayoutClip},
  view_box::PreserveAspectRatio,
};
use crate::{
  geometry::{Rect, Size},
  resources::svg_size::ViewBox,
  style::{Affine, Length, Overflow, ParseMode},
  svg::{element::SvgElementKind, length::LengthAxis},
};

impl SvgLayout<'_> {
  /// The element a `use` instantiates, none when it names nothing drawable or would contain
  /// itself.
  fn use_target(&self, use_index: usize) -> Option<usize> {
    let target = self.first_id_target(use_index)?;

    if target == use_index
      || matches!(
        self.document.elements[target].kind,
        SvgElementKind::Unknown
          | SvgElementKind::Style
          | SvgElementKind::ForeignObject
          | SvgElementKind::CharacterData
      )
      || self.active.contains(&use_index)
    {
      return None;
    }

    // None of the target's descendants may be a `use` of this one or of the target.
    for descendant in target + 1..self.document.elements[target].end {
      if self.document.elements[descendant].kind == SvgElementKind::Use
        && let Some(inner) = self.first_id_target(descendant)
        && (inner == use_index || inner == target)
      {
        return None;
      }
    }

    Some(target)
  }

  /// The element an `href` names, where several elements share an `id` the first one counts.
  fn first_id_target(&self, index: usize) -> Option<usize> {
    let fragment = self.attribute(index, "href")?.trim().strip_prefix('#')?;

    self.document.ids.get(fragment).map(|id| id.first)
  }

  pub(super) fn convert_use(&mut self, styled: &Styled, scope: &Scope, parent: &mut Container) {
    let Some(target) = self.use_target(styled.index) else {
      return;
    };

    // A `symbol` is not drawn in a clip path, which saves making a clip path for its viewport.
    if scope.in_clip_path && self.document.elements[target].kind == SvgElementKind::Symbol {
      return;
    }

    self.active.push(styled.index);
    self.deeper(|layout| layout.expand_use(styled, target, scope, parent));
    self.active.pop();
  }

  fn expand_use(&mut self, styled: &Styled, target: usize, scope: &Scope, parent: &mut Container) {
    let mut use_scope = scope.clone();
    let fill = self.resolve_fill(styled, true, scope).map(|mut fill| {
      fill.context = Some(ContextSource::UseNode);
      fill
    });
    let stroke = self.resolve_stroke(styled, true, scope).map(|mut stroke| {
      stroke.context = Some(ContextSource::UseNode);
      stroke
    });

    use_scope.context_paints = Some((fill, stroke));

    let transform = self.resolve_transform(styled, scope);
    let geometry = &styled.style().svg_geometry_data;
    let x = self.px(styled, scope, &geometry.x, LengthAxis::X);
    let y = self.px(styled, scope, &geometry.y, LengthAxis::Y);
    let mut placement = Affine::translation(x, y);
    let kind = self.document.elements[target].kind;

    if matches!(kind, SvgElementKind::Symbol | SvgElementKind::Svg) {
      let dimension = |name, axis| {
        self
          .has_attribute(styled.index, name)
          .then(|| self.attribute_px(styled, scope, name, axis, Length::Percentage(100.)))
      };
      let width = dimension("width", LengthAxis::X);
      let height = dimension("height", LengthAxis::Y);

      if kind == SvgElementKind::Symbol {
        let symbol = self.styled(target, &styled.context);
        let view = scope.view_box;
        use_scope.view_box = Rect::positive_from_xywh(
          view.left,
          view.top,
          width.unwrap_or(view.width()),
          height.unwrap_or(view.height()),
        )
        .unwrap_or(view);
        if let Some(mapping) = self.view_box_transform(styled, &symbol, scope) {
          placement *= mapping;
        }

        // The viewport clips before the symbol's viewBox transform.
        let mut clip = match self.clip_rect(styled, &symbol, scope) {
          Some(rect) => {
            let Some(clip) = self.clip_container(transform, rect, parent) else {
              return;
            };
            Some(clip)
          }
          None => {
            placement = transform * placement;
            None
          }
        };
        let Some(mut group) = self.convert_group(
          styled,
          &use_scope,
          true,
          clip.as_mut().unwrap_or(parent),
          |layout, group| {
            layout.convert_use_content(&symbol, placement, &use_scope, group);
          },
        ) else {
          return;
        };
        group.transform = Affine::IDENTITY;
        if let Some(mut clipped) = clip {
          clipped.push_group(group);
          clipped.finish();
          group = clipped;
        }
        group.settle_use_paints();
        parent.push_group(group);
        return;
      }
      use_scope.use_size = (width, height);
    }

    let group = self.convert_use_group(
      styled,
      transform * placement,
      &use_scope,
      parent,
      |layout, group| {
        layout.convert_element(target, &styled.context, &use_scope, group);
      },
    );

    if let Some(mut group) = group {
      group.settle_use_paints();
      parent.push_group(group);
    }
  }

  /// The group a `use` makes with `transform`, filled by `fill`. Its transform replaces the one
  /// the element would have had, the way an instance sits under the `use` element's own.
  fn convert_use_group(
    &mut self,
    styled: &Styled,
    transform: Affine,
    scope: &Scope,
    parent: &mut Container,
    fill: impl FnOnce(&mut Self, &mut Container),
  ) -> Option<Container> {
    let parent_abs_transform = parent.abs_transform;
    let required = transform.to_cols_array() != Affine::IDENTITY.to_cols_array();

    self.convert_group(styled, scope, required, parent, |layout, group| {
      group.transform = transform;
      group.abs_transform = parent_abs_transform * transform;
      fill(layout, group);
    })
  }

  /// Lays out the children of `source`, in a group made from `source` that carries `transform`,
  /// into `parent`.
  fn convert_use_content(
    &mut self,
    source: &Styled,
    transform: Affine,
    scope: &Scope,
    parent: &mut Container,
  ) {
    let group = self.convert_use_group(source, transform, scope, parent, |layout, group| {
      layout.convert_children(source.index, &source.context, scope, group);
    });

    if let Some(group) = group {
      parent.push_group(group);
    }
  }

  /// A nested `svg`: a viewport with its own coordinate system, clipped to its bounds.
  pub(super) fn convert_nested_svg(
    &mut self,
    styled: &Styled,
    scope: &Scope,
    parent: &mut Container,
  ) {
    // The original transform is needed to set up the clip path.
    let mut original_transform = self.resolve_transform(styled, scope);
    let (x, y) = self.viewport_origin(styled, scope);
    let mut new_transform = Affine::translation(x, y);

    if let Some(transform) = self.view_box_transform(styled, styled, scope) {
      new_transform *= transform;
    }

    // The nested viewport is the box the `viewBox` names, or else the `svg`'s own rectangle.
    let mut inner_scope = scope.clone();

    inner_scope.view_box = match self
      .attribute(styled.index, "viewBox")
      .and_then(ViewBox::parse)
    {
      Some(view_box) => {
        Rect::positive_from_xywh(view_box.x, view_box.y, view_box.width, view_box.height)
          .unwrap_or(scope.view_box)
      }
      None => {
        let (mut width, mut height) = self.viewport_size(styled, scope);

        // A `use` that sizes the `svg` overrides the size the `svg` has.
        width = scope.use_size.0.unwrap_or(width);
        height = scope.use_size.1.unwrap_or(height);

        Rect::positive_from_xywh(x, y, width, height).unwrap_or(scope.view_box)
      }
    };

    if let Some(clip_rect) = self.clip_rect(styled, styled, scope) {
      let Some(mut clipped) = self.clip_container(original_transform, clip_rect, parent) else {
        return;
      };

      clipped.abs_transform = parent.abs_transform * original_transform;
      self.convert_use_content(styled, new_transform, &inner_scope, &mut clipped);
      clipped.finish();
      parent.push_group(clipped);
    } else {
      original_transform *= new_transform;
      self.convert_use_content(styled, original_transform, &inner_scope, parent);
    }
  }

  /// A container that clips its content to `rect`, which a viewport needs, as a clip path on the
  /// element itself would be moved by the element's transform.
  fn clip_container(
    &self,
    transform: Affine,
    rect: Rect<f32>,
    parent: &Container,
  ) -> Option<Container> {
    let mut container = Container::new(parent.abs_transform);

    container.transform = transform;
    container.clip_path = Some(Rc::new(LayoutClip {
      transform: Affine::IDENTITY,
      clip_path: None,
      root: Container::filled_rectangle(rect)?,
    }));
    Some(container)
  }

  /// Where a viewport clips: its rectangle, unless its overflow is visible or it has no size.
  fn clip_rect(&self, viewport: &Styled, content: &Styled, scope: &Scope) -> Option<Rect<f32>> {
    // There is no need to clip content with visible overflow.
    if content.style().base_data.overflow_x == Overflow::Visible {
      return None;
    }

    // A nested `svg` with only a `viewBox` has no rectangle to clip to, unless a `use` sizes it.
    if viewport.kind == SvgElementKind::Svg
      && scope.use_size == (None, None)
      && (self.svg_length_attribute(viewport, "width").is_none()
        || self.svg_length_attribute(viewport, "height").is_none())
    {
      return None;
    }

    let (x, y) = self.viewport_origin(viewport, scope);
    let (mut width, mut height) = self.viewport_size(viewport, scope);

    if viewport.kind == SvgElementKind::Svg {
      width = scope.use_size.0.unwrap_or(width);
      height = scope.use_size.1.unwrap_or(height);
    }

    if !(width > 0.0 && width.is_finite() && height > 0.0 && height.is_finite()) {
      return None;
    }

    Rect::positive_from_xywh(x, y, width, height)
  }

  /// The width and height of a `use` or `svg`, a hundred percent of the viewport where unset.
  fn viewport_size(&self, styled: &Styled, scope: &Scope) -> (f32, f32) {
    let size = |name, axis| {
      let hundred_percent = Length::Percentage(100.0);

      if styled.kind == SvgElementKind::Svg {
        let length = self
          .svg_length_attribute(styled, name)
          .unwrap_or(hundred_percent);

        return self.px(styled, scope, &length, axis);
      }

      self.attribute_px(styled, scope, name, axis, hundred_percent)
    };

    (size("width", LengthAxis::X), size("height", LengthAxis::Y))
  }

  /// The `width` or `height` attribute of an `svg` inside another. No CSS property sizes one:
  /// Blink's `LayoutSVGViewportContainer` reads the attribute, a negative one counting as unset.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/svg/layout_svg_viewport_container.cc>
  fn svg_length_attribute(&self, styled: &Styled, name: &str) -> Option<Length> {
    let mut parser = Parser::new(self.attribute(styled.index, name)?);

    Length::from_css_non_negative(&mut ParseMode::SvgAttribute.parser(&mut parser))
      .ok()
      .filter(|length| *length != Length::Auto)
  }

  /// The corner of a viewport: the `x` and `y` attributes of an `svg`, which no CSS property moves
  /// either, and the properties of any other element.
  fn viewport_origin(&self, styled: &Styled, scope: &Scope) -> (f32, f32) {
    if styled.kind == SvgElementKind::Svg {
      let zero = Length::Px(0.0);

      return (
        self.attribute_px(styled, scope, "x", LengthAxis::X, zero.clone()),
        self.attribute_px(styled, scope, "y", LengthAxis::Y, zero),
      );
    }

    let geometry = &styled.style().svg_geometry_data;

    (
      self.px(styled, scope, &geometry.x, LengthAxis::X),
      self.px(styled, scope, &geometry.y, LengthAxis::Y),
    )
  }

  /// The transform that fits the `viewBox` of `linked` to the size of the viewport `node` makes.
  fn view_box_transform(&self, node: &Styled, linked: &Styled, scope: &Scope) -> Option<Affine> {
    let (mut width, mut height) = self.viewport_size(node, scope);

    if node.kind == SvgElementKind::Svg {
      width = scope.use_size.0.unwrap_or(width);
      height = scope.use_size.1.unwrap_or(height);
    }

    if !(width > 0.0 && width.is_finite() && height > 0.0 && height.is_finite()) {
      return None;
    }

    let view_box = self
      .attribute(linked.index, "viewBox")
      .and_then(ViewBox::parse)?;
    let aspect = self
      .attribute(linked.index, "preserveAspectRatio")
      .and_then(PreserveAspectRatio::parse)
      .unwrap_or_default();

    Some(view_box.to_transform(aspect, Size::new(width, height)))
  }
}
