//! `SkPath::Iter` in `src/core/SkPath.cpp`: a path's segments as Skia's path effects and stroker
//! walk them.

use std::mem;

use super::{Path, PathVerb, Point};

/// A segment as `SkPath::Iter` walks it without forcing contours closed: a close after a
/// contour that ends away from its start comes first as the line back.
#[derive(Copy, Clone)]
pub(super) enum Record {
  Move(Point<f32>),
  Line(Point<f32>, Point<f32>),
  Quad(Point<f32>, Point<f32>, Point<f32>),
  Cubic(Point<f32>, Point<f32>, Point<f32>, Point<f32>),
  Close,
}

/// `SkPath::Iter` over a path.
#[derive(Clone)]
pub(super) struct Records<'a> {
  path: &'a Path,
  verb: usize,
  point: usize,
  move_to: Point<f32>,
  last: Point<f32>,
}

impl<'a> Records<'a> {
  pub(super) fn new(path: &'a Path) -> Self {
    Self {
      path,
      verb: 0,
      point: 0,
      move_to: Point::ZERO,
      last: Point::ZERO,
    }
  }

  fn take(&mut self, count: usize) -> &'a [Point<f32>] {
    let points = &self.path.points()[self.point..self.point + count];

    self.point += count;
    points
  }

  /// `isClosedContour`: whether the contour just moved to closes before the next one starts.
  pub(super) fn is_closed_contour(&self) -> bool {
    self.path.verbs()[self.verb..]
      .iter()
      .take_while(|&&verb| verb != PathVerb::Move)
      .any(|&verb| verb == PathVerb::Close)
  }
}

impl Iterator for Records<'_> {
  type Item = Record;

  fn next(&mut self) -> Option<Record> {
    let verb = *self.path.verbs().get(self.verb)?;

    self.verb += 1;

    Some(match verb {
      // A trailing move ends the walk.
      PathVerb::Move if self.verb == self.path.verbs().len() => return None,
      PathVerb::Move => {
        let point = self.take(1)[0];

        (self.move_to, self.last) = (point, point);
        Record::Move(point)
      }
      PathVerb::Line => {
        let to = self.take(1)[0];
        let from = mem::replace(&mut self.last, to);

        Record::Line(from, to)
      }
      PathVerb::Quad => {
        let points = self.take(2);
        let from = mem::replace(&mut self.last, points[1]);

        Record::Quad(from, points[0], points[1])
      }
      PathVerb::Cubic => {
        let points = self.take(3);
        let from = mem::replace(&mut self.last, points[2]);

        Record::Cubic(from, points[0], points[1], points[2])
      }
      PathVerb::Close => {
        let last = self.last;
        let start = self.move_to;

        if last != start && !last.x.is_nan() && !last.y.is_nan() {
          // `autoClose`: the line back, with the close itself still to come.
          self.verb -= 1;
          self.last = start;
          Record::Line(last, start)
        } else {
          self.last = start;
          Record::Close
        }
      }
    })
  }
}
