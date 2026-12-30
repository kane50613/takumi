//! `use` instances, `symbol` viewports, and nested `svg` elements, after Blink's
//! `SVGUseElement::BuildShadowTree` and `LayoutSVGViewportContainer`.

use cssparser::Parser;

use super::{Bounds, Scope, Styled, SvgLayout, paint::ContextElement};
use crate::{
  geometry::{Rect, Size},
  style::{Affine, Length, Overflow, ParseMode},
  svg::{element::SvgElementKind, length::LengthAxis},
};

impl SvgLayout<'_> {
  /// The element a `use` instantiates, none when it names nothing drawable or would contain
  /// itself. Where several elements share an `id` the first one counts.
  fn use_target(&self, use_index: usize) -> Option<usize> {
    let elements = &self.document.elements;
    let named = |index| self.href_ids(index).map(|ids| ids.first);
    let target = named(use_index)?;
    // None of the target's descendants may be a `use` of this one or of the target.
    let recurses = |index: usize| {
      elements[index].kind == SvgElementKind::Use
        && named(index).is_some_and(|inner| inner == use_index || inner == target)
    };

    (target != use_index
      && elements[target].kind.is_instantiable()
      && !(target + 1..elements[target].end).any(recurses))
    .then_some(target)
  }

  pub(super) fn convert_use(&mut self, styled: &Styled, scope: &Scope) -> Bounds {
    let target = self.use_target(styled.index)?;

    // A `symbol` is not drawn in a clip path, which saves making a clip path for its viewport.
    if scope.in_clip_path && self.document.elements[target].kind == SvgElementKind::Symbol {
      return None;
    }

    self
      .guarded(styled.index, |layout| {
        layout.expand_use(styled, target, scope)
      })
      .flatten()
  }

  fn expand_use(&mut self, styled: &Styled, target: usize, scope: &Scope) -> Bounds {
    let geometry = &styled.style().svg_geometry_data;
    let transform = self.resolve_transform(styled, scope)
      * Affine::translation(
        self.px(styled, scope, &geometry.x, LengthAxis::X),
        self.px(styled, scope, &geometry.y, LengthAxis::Y),
      );
    let kind = self.document.elements[target].kind;
    let fill = self.resolve_fill(styled, true, scope);
    let stroke = self.resolve_stroke(styled, true, scope);
    let mut element = ContextElement {
      to_canvas: scope.to_canvas * transform,
      // Most instances of one target are as large as the last.
      object_box: self.use_boxes.get(&target).copied(),
    };
    let start = self.ops.len();
    let awaits = std::mem::take(&mut self.awaits_use_box);

    loop {
      let paints = (
        fill.clone().map(|mut fill| {
          fill.paint = fill.paint.within_use(element);
          fill
        }),
        stroke.clone().map(|mut stroke| {
          stroke.paint = stroke.paint.within_use(element);
          stroke
        }),
      );
      let use_scope = Scope {
        context_paints: Some(&paints),
        ..*scope
      };
      let use_size = if kind == SvgElementKind::Svg {
        self.use_size(styled, scope)
      } else {
        scope.use_size
      };
      let mut object_box = None;
      let bounds = self.group(styled, &use_scope, transform, |layout, scope| {
        object_box = if kind == SvgElementKind::Symbol {
          layout.convert_symbol(styled, target, scope)
        } else {
          layout.convert_element(target, &styled.context, &Scope { use_size, ..*scope })
        };
        object_box
      });
      let settled = match element.object_box {
        Some(expected) => expected == object_box,
        None => !self.awaits_use_box,
      };

      // Content that paints in units of the box of this `use` is laid out again now it is known.
      if settled {
        self.awaits_use_box |= awaits;
        return bounds;
      }

      element.object_box = Some(object_box);
      self.use_boxes.insert(target, object_box);
      self.awaits_use_box = false;
      self.ops.truncate(start);
    }
  }

  /// The `width` and `height` a `use` sets for the `svg` or `symbol` it references.
  fn use_size(&self, styled: &Styled, scope: &Scope) -> (Option<f32>, Option<f32>) {
    let side = |name, axis| {
      self
        .attribute(styled.index, name)
        .map(|_| self.attribute_px(styled, scope, name, axis, Length::Percentage(100.0)))
    };

    (side("width", LengthAxis::X), side("height", LengthAxis::Y))
  }

  fn convert_symbol(&mut self, styled: &Styled, target: usize, scope: &Scope) -> Bounds {
    let symbol = self.styled(target, &styled.context);
    let (width, height) = self.use_size(styled, scope);
    let view = scope.view_box;
    let size = Size::new(
      width.unwrap_or(view.width()),
      height.unwrap_or(view.height()),
    );
    let inner = Scope {
      view_box: Rect::positive_from_xywh(view.left, view.top, size.width, size.height)
        .unwrap_or(view),
      ..*scope
    };
    let (clip, placement) = self.viewport(&symbol, (0.0, 0.0), size, true);

    // The viewport clips before the symbol's viewBox transform.
    self.layer(Affine::IDENTITY, clip, &inner, |layout, scope| {
      layout.group(&symbol, scope, placement, |layout, scope| {
        layout.convert_children(target, &symbol.context, scope)
      })
    })
  }

  /// A nested `svg`: a viewport with its own coordinate system, clipped to its bounds. No CSS
  /// property moves or sizes one, only its attributes and the `use` that instantiates it.
  pub(super) fn convert_nested_svg(&mut self, styled: &Styled, scope: &Scope) -> Bounds {
    let transform = self.resolve_transform(styled, scope);
    let origin = (
      self.attribute_px(styled, scope, "x", LengthAxis::X, Length::zero()),
      self.attribute_px(styled, scope, "y", LengthAxis::Y, Length::zero()),
    );
    let own = |name, axis| {
      self
        .svg_length_attribute(styled, name)
        .map(|length| self.px(styled, scope, &length, axis))
    };
    let (own_width, own_height) = (own("width", LengthAxis::X), own("height", LengthAxis::Y));
    // One with only a `viewBox` has no rectangle to clip to, unless a `use` sizes it.
    let sized = scope.use_size != (None, None) || (own_width.is_some() && own_height.is_some());
    let size = Size::new(
      (scope.use_size.0.or(own_width)).unwrap_or(scope.view_box.width()),
      (scope.use_size.1.or(own_height)).unwrap_or(scope.view_box.height()),
    );
    // The viewport of the content is the box the `viewBox` names, or else the rectangle itself.
    let inner = Scope {
      view_box: match self.view_box(styled.index) {
        Some((view_box, _)) => view_box.rect(),
        None => Rect::positive_from_xywh(origin.0, origin.1, size.width, size.height),
      }
      .unwrap_or(scope.view_box),
      ..*scope
    };
    let (clip, placement) = self.viewport(styled, origin, size, sized);
    let (outer, placement) = match clip {
      Some(_) => (transform, placement),
      None => (Affine::IDENTITY, transform * placement),
    };

    self.layer(outer, clip, &inner, |layout, scope| {
      layout.group(styled, scope, placement, |layout, scope| {
        layout.convert_children(styled.index, &styled.context, scope)
      })
    })
  }

  /// Where a viewport clips, none where its overflow is visible or it is not `sized`, and the
  /// transform that places the `viewBox` of `content` in it.
  fn viewport(
    &self,
    content: &Styled,
    (x, y): (f32, f32),
    size: Size<f32>,
    sized: bool,
  ) -> (Bounds, Affine) {
    let clips = sized && content.style().base_data.overflow_x != Overflow::Visible;
    let rect = Rect::positive_from_xywh(x, y, size.width, size.height);
    let mut placement = Affine::translation(x, y);

    if let Some((view_box, aspect)) = self.view_box(content.index)
      && rect.is_some()
    {
      placement *= view_box.to_transform(aspect, size);
    }

    (rect.filter(|_| clips), placement)
  }

  /// The `width` or `height` attribute of an `svg` inside another, a negative one counting as
  /// unset, as Blink's `LayoutSVGViewportContainer` reads it.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/svg/layout_svg_viewport_container.cc>
  fn svg_length_attribute(&self, styled: &Styled, name: &str) -> Option<Length> {
    let mut parser = Parser::new(self.attribute(styled.index, name)?);

    Length::from_css_non_negative(&mut ParseMode::SvgAttribute.parser(&mut parser))
      .ok()
      .filter(|length| *length != Length::Auto)
  }
}
