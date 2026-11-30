//! The parts of Skia's `SkRect` and `SkIRect` that paths and pixmaps use, on the core rects.

use crate::math::hash_f32;
use std::hash::{Hash, Hasher};

use crate::geometry::{Point, Rect, Size};

impl Rect<f32> {
  /// `SkRect::setBounds`: the bounds of `points`, none where there are none or one is not finite.
  pub(crate) fn from_points(points: &[Point<f32>]) -> Option<Self> {
    match points {
      [] => None,
      [point] => Self::from_xywh(point.x, point.y, 0.0, 0.0),
      [first, second] => {
        let (left, right) = if first.x < second.x {
          (first.x, second.x)
        } else {
          (second.x, first.x)
        };
        let (top, bottom) = if first.y < second.y {
          (first.y, second.y)
        } else {
          (second.y, first.y)
        };

        Self::from_ltrb(left, top, right, bottom)
      }
      [first, rest @ ..] => {
        if !points.iter().all(|point| point.is_finite()) {
          return None;
        }

        let (left, top, right, bottom) = rest.iter().fold(
          (first.x, first.y, first.x, first.y),
          |(left, top, right, bottom), point| {
            (
              left.min(point.x),
              top.min(point.y),
              right.max(point.x),
              bottom.max(point.y),
            )
          },
        );

        Self::from_ltrb(left, top, right, bottom)
      }
    }
  }

  /// Whether the rect has no width or no height.
  pub fn is_empty(&self) -> bool {
    self.left == self.right || self.top == self.bottom
  }

  /// `SkRect::join`: the rect covering both, or whichever is not empty.
  pub fn join(&self, other: &Self) -> Option<Self> {
    if other.is_empty() {
      return Some(*self);
    }

    if self.is_empty() {
      return Some(*other);
    }

    Self::from_ltrb(
      self.left.min(other.left),
      self.top.min(other.top),
      self.right.max(other.right),
      self.bottom.max(other.bottom),
    )
  }
}

impl Eq for Rect<f32> {}

impl Hash for Rect<f32> {
  fn hash<H: Hasher>(&self, state: &mut H) {
    for edge in [self.left, self.top, self.right, self.bottom] {
      hash_f32(edge, state);
    }
  }
}

impl Size<f32> {
  /// The size, none where either side is not finite and above zero.
  pub fn positive(width: f32, height: f32) -> Option<Self> {
    let size = Self::new(width, height);

    size.has_area().then_some(size)
  }
}
