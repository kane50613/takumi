//! A glyph description of the `glyf` table made of contours.
//! <https://learn.microsoft.com/en-us/typography/opentype/spec/glyf#simple-glyph-description>

use takumi_core::geometry::Point;

const ON_CURVE_POINT: u8 = 0x01;
const X_SHORT_VECTOR: u8 = 0x02;
const Y_SHORT_VECTOR: u8 = 0x04;
const REPEAT_FLAG: u8 = 0x08;
const X_IS_SAME_OR_POSITIVE: u8 = 0x10;
const Y_IS_SAME_OR_POSITIVE: u8 = 0x20;

/// A point of an outline in font units, before it is rounded.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct OutlinePoint {
  pub(crate) point: Point<f64>,
  pub(crate) on_curve: bool,
}

/// A simple glyph, with coordinates rounded to whole font units.
pub(crate) struct SimpleGlyph {
  bounds: [i16; 4],
  /// The number of points up to the end of each contour.
  contour_ends: Vec<usize>,
  points: Vec<(i16, i16, bool)>,
}

impl SimpleGlyph {
  /// The glyph of closed `contours`, without the points that `glyf` implies.
  pub(crate) fn new(contours: &[Vec<OutlinePoint>]) -> Self {
    let bounds = contours
      .iter()
      .flatten()
      .map(|&OutlinePoint { point, .. }| [point.x, point.y, point.x, point.y])
      .reduce(|a, b| {
        [
          a[0].min(b[0]),
          a[1].min(b[1]),
          a[2].max(b[2]),
          a[3].max(b[3]),
        ]
      })
      .unwrap_or_default();
    let mut contour_ends = Vec::with_capacity(contours.len());
    let mut points = Vec::new();

    for contour in contours {
      points.extend(
        contour
          .iter()
          .enumerate()
          .filter(|&(index, _)| !is_implied(contour, index))
          .map(|(_, OutlinePoint { point, on_curve })| {
            (round(point.x) as i16, round(point.y) as i16, *on_curve)
          }),
      );
      contour_ends.push(points.len());
    }

    Self {
      bounds: bounds.map(|edge| round(edge) as i16),
      contour_ends,
      points,
    }
  }

  pub(crate) fn x_min(&self) -> i16 {
    self.bounds[0]
  }

  pub(crate) fn contours(&self) -> usize {
    self.contour_ends.len()
  }

  pub(crate) fn points(&self) -> usize {
    self.points.len()
  }

  /// The glyph description, padded to an even length.
  pub(crate) fn to_bytes(&self) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(12 + 2 * self.contours() + 5 * self.points());

    bytes.extend((self.contours() as i16).to_be_bytes());
    bytes.extend(self.bounds.iter().flat_map(|edge| edge.to_be_bytes()));
    bytes.extend(
      self
        .contour_ends
        .iter()
        .flat_map(|&end| (end as u16).wrapping_sub(1).to_be_bytes()),
    );
    // No instructions.
    bytes.extend([0, 0]);

    let (mut flags, mut xs, mut ys) = (Vec::with_capacity(self.points()), Vec::new(), Vec::new());
    let mut last = (0_i16, 0_i16);

    for &(x, y, on_curve) in &self.points {
      flags.push(
        u8::from(on_curve) * ON_CURVE_POINT
          | write_delta(
            x.wrapping_sub(last.0),
            X_SHORT_VECTOR,
            X_IS_SAME_OR_POSITIVE,
            &mut xs,
          )
          | write_delta(
            y.wrapping_sub(last.1),
            Y_SHORT_VECTOR,
            Y_IS_SAME_OR_POSITIVE,
            &mut ys,
          ),
      );
      last = (x, y);
    }

    for run in flags
      .chunk_by(|a, b| a == b)
      .flat_map(|run| run.chunks(256))
    {
      match run {
        [flag, _, _, ..] => bytes.extend([flag | REPEAT_FLAG, (run.len() - 1) as u8]),
        _ => bytes.extend_from_slice(run),
      }
    }
    bytes.extend(xs);
    bytes.extend(ys);
    if !bytes.len().is_multiple_of(2) {
      bytes.push(0);
    }
    bytes
  }
}

/// Writes a coordinate as its distance from the last one, and returns the flags that say how.
fn write_delta(delta: i16, short: u8, same_or_positive: u8, bytes: &mut Vec<u8>) -> u8 {
  match delta {
    0 => same_or_positive,
    -255..=-1 => {
      bytes.push(delta.unsigned_abs() as u8);
      short
    }
    1..=255 => {
      bytes.push(delta as u8);
      short | same_or_positive
    }
    _ => {
      bytes.extend(delta.to_be_bytes());
      0
    }
  }
}

/// Rounds as the [OpenType specification](https://learn.microsoft.com/en-us/typography/opentype/spec/otvaroverview#coordinate-scales-and-normalization)
/// asks, halves up.
fn round(coordinate: f64) -> f64 {
  (coordinate + 0.5).floor()
}

/// Whether the point at `index` lies on the curve halfway between two that do not, before or after
/// rounding.
fn is_implied(contour: &[OutlinePoint], index: usize) -> bool {
  let before = contour[index.checked_sub(1).unwrap_or(contour.len() - 1)];
  let after = contour[(index + 1) % contour.len()];
  let OutlinePoint { point, on_curve } = contour[index];

  if !on_curve || before.on_curve || after.on_curve {
    return false;
  }

  let (before, after) = (before.point, after.point);

  (is_close((before.x + after.x) * 0.5, point.x) && is_close((before.y + after.y) * 0.5, point.y))
    || (round(before.x) + round(after.x) == round(point.x) * 2.0
      && round(before.y) + round(after.y) == round(point.y) * 2.0)
}

fn is_close(a: f64, b: f64) -> bool {
  (a - b).abs() <= a.abs().max(b.abs()) * 1e-9
}

#[cfg(test)]
mod tests {
  use takumi_core::geometry::Point;

  use super::{OutlinePoint, SimpleGlyph};

  #[test]
  fn leaves_out_a_point_halfway_between_controls() {
    let contour = [
      (0.0, 0.0, true),
      (100.0, 0.0, false),
      (100.0, 50.0, true),
      (100.0, 100.0, false),
      (0.0, 100.0, true),
    ]
    .map(|(x, y, on_curve)| OutlinePoint {
      point: Point::new(x, y),
      on_curve,
    })
    .to_vec();

    assert_eq!(
      SimpleGlyph::new(&[contour]).to_bytes(),
      [
        0, 1, 0, 0, 0, 0, 0, 100, 0, 100, 0, 3, 0, 0, 0x31, 0x32, 0x34, 0x23, 100, 100, 100, 0
      ]
    );
  }
}
