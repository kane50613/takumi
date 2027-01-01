//! Draws glyphs at a location of a variable font and writes them as
//! [simple glyphs](https://learn.microsoft.com/en-us/typography/opentype/spec/glyf#simple-glyph-description).

use std::borrow::Cow;

use skrifa::{
  FontRef, GlyphId, MetadataProvider, Tag,
  instance::LocationRef,
  outline::{DrawSettings, OutlinePen},
  prelude::Size,
};
use takumi_core::{bytes::Bytes, geometry::Point, resources::glyph::draw_outline};

use super::{Budget, GlyphRemapper, Outlines};

const ON_CURVE_POINT: u8 = 0x01;
const X_SHORT_VECTOR: u8 = 0x02;
const Y_SHORT_VECTOR: u8 = 0x04;
const REPEAT_FLAG: u8 = 0x08;
const X_IS_SAME_OR_POSITIVE: u8 = 0x10;
const Y_IS_SAME_OR_POSITIVE: u8 = 0x20;

/// What each glyph may take outside the budget. A glyph drawn from hundreds of small parts takes as
/// much, however short the font is.
const OWN_BYTES: usize = 1 << 15;

pub(super) fn instance(
  font: &FontRef<'_>,
  location: LocationRef<'_>,
  glyphs: &GlyphRemapper,
) -> Option<Outlines<'static>> {
  let outlines = font.outline_glyphs();
  let glyph_metrics = font.glyph_metrics(Size::unscaled(), location);
  let mut written: Vec<Cow<'_, [u8]>> = Vec::with_capacity(glyphs.old_ids().len());
  let mut budget = Budget::new(
    [b"glyf", b"CFF2", b"CFF "]
      .into_iter()
      .find_map(|tag| font.table_data(Tag::new(tag)))
      .map_or(0, |outlines| outlines.len()),
  );
  let mut metrics: Vec<(u16, i16)> = Vec::with_capacity(glyphs.old_ids().len());
  let (mut max_points, mut max_contours) = (0, 0);

  for (new, (id, first)) in glyphs.with_first().enumerate() {
    if new != usize::from(first) {
      written.push(Cow::default());
      metrics.push(*metrics.get(usize::from(first))?);
      continue;
    }

    let id = GlyphId::from(id);
    let mut path = OutlinePath::default();

    // A glyph that cannot be read is empty, as on the screen.
    if let Some(outline) = outlines.get(id)
      && draw_outline(
        &outline,
        DrawSettings::unhinted(Size::unscaled(), location),
        &mut path,
      )
      .is_err()
    {
      path = OutlinePath::default();
    }

    if path.is_full() {
      return None;
    }

    let glyph = SimpleGlyph::new(&path.contours);

    // The bearing is the left edge of the new outline and not the font's own number: where the two
    // disagree, PDF readers move the glyph.
    metrics.push((
      glyph_metrics.advance_width(id)?.round() as u16,
      glyph.bounds[0],
    ));
    max_points = max_points.max(u16::try_from(glyph.points.len()).ok()?);
    max_contours = max_contours.max(i16::try_from(glyph.contour_ends.len()).ok()?);
    written.push(if path.contours.is_empty() {
      Vec::new().into()
    } else {
      let bytes = glyph.to_bytes();

      budget.read(
        Bytes::new(&bytes)
          .at(OWN_BYTES as u32)
          .map(Bytes::rest)
          .unwrap_or_default(),
      )?;
      bytes.into()
    });
  }

  // One zone, no instructions and components one level deep.
  let limits = [
    max_points,
    max_contours as u16,
    0,
    0,
    1,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    1,
  ];

  Some(Outlines {
    glyphs: written,
    metrics,
    limits: limits
      .iter()
      .flat_map(|limit| limit.to_be_bytes())
      .collect(),
  })
}

/// A point of an outline in font units, before it is rounded.
#[derive(Clone, Copy, PartialEq)]
struct OutlinePoint {
  point: Point<f64>,
  on_curve: bool,
}

#[derive(Default)]
struct OutlinePath {
  contours: Vec<Vec<OutlinePoint>>,
  points: usize,
  last_point: Point<f64>,
}

impl OutlinePath {
  /// Whether there are more points than a glyph can have, even if it implies every second one.
  fn is_full(&self) -> bool {
    self.points > 2 * (usize::from(u16::MAX) + 1)
  }

  fn push(&mut self, x: f32, y: f32, on_curve: bool) {
    if self.is_full() {
      return;
    }

    self.points += 1;
    let point = Point::new(x.into(), y.into());

    if let Some(contour) = self.contours.last_mut() {
      contour.push(OutlinePoint { point, on_curve });
    }

    self.last_point = point;
  }
}

