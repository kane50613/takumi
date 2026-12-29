//! Writes the laid out tree as drawing ops, after Blink's `SVGContainerPainter`.

use std::{iter::repeat_n, mem};

use super::{
  budget::Budget,
  object::{
    Container, Fill, LayoutClip, LayoutMask, LayoutObject, Picture, PictureContent, Shape, Stroke,
  },
};
#[cfg(feature = "svg-raster")]
use crate::resources::image::SvgFilters;
use crate::{
  geometry::{PathCommand, Point, Rect},
  resources::image::{SvgFill, SvgImageData, SvgOp, SvgOpPaint, SvgStrokeStyle},
  style::{Affine, BlendMode, LineCap},
};

/// Writes ops for the objects it is handed into one list, within a budget that charges a
/// resource again each time something references it.
pub(super) struct SvgPainter<'b> {
  ops: Vec<SvgOp>,
  budget: &'b mut Budget,
  exhausted: bool,
}

impl<'b> SvgPainter<'b> {
  /// The ops that draw `root` and everything below it, none when the budget runs out.
  pub(super) fn paint(root: &Container, budget: &'b mut Budget) -> Option<Vec<SvgOp>> {
    let mut painter = Self {
      ops: Vec::new(),
      budget,
      exhausted: false,
    };

    painter.container(root, false);
    (!painter.exhausted).then_some(painter.ops)
  }

  /// The ops `fill` writes into a fresh list: a mask, a clip mask or a pattern tile.
  fn nested(&mut self, fill: impl FnOnce(&mut Self)) -> Vec<SvgOp> {
    let outer = mem::take(&mut self.ops);

    fill(self);
    mem::replace(&mut self.ops, outer)
  }

  /// Appends an op, charging the budget for it and the path it carries.
  fn push(&mut self, op: SvgOp) {
    let weight = match &op {
      SvgOp::PushClip { path, .. } => 1 + path.len(),
      SvgOp::Draw {
        path, fill, stroke, ..
      } => {
        let dashes = stroke
          .as_ref()
          .and_then(|stroke| stroke.dash.as_ref())
          .map_or(0, |(dashes, _)| dashes.len());

        let paints = [
          fill.as_ref().map(|fill| &fill.paint),
          stroke.as_ref().map(|stroke| &stroke.paint),
        ];
        let stops: usize = paints.into_iter().flatten().map(stop_count).sum();

        1 + path.len() + dashes + stops
      }
      SvgOp::Image {
        data: SvgImageData::Bitmap(buffer),
        ..
      } => 1 + buffer.data().len() / 64,
      _ => 1,
    };

    if self.exhausted || !self.budget.spend_painted(weight) {
      self.exhausted = true;
      return;
    }

    self.ops.push(op);
  }

  fn push_clip(&mut self, path: Vec<PathCommand>, evenodd: bool) -> Option<Rect<f32>> {
    let bounds = PathCommand::normalize(&path).map(|path| path.bounds);

    self.push(SvgOp::PushClip {
      path,
      evenodd,
      bounds,
    });
    bounds
  }

  /// Each container closes its own effects. Only descendants of an isolated layer need bounds.
  fn container(&mut self, container: &Container, bounded: bool) -> ScopeBounds {
    if self.exhausted {
      return ScopeBounds::Empty;
    }
    let start = self.ops.len();
    if container.transform.to_cols_array() != Affine::IDENTITY.to_cols_array() {
      self.push(SvgOp::PushTransform(container.transform));
    }

    if let Some(clip_path) = &container.clip_path {
      self.push_clip_path(clip_path);
    }

    if let Some(mask) = &container.mask {
      let op = self.mask_op(mask);

      self.push(op);
    }

    if container.blend_mode != BlendMode::Normal {
      self.push(SvgOp::PushBlend {
        blend: container.blend_mode,
        bounds: None,
      });
    } else if container.isolate && container.opacity >= 1.0 {
      self.push(SvgOp::PushIsolation { bounds: None });
    }

    if container.opacity < 1.0 {
      self.push(SvgOp::PushOpacity {
        opacity: container.opacity,
        bounds: None,
      });
    }

    #[cfg(feature = "svg-raster")]
    if !container.filters.is_empty() {
      self.push(SvgOp::PushFilter(SvgFilters::new(
        container.filters.clone(),
      )));
    }

    let end = self.ops.len();
    let track = bounded
      || container.blend_mode != BlendMode::Normal
      || container.opacity < 1.0
      || container.isolate;
    let mut bounds = ScopeBounds::Empty;
    for child in &container.children {
      if self.exhausted {
        return ScopeBounds::Empty;
      }
      let child = match child {
        LayoutObject::Container(group) => self.container(group, track),
        LayoutObject::Shape(shape) => self.shape(shape, track),
        LayoutObject::Picture(picture) => self.picture(picture, track),
      };
      bounds = bounds.union(child);
    }
    if track {
      for op in self.ops[start..end].iter_mut().rev() {
        match op {
          SvgOp::PushTransform(transform) => bounds = bounds.transformed(*transform),
          SvgOp::PushClip { bounds: clip, .. } => bounds = bounds.clipped(*clip),
          SvgOp::PushBlend { bounds: layer, .. }
          | SvgOp::PushOpacity { bounds: layer, .. }
          | SvgOp::PushIsolation { bounds: layer } => *layer = bounds.rect(),
          SvgOp::PushMask { .. } | SvgOp::PushFilter(_) => bounds = ScopeBounds::Unknown,
          SvgOp::Draw { .. } | SvgOp::Image { .. } | SvgOp::Pop => {}
        }
      }
    }
    self.pop(end - start);
    bounds
  }

