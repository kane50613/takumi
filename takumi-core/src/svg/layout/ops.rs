//! The op list a layout writes: what each op costs, what a layer covers, and when a list is one path.

use std::mem;

use super::{Bounds, SvgLayout, joined};
use crate::{
  geometry::{PathCommand, Rect},
  path::StrokeDash,
  resources::image::{SvgImageData, SvgOp, SvgOpPaint, SvgStrokeStyle},
  style::{Affine, LineCap},
};

/// Ops that several elements draw through or with, and what drawing them once more costs.
pub(super) struct OpList {
  pub(super) ops: Vec<SvgOp>,
  pub(super) bounds: Bounds,
  pub(super) weight: usize,
}

impl SvgLayout<'_> {
  /// Appends an op, charging the budget for it and the path it carries.
  pub(super) fn push(&mut self, op: SvgOp) {
    if self.budget.spend_painted(weight(&op)).is_some() {
      self.ops.push(op);
    }
  }

  /// Clips what follows to `rect` until its [`SvgOp::Pop`].
  pub(super) fn push_clip_rect(&mut self, rect: Rect<f32>) {
    self.push(clip_op(
      PathCommand::rectangle(rect.left, rect.top, rect.width(), rect.height()),
      false,
    ));
  }

  /// Opens `transform`, false for the identity, which opens nothing.
  pub(super) fn push_transform(&mut self, transform: Affine) -> bool {
    let moves = !is_identity(transform);

    if moves {
      self.push(SvgOp::PushTransform(transform));
    }

    moves
  }

  /// Closes the innermost `count` open layers.
  pub(super) fn pop(&mut self, count: usize) {
    for _ in 0..count {
      self.push(SvgOp::Pop);
    }
  }

  /// What `write` writes as a list of its own: a mask, a clip, a pattern tile. None once the budget
  /// is spent.
  pub(super) fn list(&mut self, write: impl FnOnce(&mut Self) -> Bounds) -> Option<OpList> {
    let painted = self.budget.left_painted()?;
    let outer = mem::take(&mut self.ops);
    let extent = self.extent;
    let bounds = write(self);
    let mut ops = mem::replace(&mut self.ops, outer);

    self.extent = extent;

    let weight = painted - self.budget.left_painted()?;

    bound_layers(&mut ops);
    Some(OpList {
      ops,
      bounds,
      weight,
    })
  }
}

pub(super) fn is_identity(transform: Affine) -> bool {
  transform.to_cols_array() == Affine::IDENTITY.to_cols_array()
}

pub(super) fn clip_op(path: Vec<PathCommand>, evenodd: bool) -> SvgOp {
  SvgOp::PushClip {
    bounds: PathCommand::normalize(&path).map(|path| path.bounds),
    path,
    evenodd,
  }
}

/// What a dash costs next to a command of the path: rasterizing one took up to 560 bytes, a stroked
/// line about 300.
const DASH_WEIGHT: usize = 2;

/// What the dashes of `stroke` cost along `path`, each an outline of its own.
fn dash_weight(path: &[PathCommand], stroke: &SvgStrokeStyle) -> usize {
  let Some((dashes, offset)) = &stroke.dash else {
    return 0;
  };
  let count = StrokeDash::new(dashes.clone(), *offset)
    .zip(PathCommand::build_path(path))
    .map_or(0, |(dash, path)| path.count_dashes(&dash));

  dashes.len() + count.saturating_mul(DASH_WEIGHT)
}

pub(super) fn weight(op: &SvgOp) -> usize {
  let stops = |paint: &SvgOpPaint| match paint {
    SvgOpPaint::Linear { gradient, .. }
    | SvgOpPaint::Radial { gradient, .. }
    | SvgOpPaint::Sweep { gradient, .. } => gradient.stops.len(),
    SvgOpPaint::Color(_) | SvgOpPaint::Pattern { .. } => 0,
  };

  1 + match op {
    SvgOp::PushClip { path, .. } => path.len(),
    SvgOp::Draw {
      path, fill, stroke, ..
    } => {
      path.len()
        + fill.as_ref().map_or(0, |fill| stops(&fill.paint))
        + stroke
          .as_ref()
          .map_or(0, |stroke| stops(&stroke.paint) + dash_weight(path, stroke))
    }
    SvgOp::Image {
      data: SvgImageData::Bitmap(buffer),
      ..
    } => buffer.data().len() / 64,
    _ => 0,
  }
}

