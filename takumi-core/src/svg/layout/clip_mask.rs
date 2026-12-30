//! Clip paths and masks, after Blink's `LayoutSVGResourceClipper` and `LayoutSVGResourceMasker`.

use std::rc::Rc;

use super::{
  Bounds, Scope, SvgLayout, Units,
  ops::{OpList, clip_op, is_identity, single_path},
};
use crate::{
  geometry::{PathCommand, Point, Rect},
  resources::image::SvgOp,
  style::{Affine, BasicShape, Length, MaskType, Transforms},
  svg::element::SvgElementKind,
};

impl SvgLayout<'_> {
  /// The layers to open for the `clipPath` or `mask`, as `kind` says, that the element at `link`
  /// makes for content with `object_box`. None when it is invalid, which hides the content.
  pub(super) fn resource(
    &mut self,
    kind: SvgElementKind,
    link: usize,
    scope: &Scope,
    object_box: Bounds,
  ) -> Option<Rc<OpList>> {
    if self.document.elements[link].kind != kind {
      return None;
    }

    let key = (link, scope.view_box.to_bits());

    if let Some(layers) = self.resources.get(&key) {
      self.budget.spend_painted(layers.weight)?;
      return Some(Rc::clone(layers));
    }

    let outer = std::mem::take(&mut self.read_object_box);
    let layers = self
      .guarded(link, |layout| {
        if kind == SvgElementKind::ClipPath {
          layout.clip_layers(link, scope, object_box)
        } else {
          layout.mask_layers(link, scope, object_box)
        }
      })
      .flatten()
      .map(Rc::new);

    // A resource in units of the content's box, or chained to one, belongs to that content.
    if !self.read_object_box
      && let Some(layers) = &layers
    {
      self.resources.insert(key, Rc::clone(layers));
    }

    self.read_object_box |= outer;
    layers
  }

  fn clip_layers(&mut self, link: usize, scope: &Scope, object_box: Bounds) -> Option<OpList> {
    let styled = self.styled_in_place(link);

    // The whole clip path is ignored when its transform is invalid.
    if self
      .attribute(link, "transform")
      .is_some_and(|text| Transforms::from_svg_attribute(text).is_none())
      || self
        .authored_transform(&styled, scope)
        .is_some_and(|transform| !transform.is_renderable())
    {
      return None;
    }

    let mut transform = self.resolve_transform(&styled, scope);

    if self.units(link, "clipPathUnits", Units::UserSpaceOnUse) == Units::ObjectBoundingBox {
      self.read_object_box = true;
      transform *= object_box?.unit_square_transform();
    }

    // A linked clip path must be valid.
    let linked = match &styled.style().misc1_data.clip_path {
      Some(BasicShape::Url(resource)) => self.reference(resource),
      _ => None,
    };
    let mut layers = self.linked(SvgElementKind::ClipPath, linked, scope, object_box)?;
    let content_scope = Scope {
      in_clip_path: true,
      to_canvas: Affine::IDENTITY,
      ..*scope
    };
    let mut content =
      self.list(|layout| layout.convert_children(link, &styled.context, &content_scope))?;

    // A clip path without children is invalid.
    content.bounds?;

    layers.weight += content.weight;
    layers.ops.push(match single_path(&content.ops, transform) {
      Some((mut path, evenodd)) => {
        if path.is_empty() {
          // A clip path with only hidden children still hides everything.
          path = vec![
            PathCommand::MoveTo(Point::ZERO),
            PathCommand::LineTo(Point::ZERO),
          ];
        }

        clip_op(path, evenodd)
      }
      None => {
        if !is_identity(transform) {
          content.ops.insert(0, SvgOp::PushTransform(transform));
          content.ops.push(SvgOp::Pop);
        }

        SvgOp::PushMask {
          ops: content.ops,
          luminance: false,
        }
      }
    });
    Some(layers)
  }

  fn mask_layers(&mut self, link: usize, scope: &Scope, object_box: Bounds) -> Option<OpList> {
    let styled = self.styled_in_place(link);
    let units = self.units(link, "maskUnits", Units::ObjectBoundingBox);
    let mut content_transform = Affine::IDENTITY;
    let mut side =
      |name, percent| self.resolve_number(link, name, units, scope, Length::Percentage(percent));
    let mut rect = Rect::positive_from_xywh(
      side("x", -10.0),
      side("y", -10.0),
      side("width", 120.0),
      side("height", 120.0),
    )?;
    let mut hides = false;

    if units == Units::ObjectBoundingBox {
      self.read_object_box = true;

      match object_box {
        Some(bounds) => rect = rect.in_bounding_box(&bounds)?,
        // A zero-sized bounding box masks the whole element, as Chrome and Firefox do.
        None => hides = true,
      }
    }

    if !hides
      && self.units(link, "maskContentUnits", Units::UserSpaceOnUse) == Units::ObjectBoundingBox
    {
      self.read_object_box = true;
      content_transform = object_box?.unit_square_transform();
    }

    // A linked mask must be valid.
    let linked = self.mask_reference(styled.style()).filter(|_| !hides);
    let outer = self.linked(SvgElementKind::Mask, linked, scope, object_box)?;
    let mut mask = self.list(|layout| {
      let opened = outer.ops.len();

      layout.ops = outer.ops;
      layout.push_clip_rect(rect);

      if hides {
        layout.pop(1);
        return Some(rect);
      }

      // Blink paints the content of a mask without the context paints of the element it masks.
      let content_scope = Scope {
        context_paints: None,
        to_canvas: Affine::IDENTITY,
        ..*scope
      };
      let bounds = layout.layer(content_transform, None, &content_scope, |layout, scope| {
        layout.convert_children(link, &styled.context, scope)
      });

      layout.pop(opened + 1);
      bounds
    })?;

    // A mask without content is invalid.
    mask.bounds?;
    mask.weight += outer.weight;
    mask.ops = vec![SvgOp::PushMask {
      ops: mask.ops,
      luminance: styled.style().svg_data.mask_type != MaskType::Alpha,
    }];
    Some(mask)
  }

  /// The layers of the resource a clip path or a mask is itself clipped or masked by, empty when
  /// it names none.
  fn linked(
    &mut self,
    kind: SvgElementKind,
    link: Option<usize>,
    scope: &Scope,
    object_box: Bounds,
  ) -> Option<OpList> {
    let Some(link) = link.filter(|link| !self.active.contains(link)) else {
      return Some(OpList {
        ops: Vec::new(),
        bounds: None,
        weight: 0,
      });
    };
    let layers = self.resource(kind, link, scope, object_box)?;

    Some(OpList {
      ops: layers.ops.clone(),
      bounds: None,
      weight: layers.weight,
    })
  }
}