  /// Closes the innermost `count` open layers.
  fn pop(&mut self, count: usize) {
    for op in repeat_n(SvgOp::Pop, count) {
      self.push(op);
    }
  }

  fn shape(&mut self, shape: &Shape, track: bool) -> ScopeBounds {
    if !shape.visible || shape.commands.is_empty() {
      return ScopeBounds::Empty;
    }
    let fill = shape.fill.as_ref().map(|fill| self.fill(fill));
    let stroke = shape.stroke.as_ref().map(|stroke| self.stroke(stroke));
    let mut draw = |fill: Option<SvgFill>, stroke: Option<SvgStrokeStyle>| {
      if fill.is_none() && stroke.is_none() {
        return ScopeBounds::Empty;
      }
      let bounds = if track {
        draw_bounds(&shape.commands, stroke.as_ref())
      } else {
        ScopeBounds::Empty
      };
      self.push(SvgOp::Draw {
        path: shape.commands.clone(),
        fill,
        stroke,
        anti_alias: shape.anti_alias,
        rect: shape.rectangle,
      });
      bounds
    };
    if shape.stroke_first {
      draw(None, stroke).union(draw(fill, None))
    } else {
      draw(fill, stroke)
    }
  }

  fn picture(&mut self, picture: &Picture, track: bool) -> ScopeBounds {
    if !picture.visible {
      return ScopeBounds::Empty;
    }
    match &picture.content {
      PictureContent::Svg(document) => {
        let path = PathCommand::rectangle(0.0, 0.0, document.width, document.height);
        let clip = self.push_clip(path, false);
        let bounds = self.container(&document.root, track);
        self.push(SvgOp::Pop);
        bounds.clipped(clip)
      }
      PictureContent::Bitmap(Some(data)) => {
        self.push(SvgOp::Image {
          data: SvgImageData::clone(data),
          width: picture.width,
          height: picture.height,
          rendering: picture.rendering,
        });
        Rect::positive_from_xywh(0.0, 0.0, picture.width, picture.height)
          .map_or(ScopeBounds::Empty, ScopeBounds::Known)
      }
      PictureContent::Bitmap(None) => ScopeBounds::Empty,
    }
  }

  fn fill(&mut self, fill: &Fill) -> SvgFill {
    SvgFill {
      paint: fill.paint.to_op(|root| {
        self.nested(|tile| {
          tile.container(root, false);
        })
      }),
      opacity: fill.opacity,
      evenodd: fill.evenodd,
    }
  }

  fn stroke(&mut self, stroke: &Stroke) -> SvgStrokeStyle {
    SvgStrokeStyle {
      paint: stroke.paint.to_op(|root| {
        self.nested(|tile| {
          tile.container(root, false);
        })
      }),
      opacity: stroke.opacity,
      width: stroke.width,
      miter_limit: stroke.miter_limit,
      cap: stroke.cap,
      join: stroke.join,
      dash: stroke.dash.as_deref().cloned(),
    }
  }

  fn push_clip_path(&mut self, clip_path: &LayoutClip) {
    let mut rule = None;
    if clip_path.root.simple_clip(&mut rule) {
      self.push_simple_clips(clip_path, rule.unwrap_or(false));
    } else {
      let op = self.complex_clip_op(clip_path);
      self.push(op);
    }
  }

  fn push_simple_clips(&mut self, clip_path: &LayoutClip, evenodd: bool) {
    if let Some(nested) = &clip_path.clip_path {
      self.push_simple_clips(nested, evenodd);
    }
    let mut commands = Vec::new();

    clip_path
      .root
      .extend_clip_commands(clip_path.transform, &mut commands);

    if commands.is_empty() {
      // A clip path with only hidden children still hides everything.
      commands.push(PathCommand::MoveTo(Point::ZERO));
      commands.push(PathCommand::LineTo(Point::ZERO));
    }

    self.push_clip(commands, evenodd);
  }