/// The path the ops of a clip fill under `transform`, none when one path cannot stand for them: a
/// single even-odd shape or any number of nonzero ones can, and nothing clipped on its own.
pub(super) fn single_path(ops: &[SvgOp], transform: Affine) -> Option<(Vec<PathCommand>, bool)> {
  let mut path = Vec::new();
  let mut rule = None;
  let mut spaces = vec![transform];

  for op in ops {
    let space = *spaces.last()?;

    match op {
      SvgOp::Draw {
        path: outline,
        fill: Some(fill),
        ..
      } => {
        if rule
          .replace(fill.evenodd)
          .is_some_and(|previous| previous || fill.evenodd)
        {
          return None;
        }

        path.extend(outline.iter().map(|command| command.transformed(space)));
      }
      SvgOp::PushClip { .. } | SvgOp::PushMask { .. } => return None,
      SvgOp::PushTransform(inner) => spaces.push(space * *inner),
      SvgOp::Pop => {
        spaces.pop();
      }
      SvgOp::Draw { .. } | SvgOp::Image { .. } => {}
      _ => spaces.push(space),
    }
  }

  Some((path, rule.unwrap_or(false)))
}

/// What the ops inside a layer cover.
#[derive(Clone, Copy)]
enum Cover {
  Known(Bounds),
  /// Under a mask or a filter, whose reach no path tells.
  Unknown,
}

impl Cover {
  fn union(self, other: Self) -> Self {
    match (self, other) {
      (Self::Known(first), Self::Known(second)) => Self::Known(joined(first, second)),
      _ => Self::Unknown,
    }
  }
}

/// Gives each isolated layer of a finished list the bounds of what it draws.
pub(super) fn bound_layers(ops: &mut [SvgOp]) {
  let mut open: Vec<(usize, Cover)> = Vec::new();
  let mut isolated = 0;

  for index in 0..ops.len() {
    let cover = match &ops[index] {
      SvgOp::Draw { path, stroke, .. } if isolated > 0 => draw_cover(path, stroke.as_ref()),
      SvgOp::Image { width, height, .. } => {
        Cover::Known(Rect::positive_from_xywh(0.0, 0.0, *width, *height))
      }
      SvgOp::Draw { .. } => continue,
      SvgOp::Pop => {
        let Some((push, cover)) = open.pop() else {
          continue;
        };

        match (&mut ops[push], cover) {
          (SvgOp::PushTransform(transform), Cover::Known(Some(bounds))) => bounds
            .transformed(*transform)
            .map_or(Cover::Unknown, |bounds| Cover::Known(Some(bounds))),
          (SvgOp::PushClip { bounds: clip, .. }, Cover::Known(Some(bounds))) => {
            clip.map_or(Cover::Unknown, |clip| {
              Cover::Known(
                Rect::from_ltrb(
                  bounds.left.max(clip.left),
                  bounds.top.max(clip.top),
                  bounds.right.min(clip.right),
                  bounds.bottom.min(clip.bottom),
                )
                .filter(Rect::has_area),
              )
            })
          }
          (SvgOp::PushMask { .. } | SvgOp::PushFilter(_), _) => Cover::Unknown,
          (
            SvgOp::PushBlend { bounds, .. }
            | SvgOp::PushOpacity { bounds, .. }
            | SvgOp::PushIsolation { bounds },
            cover,
          ) => {
            isolated -= 1;

            if let Cover::Known(known) = cover {
              *bounds = known;
            }

            cover
          }
          (_, cover) => cover,
        }
      }
      push => {
        if matches!(
          push,
          SvgOp::PushBlend { .. } | SvgOp::PushOpacity { .. } | SvgOp::PushIsolation { .. }
        ) {
          isolated += 1;
        }

        open.push((index, Cover::Known(None)));
        continue;
      }
    };

    if let Some((_, outer)) = open.last_mut() {
      *outer = outer.union(cover);
    }
  }
}

fn draw_cover(path: &[PathCommand], stroke: Option<&SvgStrokeStyle>) -> Cover {
  let Some(path) = PathCommand::normalize(path) else {
    return Cover::Known(None);
  };
  let Some(stroke) = stroke else {
    return Cover::Known(Some(path.bounds));
  };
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
  .map_or(Cover::Unknown, |bounds| Cover::Known(Some(bounds)))
}
