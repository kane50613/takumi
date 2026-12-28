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

    painter.container(root);
    if has_bounded_layer(&painter.ops) {
      annotate_isolation_bounds(&mut painter.ops);
    }
    (!painter.exhausted).then_some(painter.ops)
  }

  /// The ops `fill` writes into a fresh list: a mask, a clip mask or a pattern tile.
  fn nested(&mut self, fill: impl FnOnce(&mut Self)) -> Vec<SvgOp> {
    let outer = mem::take(&mut self.ops);

    fill(self);
    let mut nested = mem::replace(&mut self.ops, outer);

    if has_bounded_layer(&nested) {
      annotate_isolation_bounds(&mut nested);
    }

    nested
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

  fn push_clip(&mut self, path: Vec<PathCommand>, evenodd: bool) {
    let bounds = PathCommand::normalize(&path).map(|path| path.bounds);

    self.push(SvgOp::PushClip {
      path,
      evenodd,
      bounds,
    });
  }

  fn container(&mut self, container: &Container) {
    if self.exhausted {
      return;
    }

    let mut pop_count = 0;

    if container.transform.to_cols_array() != Affine::IDENTITY.to_cols_array() {
      self.push(SvgOp::PushTransform(container.transform));
      pop_count += 1;
    }

    if let Some(clip_path) = &container.clip_path {
      pop_count += self.push_clip_path(clip_path);
    }

    if let Some(mask) = &container.mask {
      let op = self.mask_op(mask);

      self.push(op);
      pop_count += 1;
    }

    if container.blend_mode != BlendMode::Normal {
      self.push(SvgOp::PushBlend {
        blend: container.blend_mode,
        bounds: None,
      });
      pop_count += 1;
    } else if container.isolate && container.opacity >= 1.0 {
      self.push(SvgOp::PushIsolation { bounds: None });
      pop_count += 1;
    }

    if container.opacity < 1.0 {
      self.push(SvgOp::PushOpacity {
        opacity: container.opacity,
        bounds: None,
      });
      pop_count += 1;
    }

    #[cfg(feature = "svg-raster")]
    if !container.filters.is_empty() {
      self.push(SvgOp::PushFilter(SvgFilters::new(
        container.filters.clone(),
      )));
      pop_count += 1;
    }

    for child in &container.children {
      self.object(child);
    }

    self.pop(pop_count);
  }

  /// Closes the innermost `count` open layers.
  fn pop(&mut self, count: usize) {
    for op in repeat_n(SvgOp::Pop, count) {
      self.push(op);
    }
  }

  fn object(&mut self, object: &LayoutObject) {
    match object {
      LayoutObject::Container(container) => self.container(container),
      LayoutObject::Shape(shape) => self.shape(shape),
      LayoutObject::Picture(picture) => self.picture(picture),
    }
  }

  fn shape(&mut self, shape: &Shape) {
    if !shape.visible || shape.commands.is_empty() {
      return;
    }

    let fill = shape.fill.as_ref().map(|fill| self.fill(fill));
    let stroke = shape.stroke.as_ref().map(|stroke| self.stroke(stroke));

    if fill.is_none() && stroke.is_none() {
      return;
    }

    let anti_alias = shape.anti_alias;

    if shape.stroke_first {
      if let Some(stroke) = stroke {
        self.push(SvgOp::Draw {
          path: shape.commands.clone(),
          fill: None,
          stroke: Some(stroke),
          anti_alias,
          rect: shape.rectangle,
        });
      }

      if let Some(fill) = fill {
        self.push(SvgOp::Draw {
          path: shape.commands.clone(),
          fill: Some(fill),
          stroke: None,
          anti_alias,
          rect: shape.rectangle,
        });
      }
    } else {
      self.push(SvgOp::Draw {
        path: shape.commands.clone(),
        fill,
        stroke,
        anti_alias,
        rect: shape.rectangle,
      });
    }
  }

  fn picture(&mut self, picture: &Picture) {
    if !picture.visible {
      return;
    }

    match &picture.content {
      PictureContent::Svg(document) => {
        self.push_clip(
          PathCommand::rectangle(0.0, 0.0, document.width, document.height),
          false,
        );
        self.container(&document.root);
        self.push(SvgOp::Pop);
      }
      PictureContent::Bitmap(data) => {
        if let Some(data) = data {
          self.push(SvgOp::Image {
            data: SvgImageData::clone(data),
            width: picture.width,
            height: picture.height,
            rendering: picture.rendering,
          });
        }
      }
    }
  }

  fn fill(&mut self, fill: &Fill) -> SvgFill {
    SvgFill {
      paint: fill
        .paint
        .to_op(|root| self.nested(|tile| tile.container(root))),
      opacity: fill.opacity,
      evenodd: fill.evenodd,
    }
  }

  fn stroke(&mut self, stroke: &Stroke) -> SvgStrokeStyle {
    SvgStrokeStyle {
      paint: stroke
        .paint
        .to_op(|root| self.nested(|tile| tile.container(root))),
      opacity: stroke.opacity,
      width: stroke.width,
      miter_limit: stroke.miter_limit,
      cap: stroke.cap,
      join: stroke.join,
      dash: stroke.dash.as_deref().cloned(),
    }
  }

  /// Pushes the clip layers of `clip_path` as krilla-svg does, and returns how many.
  fn push_clip_path(&mut self, clip_path: &LayoutClip) -> usize {
    let mut rules = Vec::new();

    clip_path.root.collect_clip_rules(&mut rules);

    // Uniform nonzero rules always convert, even-odd only as a single shape (overlapping even-odd
    // shapes render differently in PDF).
    let simple = clip_path.root.is_simple_clip_path()
      && match rules.as_slice() {
        [true] => true,
        rules => rules.iter().all(|evenodd| !evenodd),
      };

    if simple {
      let evenodd = rules.first().copied().unwrap_or(false);

      self.push_simple_clips(clip_path, evenodd)
    } else {
      let op = self.complex_clip_op(clip_path);

      self.push(op);
      1
    }
  }

  fn push_simple_clips(&mut self, clip_path: &LayoutClip, evenodd: bool) -> usize {
    let mut pushed = 0;

    if let Some(nested) = &clip_path.clip_path {
      pushed += self.push_simple_clips(nested, evenodd);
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
    pushed + 1
  }

  fn complex_clip_op(&mut self, clip_path: &LayoutClip) -> SvgOp {
    let ops = self.nested(|mask| {
      let mut pop_count = 0;

      if let Some(nested) = &clip_path.clip_path {
        let op = mask.complex_clip_op(nested);

        mask.push(op);
        pop_count += 1;
      }

      if clip_path.transform.to_cols_array() != Affine::IDENTITY.to_cols_array() {
        mask.push(SvgOp::PushTransform(clip_path.transform));
        pop_count += 1;
      }

      mask.container(&clip_path.root);
      mask.pop(pop_count);
    });

    SvgOp::PushMask {
      ops,
      luminance: false,
    }
  }

  fn mask_op(&mut self, mask: &LayoutMask) -> SvgOp {
    let ops = self.nested(|painter| {
      let mut pop_count = 0;

      if let Some(nested) = &mask.mask {
        let op = painter.mask_op(nested);

        painter.push(op);
        pop_count += 1;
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
      pop_count += 1;
      painter.container(&mask.root);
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

fn annotate_isolation_bounds(ops: &mut [SvgOp]) {
  let mut index = 0;

  let _ = scope_bounds(ops, &mut index);
}

fn has_bounded_layer(ops: &[SvgOp]) -> bool {
  ops.iter().any(|op| match op {
    SvgOp::PushBlend { .. } | SvgOp::PushIsolation { .. } | SvgOp::PushOpacity { .. } => true,
    SvgOp::PushMask { ops, .. } => has_bounded_layer(ops),
    _ => false,
  })
}

fn scope_bounds(ops: &mut [SvgOp], index: &mut usize) -> ScopeBounds {
  let mut bounds = ScopeBounds::Empty;

  while *index < ops.len() {
    let op_index = *index;

    *index += 1;
    let current = match &ops[op_index] {
      SvgOp::Pop => return bounds,
      SvgOp::PushTransform(transform) => {
        let transform = *transform;

        scope_bounds(ops, index).transformed(transform)
      }
      SvgOp::PushClip { bounds, .. } => {
        let clip = *bounds;

        scope_bounds(ops, index).clipped(clip)
      }
      SvgOp::PushBlend { .. } => {
        let child = scope_bounds(ops, index);

        if let SvgOp::PushBlend { bounds, .. } = &mut ops[op_index] {
          *bounds = child.rect();
        }

        child
      }
      SvgOp::PushIsolation { .. } => {
        let child = scope_bounds(ops, index);

        if let SvgOp::PushIsolation { bounds } = &mut ops[op_index] {
          *bounds = child.rect();
        }

        child
      }
      SvgOp::PushOpacity { .. } => {
        let child = scope_bounds(ops, index);

        if let SvgOp::PushOpacity { bounds, .. } = &mut ops[op_index] {
          *bounds = child.rect();
        }

        child
      }
      SvgOp::PushMask { .. } => {
        if let SvgOp::PushMask { ops: mask_ops, .. } = &mut ops[op_index] {
          annotate_isolation_bounds(mask_ops);
        }
        let _ = scope_bounds(ops, index);

        ScopeBounds::Unknown
      }
      SvgOp::PushFilter(_) => {
        let _ = scope_bounds(ops, index);

        ScopeBounds::Unknown
      }
      SvgOp::Draw { path, stroke, .. } => draw_bounds(path, stroke.as_ref()),
      SvgOp::Image { width, height, .. } => Rect::positive_from_xywh(0.0, 0.0, *width, *height)
        .map_or(ScopeBounds::Empty, ScopeBounds::Known),
    };

    bounds = bounds.union(current);
  }

  bounds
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
  /// The fill rules of the shapes below, `true` for even-odd.
  fn collect_clip_rules(&self, rules: &mut Vec<bool>) {
    for child in &self.children {
      match child {
        LayoutObject::Shape(shape) => {
          if let Some(fill) = &shape.fill {
            rules.push(fill.evenodd);
          }
        }
        LayoutObject::Container(container) => container.collect_clip_rules(rules),
        LayoutObject::Picture(_) => {}
      }
    }
  }

  fn is_simple_clip_path(&self) -> bool {
    self.children.iter().all(|child| match child {
      LayoutObject::Container(container) => {
        container.clip_path.is_none() && container.is_simple_clip_path()
      }
      _ => true,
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