impl OutlinePen for OutlinePath {
  fn move_to(&mut self, x: f32, y: f32) {
    if !self.is_full() {
      self.contours.push(Vec::new());
    }
    self.push(x, y, true);
  }

  fn line_to(&mut self, x: f32, y: f32) {
    self.push(x, y, true);
  }

  fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
    self.push(cx, cy, false);
    self.push(x, y, true);
  }

  fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
    let cubic = [
      self.last_point,
      Point::new(cx0.into(), cy0.into()),
      Point::new(cx1.into(), cy1.into()),
      Point::new(x.into(), y.into()),
    ];

    if self.is_full() {
      return;
    }

    for [control, to] in cubic_to_quads(cubic) {
      self.quad_to(control.x as f32, control.y as f32, to.x as f32, to.y as f32);
    }
  }

  fn close(&mut self) {
    // A `glyf` contour closes itself, so a last point on the first one is not written.
    if let Some(contour) = self.contours.last_mut()
      && contour.len() > 1
      && contour.first() == contour.last()
    {
      contour.pop();
      self.points -= 1;
    }
  }
}

/// The control and end points of the quadratics that follow `cubic` within a fortieth of a unit.
///
/// The distance to one quadratic falls with the cube of the number of even pieces.
/// <http://caffeineowl.com/graphics/2d/vectorial/cubic2quad01.html>
fn cubic_to_quads(cubic: [Point<f64>; 4]) -> impl Iterator<Item = [Point<f64>; 2]> {
  const ACCURACY: f64 = 0.025;

  let axes = [cubic.map(|point| point.x), cubic.map(|point| point.y)];
  let error: f64 = axes
    .iter()
    .map(|[p0, p1, p2, p3]| ((3.0 * p2 - p3) - (3.0 * p1 - p0)).powi(2))
    .sum();
  let pieces = (error / (432.0 * ACCURACY * ACCURACY))
    .powf(1.0 / 6.0)
    .ceil()
    .max(1.0) as usize;

  (0..pieces).map(move |piece| {
    let start = piece as f64 / pieces as f64;
    let end = (piece + 1) as f64 / pieces as f64;
    let [x, y] = axes.map(|axis| quad_between(axis, start, end));

    [Point::new(x[0], y[0]), Point::new(x[1], y[1])]
  })
}

/// One axis of the control and end points of the quadratic nearest `cubic` from `start` to `end`.
fn quad_between([p0, p1, p2, p3]: [f64; 4], start: f64, end: f64) -> [f64; 2] {
  let position = |t: f64| {
    let s = 1.0 - t;
    p0 * (s * s * s) + (p1 * (s * s * 3.0) + (p2 * (s * 3.0) + p3 * t) * t) * t
  };
  let slope = |t: f64| {
    let s = 1.0 - t;
    3.0 * (p1 - p0) * (s * s) + (3.0 * (p2 - p1) * (s * 2.0) + 3.0 * (p3 - p2) * t) * t
  };
  let third = (end - start) * (1.0 / 3.0);
  let (from, to) = (position(start), position(end));
  let first = from + third * slope(start);
  let second = to - third * slope(end);

  [((3.0 * first - from) + (3.0 * second - to)) / 4.0, to]
}

/// A simple glyph, with coordinates rounded to whole font units.
struct SimpleGlyph {
  bounds: [i16; 4],
  /// The number of points up to the end of each contour.
  contour_ends: Vec<usize>,
  points: Vec<(i16, i16, bool)>,
}

impl SimpleGlyph {
  /// The glyph of closed `contours`, without the points that `glyf` implies.
  fn new(contours: &[Vec<OutlinePoint>]) -> Self {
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

  /// The glyph description, padded to an even length.
  fn to_bytes(&self) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(12 + 2 * self.contour_ends.len() + 5 * self.points.len());

    bytes.extend((self.contour_ends.len() as i16).to_be_bytes());
    bytes.extend(self.bounds.iter().flat_map(|edge| edge.to_be_bytes()));
    bytes.extend(
      self
        .contour_ends
        .iter()
        .flat_map(|&end| (end as u16).wrapping_sub(1).to_be_bytes()),
    );
    // No instructions.
    bytes.extend([0, 0]);

    let (mut flags, mut xs, mut ys) = (
      Vec::with_capacity(self.points.len()),
      Vec::new(),
      Vec::new(),
    );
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
  let Some(&OutlinePoint { point, on_curve }) = contour.get(index) else {
    return false;
  };
  let Some(before) = index
    .checked_sub(1)
    .and_then(|i| contour.get(i))
    .or_else(|| contour.last())
  else {
    return false;
  };
  let Some(after) = contour.get(index + 1).or_else(|| contour.first()) else {
    return false;
  };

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
  use super::*;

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