  fn complex_clip_op(&mut self, clip_path: &LayoutClip) -> SvgOp {
    let ops = self.nested(|mask| {
      if let Some(nested) = &clip_path.clip_path {
        let op = mask.complex_clip_op(nested);

        mask.push(op);
      }

      if clip_path.transform.to_cols_array() != Affine::IDENTITY.to_cols_array() {
        mask.push(SvgOp::PushTransform(clip_path.transform));
      }

      let pop_count = mask.ops.len();
      mask.container(&clip_path.root, false);
      mask.pop(pop_count);
    });

    SvgOp::PushMask {
      ops,
      luminance: false,
    }
  }

  fn mask_op(&mut self, mask: &LayoutMask) -> SvgOp {
    let ops = self.nested(|painter| {
      if let Some(nested) = &mask.mask {
        let op = painter.mask_op(nested);

        painter.push(op);
      }

      painter.push_clip(
        PathCommand::rectangle(
          mask.rect.left,
          mask.rect.top,
          mask.rect.width(),
          mask.rect.height(),
        ),
        false,
      );

      let pop_count = painter.ops.len();
      painter.container(&mask.root, false);
      painter.pop(pop_count);
    });

    SvgOp::PushMask {
      ops,
      luminance: mask.luminance,
    }
  }
}

#[derive(Clone, Copy)]
enum ScopeBounds {
  Empty,
  Known(Rect<f32>),
  Unknown,
}

impl ScopeBounds {
  fn union(self, other: Self) -> Self {
    match (self, other) {
      (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
      (Self::Empty, bounds) | (bounds, Self::Empty) => bounds,
      (Self::Known(first), Self::Known(second)) => Self::Known(first.union(&second)),
    }
  }

  fn transformed(self, transform: Affine) -> Self {
    match self {
      Self::Empty => Self::Empty,
      Self::Known(bounds) => bounds
        .transformed(transform)
        .map_or(Self::Unknown, Self::Known),
      Self::Unknown => Self::Unknown,
    }
  }

  fn clipped(self, clip: Option<Rect<f32>>) -> Self {
    match (self, clip) {
      (Self::Known(bounds), Some(clip)) => Rect::from_ltrb(
        bounds.left.max(clip.left),
        bounds.top.max(clip.top),
        bounds.right.min(clip.right),
        bounds.bottom.min(clip.bottom),
      )
      .filter(Rect::has_area)
      .map_or(Self::Empty, Self::Known),
      (Self::Empty, _) => Self::Empty,
      (_, None) => Self::Unknown,
      (Self::Unknown, _) => Self::Unknown,
    }
  }

  fn rect(self) -> Option<Rect<f32>> {
    match self {
      Self::Known(bounds) => Some(bounds),
      Self::Empty | Self::Unknown => None,
    }
  }
}

fn draw_bounds(path: &[PathCommand], stroke: Option<&SvgStrokeStyle>) -> ScopeBounds {
  let Some(path) = PathCommand::normalize(path) else {
    return ScopeBounds::Empty;
  };
  let bounds = if let Some(stroke) = stroke {
    let cap_reach = match stroke.cap {
      LineCap::Square => std::f32::consts::SQRT_2,
      LineCap::Butt | LineCap::Round => 1.0,
    };
    let reach = stroke.width * stroke.miter_limit.max(cap_reach) * 0.5;

    Rect::from_ltrb(
      path.control_bounds.left - reach,
      path.control_bounds.top - reach,
      path.control_bounds.right + reach,
      path.control_bounds.bottom + reach,
    )
  } else {
    Some(path.bounds)
  };

  bounds.map_or(ScopeBounds::Unknown, ScopeBounds::Known)
}

/// How many gradient stops `paint` copies into its op.
fn stop_count(paint: &SvgOpPaint) -> usize {
  match paint {
    SvgOpPaint::Linear { gradient, .. } | SvgOpPaint::Radial { gradient, .. } => {
      gradient.stops.len()
    }
    SvgOpPaint::Color(_) | SvgOpPaint::Pattern { .. } => 0,
  }
}

impl Container {
  /// A single even-odd shape or any number of nonzero fills can share one clip.
  fn simple_clip(&self, rule: &mut Option<bool>) -> bool {
    self.children.iter().all(|child| match child {
      LayoutObject::Container(child) => child.clip_path.is_none() && child.simple_clip(rule),
      LayoutObject::Shape(shape) => shape.fill.as_ref().is_none_or(|fill| {
        rule
          .replace(fill.evenodd)
          .is_none_or(|previous| !previous && !fill.evenodd)
      }),
      LayoutObject::Picture(_) => true,
    })
  }

  fn extend_clip_commands(&self, transform: Affine, commands: &mut Vec<PathCommand>) {
    for child in &self.children {
      match child {
        LayoutObject::Shape(shape) => {
          if shape.visible {
            commands.extend(
              shape
                .commands
                .iter()
                .map(|command| command.transformed(transform)),
            );
          }
        }
        LayoutObject::Container(child) => {
          child.extend_clip_commands(transform * child.transform, commands);
        }
        LayoutObject::Picture(_) => {}
      }
    }
  }
}
